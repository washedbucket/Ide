//! Blocking HTTP and WebSocket for the IDE's REST client, hosting integrations, database drivers over HTTP and the dev
//! server proxy, on top of Cascade's own network stack (`netwrd`) instead of an outside HTTP library. The shape
//! follows the small part of the `ureq` interface the IDE used (a request builder, an agent that runs a request, and a
//! response whose body is read with a limit), so the callers stay as they were. Each request runs on its own short-lived
//! thread with a single-threaded runtime, because the IDE's callers are plain blocking code.

use netwrd::client::{Client, Options};
use netwrd::{Destination, Mode, Policy};
use std::net::IpAddr;
use std::time::Duration;

/// The largest body read for any response; callers ask for less with [`BodyConfig::limit`].
const MAX_BODY: usize = 512 * 1024 * 1024;

/// Runs a future to completion on a fresh thread with its own runtime and returns its output.
pub fn block<T: Send + 'static>(work: impl std::future::Future<Output = T> + Send + 'static) -> Result<T, String> {
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| e.to_string())?;
        Ok(runtime.block_on(work))
    })
    .join()
    .map_err(|_| "the network thread stopped unexpectedly".to_string())?
}

/// Which addresses a URL is allowed to reach: the IDE talks to this computer (dev servers, local databases), the local
/// network and the internet, so the destination follows the URL's host instead of being fixed.
fn destination(url: &url::Url) -> Destination {
    match url.host() {
        Some(url::Host::Domain(d)) if d.eq_ignore_ascii_case("localhost") || d.ends_with(".localhost") => {
            Destination::Loopback
        }
        Some(url::Host::Ipv4(ip)) => by_ip(IpAddr::V4(ip)),
        Some(url::Host::Ipv6(ip)) => by_ip(IpAddr::V6(ip)),
        _ => Destination::Public,
    }
}

fn by_ip(ip: IpAddr) -> Destination {
    if ip.is_loopback() {
        Destination::Loopback
    } else if netwrd::is_lan(ip) {
        Destination::Lan
    } else {
        Destination::Public
    }
}

pub fn client(url: &url::Url, timeout: Duration, user_agent: &str) -> Client {
    let options =
        Options { read_timeout: timeout, redirects: 0, user_agent: user_agent.to_string(), ..Options::default() };
    Client::new(Policy { mode: Mode::Allow, ..Policy::default() }, destination(url), options)
}

pub mod http {
    /// A request on its way to being built.
    pub struct Request;

    impl Request {
        pub fn builder() -> Builder {
            Builder { method: "GET".into(), uri: String::new(), headers: Vec::new() }
        }
    }

    pub struct Builder {
        pub(super) method: String,
        pub(super) uri: String,
        pub(super) headers: Vec<(String, String)>,
    }

    impl Builder {
        pub fn method(mut self, method: impl AsRef<str>) -> Self {
            self.method = method.as_ref().to_string();
            self
        }
        pub fn uri(mut self, uri: impl AsRef<str>) -> Self {
            self.uri = uri.as_ref().to_string();
            self
        }
        pub fn header(mut self, name: impl AsRef<str>, value: impl AsRef<str>) -> Self {
            self.headers.push((name.as_ref().to_string(), value.as_ref().to_string()));
            self
        }
        pub fn body(self, body: impl super::IntoBody) -> Result<super::Prepared, String> {
            if self.method.is_empty() || !self.method.bytes().all(|b| b.is_ascii_alphabetic()) {
                return Err(format!("{} is not a request method", self.method));
            }
            url::Url::parse(&self.uri).map_err(|e| format!("{}: {e}", self.uri))?;
            Ok(super::Prepared { method: self.method, uri: self.uri, headers: self.headers, body: body.into_bytes() })
        }
    }
}

pub trait IntoBody {
    fn into_bytes(self) -> Vec<u8>;
}
impl IntoBody for () {
    fn into_bytes(self) -> Vec<u8> {
        Vec::new()
    }
}
impl IntoBody for String {
    fn into_bytes(self) -> Vec<u8> {
        self.into_bytes()
    }
}
impl IntoBody for &str {
    fn into_bytes(self) -> Vec<u8> {
        self.as_bytes().to_vec()
    }
}
impl IntoBody for Vec<u8> {
    fn into_bytes(self) -> Vec<u8> {
        self
    }
}

/// A request ready to send.
pub struct Prepared {
    method: String,
    uri: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

/// How requests are sent: a timeout for each read, how many redirects to follow and the user agent.
#[derive(Clone)]
pub struct Agent {
    timeout: Duration,
    redirects: usize,
    user_agent: String,
}

impl Agent {
    pub fn new(timeout: Duration, redirects: usize, user_agent: &str) -> Self {
        Self { timeout, redirects, user_agent: user_agent.to_string() }
    }

    /// Sends the request and reads the whole answer. Error statuses are answers too, not errors. Redirects are
    /// followed across origins up to the agent's limit; a 303, or a 301 or 302 after a POST, continues as a GET, and the
    /// authorization header is dropped when the origin changes.
    pub fn run(&self, request: Prepared) -> Result<Response, String> {
        let agent = self.clone();
        block(async move {
            let Prepared { mut method, mut uri, mut headers, mut body } = request;
            let mut hops = 0;
            loop {
                let url = url::Url::parse(&uri).map_err(|e| format!("{uri}: {e}"))?;
                let client = client(&url, agent.timeout, &agent.user_agent);
                let mut builder = client.request(&method, url.as_str()).timeout(agent.timeout);
                for (name, value) in &headers {
                    builder = builder.header(name, value);
                }
                if !body.is_empty() {
                    builder = builder.body(body.clone());
                }
                let response = builder.send().await.map_err(|e| format!("{e:#}"))?;
                let status = response.status;
                let location = response.headers.get("location").map(str::to_string);
                if (300..400).contains(&status)
                    && status != 304
                    && hops < agent.redirects
                    && let Some(location) = location
                {
                    response.discard().await;
                    let next = url.join(&location).map_err(|e| format!("redirect to {location}: {e}"))?;
                    if next.origin() != url.origin() {
                        headers.retain(|(n, _)| {
                            !n.eq_ignore_ascii_case("authorization") && !n.eq_ignore_ascii_case("cookie")
                        });
                    }
                    if status == 303 || (matches!(status, 301 | 302) && method == "POST") {
                        method = "GET".into();
                        body.clear();
                        headers.retain(|(n, _)| !n.eq_ignore_ascii_case("content-type"));
                    }
                    uri = next.to_string();
                    hops += 1;
                    continue;
                }
                let reason = response.reason.clone();
                let headers = response.headers.0.clone();
                let bytes = if method == "HEAD" {
                    Vec::new()
                } else {
                    response.bytes(MAX_BODY).await.map_err(|e| format!("{e:#}"))?
                };
                return Ok(Response {
                    status: Status(status, reason),
                    headers: Headers(headers),
                    body: Body(bytes),
                    uri,
                });
            }
        })?
    }
}

#[derive(Clone)]
pub struct Status(u16, String);

impl Status {
    pub fn as_u16(&self) -> u16 {
        self.0
    }
    pub fn is_success(&self) -> bool {
        (200..300).contains(&self.0)
    }
    pub fn canonical_reason(&self) -> Option<&str> {
        Some(self.1.as_str()).filter(|r| !r.is_empty())
    }
}

/// Response headers, names in lower case.
pub struct Headers(Vec<(String, String)>);

pub struct HeaderValue<'a>(&'a str);

impl<'a> HeaderValue<'a> {
    pub fn to_str(&self) -> Result<&'a str, String> {
        Ok(self.0)
    }
}

impl Headers {
    pub fn iter(&self) -> impl Iterator<Item = (&String, &String)> {
        self.0.iter().map(|(k, v)| (k, v))
    }
    pub fn get(&self, name: &str) -> Option<HeaderValue<'_>> {
        self.0.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| HeaderValue(v.as_str()))
    }
}

pub struct Body(Vec<u8>);

pub struct BodyConfig<'a> {
    body: &'a mut Body,
    limit: usize,
}

impl Body {
    pub fn with_config(&mut self) -> BodyConfig<'_> {
        BodyConfig { body: self, limit: MAX_BODY }
    }
    pub fn read_to_string(&mut self) -> Result<String, String> {
        self.with_config().read_to_string()
    }
}

impl BodyConfig<'_> {
    pub fn limit(mut self, bytes: u64) -> Self {
        self.limit = bytes.min(MAX_BODY as u64) as usize;
        self
    }
    pub fn read_to_vec(self) -> Result<Vec<u8>, String> {
        if self.body.0.len() > self.limit {
            return Err(format!("the answer is larger than {} bytes", self.limit));
        }
        Ok(std::mem::take(&mut self.body.0))
    }
    pub fn read_to_string(self) -> Result<String, String> {
        String::from_utf8(self.read_to_vec()?).map_err(|_| "the answer is not UTF-8 text".to_string())
    }
}

pub struct Response {
    status: Status,
    headers: Headers,
    body: Body,
    uri: String,
}

impl Response {
    pub fn status(&self) -> Status {
        self.status.clone()
    }
    pub fn headers(&self) -> &Headers {
        &self.headers
    }
    pub fn body_mut(&mut self) -> &mut Body {
        &mut self.body
    }
    /// The address the answer finally came from, after redirects.
    pub fn get_uri(&self) -> &str {
        &self.uri
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn talks_to_a_local_server_and_follows_a_redirect() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            use std::io::{Read, Write};
            for (i, stream) in listener.incoming().take(2).enumerate() {
                let mut stream = stream.unwrap();
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf);
                let answer = if i == 0 {
                    "HTTP/1.1 302 Found\r\nLocation: /end\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string()
                } else {
                    "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello"
                        .to_string()
                };
                stream.write_all(answer.as_bytes()).unwrap();
            }
        });
        let agent = Agent::new(Duration::from_secs(5), 3, "test");
        let request =
            http::Request::builder().method("GET").uri(format!("http://127.0.0.1:{port}/start")).body(()).unwrap();
        let mut response = agent.run(request).unwrap();
        assert_eq!(response.status().as_u16(), 200);
        assert!(response.get_uri().ends_with("/end"));
        assert_eq!(response.headers().get("content-type").unwrap().to_str().unwrap(), "text/plain");
        assert_eq!(response.body_mut().with_config().limit(10).read_to_string().unwrap(), "hello");
    }
}
