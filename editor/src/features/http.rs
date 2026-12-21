//! The HTTP client: `.http` files with requests, variables and environments, sent through Cascade's network stack,
//! with responses and cookies kept per session.

use extras::encoding::base64;
use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const METHODS: &[&str] =
    &["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS", "TRACE", "CONNECT", "GRAPHQL", "WEBSOCKET", "GRPC"];
const BODY_LIMIT: u64 = 50 * 1024 * 1024;
const SHOW_LIMIT: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum Part {
    Text(String),
    File(String),
}

#[derive(Debug, Clone, Serialize)]
pub struct Request {
    pub name: Option<String>,
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<Part>,
    pub line: usize,
    pub start_line: usize,
    pub end_line: usize,
    pub no_redirect: bool,
    pub no_cookie_jar: bool,
    pub save_to: Option<(String, bool)>,
    pub handler: Option<String>,
}

#[derive(Debug, Default)]
pub struct HttpFile {
    pub vars: Vec<(String, String)>,
    pub requests: Vec<Request>,
}

fn is_comment(t: &str) -> bool {
    t.starts_with('#') || t.starts_with("//")
}

fn comment_tag(t: &str) -> Option<&str> {
    let rest = t.strip_prefix('#').or_else(|| t.strip_prefix("//"))?.trim_start();
    rest.strip_prefix('@')
}

fn file_var(t: &str) -> Option<(String, String)> {
    let rest = t.strip_prefix('@')?;
    let (name, value) = rest.split_once('=')?;
    let name = name.trim();
    if name.is_empty() || !name.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '-' || c == '.') {
        return None;
    }
    Some((name.to_string(), value.trim().to_string()))
}

fn request_line(t: &str) -> Option<(String, String)> {
    let mut words = t.split_whitespace();
    let first = words.next()?;
    let (method, rest) = if METHODS.contains(&first) {
        (first.to_string(), t[first.len()..].trim())
    } else if first.starts_with("ws://") || first.starts_with("wss://") {
        ("WEBSOCKET".to_string(), t)
    } else if first.contains("://")
        || first.starts_with("{{")
        || first.starts_with('/')
        || first.starts_with("localhost")
    {
        ("GET".to_string(), t)
    } else {
        return None;
    };
    let mut url = rest.to_string();
    if let Some(i) = url.rfind(" HTTP/") {
        url.truncate(i);
    }
    let url = url.trim().to_string();
    if url.is_empty() {
        return None;
    }
    Some((method, url))
}

pub fn parse(text: &str) -> HttpFile {
    let lines: Vec<&str> = text.lines().collect();
    let mut out = HttpFile::default();
    let mut i = 0;
    let mut block_name: Option<String> = None;
    let mut block_start: Option<usize> = None;
    while i < lines.len() {
        let t = lines[i].trim();
        if let Some(rest) = t.strip_prefix("###") {
            let n = rest.trim();
            block_name = (!n.is_empty()).then(|| n.to_string());
            block_start = Some(i);
            i += 1;
            continue;
        }
        if t.is_empty() {
            i += 1;
            continue;
        }
        if let Some(v) = file_var(t) {
            out.vars.push(v);
            i += 1;
            continue;
        }
        let mut name = block_name.take();
        let mut no_redirect = false;
        let mut no_cookie_jar = false;
        let mut j = i;
        while j < lines.len() {
            let t = lines[j].trim();
            if t.starts_with("###") || !(t.is_empty() || is_comment(t)) {
                break;
            }
            if let Some(tag) = comment_tag(t) {
                let (k, v) = tag.split_once(char::is_whitespace).unwrap_or((tag, ""));
                match k {
                    "name" if !v.trim().is_empty() => name = Some(v.trim().to_string()),
                    "no-redirect" => no_redirect = true,
                    "no-cookie-jar" => no_cookie_jar = true,
                    _ => {}
                }
            }
            j += 1;
        }
        if j >= lines.len() || lines[j].trim().starts_with("###") {
            i = j;
            continue;
        }
        let Some((method, mut url)) = request_line(lines[j].trim()) else {
            if let Some(v) = file_var(lines[j].trim()) {
                out.vars.push(v);
            }
            i = j + 1;
            continue;
        };
        let line = j;
        j += 1;
        while j < lines.len() && lines[j].starts_with([' ', '\t']) && !lines[j].trim().is_empty() {
            let part = lines[j].trim();
            if part.contains(':') && !part.starts_with(['?', '&', '/']) {
                break;
            }
            url.push_str(part);
            j += 1;
        }
        let mut headers = Vec::new();
        while j < lines.len() {
            let t = lines[j].trim();
            if t.is_empty() || t.starts_with("###") {
                break;
            }
            if !is_comment(t)
                && let Some((k, v)) = t.split_once(':')
            {
                headers.push((k.trim().to_string(), v.trim().to_string()));
            }
            j += 1;
        }
        let mut end = j;
        while end < lines.len() && !lines[end].trim().starts_with("###") {
            end += 1;
        }
        let mut body_lines: Vec<&str> = lines[j.min(end)..end].to_vec();
        let mut save_to = None;
        let mut handler = None;
        let mut k = 0;
        let mut kept = Vec::new();
        while k < body_lines.len() {
            let t = body_lines[k].trim();
            if let Some(h) = t.strip_prefix("> {%") {
                let mut script = h.to_string();
                while !script.contains("%}") && k + 1 < body_lines.len() {
                    k += 1;
                    script.push('\n');
                    script.push_str(body_lines[k]);
                }
                handler = Some(script.split("%}").next().unwrap_or("").to_string());
            } else if let Some(p) = t.strip_prefix(">>!") {
                save_to = Some((p.trim().to_string(), true));
            } else if let Some(p) = t.strip_prefix(">>") {
                save_to = Some((p.trim().to_string(), false));
            } else if t.starts_with("<> ") || (t.starts_with("> ") && !t.starts_with("> {%")) {
            } else {
                kept.push(body_lines[k]);
            }
            k += 1;
        }
        body_lines = kept;
        while body_lines.first().is_some_and(|l| l.trim().is_empty()) {
            body_lines.remove(0);
        }
        while body_lines.last().is_some_and(|l| l.trim().is_empty()) {
            body_lines.pop();
        }
        let mut body = Vec::new();
        let mut buf = String::new();
        for l in &body_lines {
            if let Some(p) = l.trim().strip_prefix("< ") {
                if !buf.is_empty() {
                    body.push(Part::Text(std::mem::take(&mut buf)));
                }
                body.push(Part::File(p.trim().to_string()));
                continue;
            }
            if !buf.is_empty() {
                buf.push('\n');
            }
            buf.push_str(l);
        }
        if !buf.is_empty() {
            body.push(Part::Text(buf));
        }
        out.requests.push(Request {
            name,
            method,
            url,
            headers,
            body,
            line,
            start_line: block_start.take().unwrap_or(i),
            end_line: end.saturating_sub(1).max(line),
            no_redirect,
            no_cookie_jar,
            save_to,
            handler,
        });
        i = end;
    }
    out
}

pub fn at_line(file: &HttpFile, line: usize) -> Option<usize> {
    file.requests
        .iter()
        .position(|r| line >= r.start_line && line <= r.end_line)
        .or_else(|| file.requests.iter().rposition(|r| r.line <= line))
}

#[derive(Debug, Clone, Serialize)]
pub struct Stored {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

#[derive(Default, Clone)]
pub struct Session {
    pub responses: HashMap<String, Stored>,
    pub globals: HashMap<String, String>,
    pub cookies: HashMap<String, Vec<(String, String)>>,
}

pub fn env_files(file: &Path, root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut dir = file.parent();
    while let Some(d) = dir {
        for n in ["http-client.env.json", "http-client.private.env.json"] {
            let p = d.join(n);
            if p.is_file() {
                out.push(p);
            }
        }
        if !out.is_empty() || d == root || !d.starts_with(root) {
            break;
        }
        dir = d.parent();
    }
    out
}

fn read_json(p: &Path) -> Option<serde_json::Map<String, Value>> {
    match serde_json::from_str::<Value>(&std::fs::read_to_string(p).ok()?).ok()? {
        Value::Object(m) => Some(m),
        _ => None,
    }
}

pub fn env_names(file: &Path, root: &Path) -> Vec<String> {
    let mut names: Vec<String> = env_files(file, root)
        .iter()
        .filter_map(|p| read_json(p))
        .flat_map(|m| m.into_iter().map(|(k, _)| k))
        .filter(|k| k != "$shared")
        .collect();
    names.sort();
    names.dedup();
    names
}

fn scalar(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

pub fn env_vars(file: &Path, root: &Path, env: Option<&str>) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for p in env_files(file, root) {
        let Some(m) = read_json(&p) else { continue };
        for key in ["$shared"].into_iter().chain(env) {
            if let Some(Value::Object(vars)) = m.get(key) {
                for (k, v) in vars {
                    out.insert(k.clone(), scalar(v));
                }
            }
        }
    }
    out
}

fn random_u64() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u64(N.fetch_add(1, Ordering::Relaxed));
    h.write_u128(SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
    h.finish()
}

fn uuid() -> String {
    let a = random_u64();
    let b = random_u64();
    let x = ((a as u128) << 64) | b as u128;
    let x = (x & !(0xf000u128 << 64)) | (0x4000u128 << 64);
    let x = (x & !(0xc000_0000_0000_0000u128)) | 0x8000_0000_0000_0000u128;
    let s = format!("{x:032x}");
    format!("{}-{}-{}-{}-{}", &s[..8], &s[8..12], &s[12..16], &s[16..20], &s[20..])
}

pub fn iso_time(secs: u64) -> String {
    let days = (secs / 86400) as i64;
    let rem = secs % 86400;
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

pub fn json_path<'a>(v: &'a Value, path: &str) -> Option<&'a Value> {
    let path = path.trim().trim_start_matches('$').trim_start_matches('.');
    let mut cur = v;
    for seg in path.split('.').filter(|s| !s.is_empty()) {
        let (key, idx) = match seg.find('[') {
            Some(i) => (&seg[..i], Some(&seg[i..])),
            None => (seg, None),
        };
        if !key.is_empty() {
            cur = match cur {
                Value::Array(a) => a.get(key.parse::<usize>().ok()?)?,
                _ => cur.get(key)?,
            };
        }
        if let Some(mut rest) = idx {
            while let Some(r) = rest.strip_prefix('[') {
                let close = r.find(']')?;
                let k = r[..close].trim_matches(['\'', '"']);
                cur = match k.parse::<usize>() {
                    Ok(n) => cur.get(n)?,
                    Err(_) => cur.get(k)?,
                };
                rest = &r[close + 1..];
            }
        }
    }
    Some(cur)
}

fn response_ref(session: &Session, expr: &str) -> Option<String> {
    let (name, rest) = expr.split_once(".response.")?;
    let stored = session.responses.get(name)?;
    if let Some(p) = rest.strip_prefix("body") {
        let p = p.trim_start_matches('.');
        if p.is_empty() || p == "*" {
            return Some(stored.body.clone());
        }
        let v: Value = serde_json::from_str(&stored.body).ok()?;
        return json_path(&v, p).map(scalar);
    }
    let h = rest.strip_prefix("headers.")?;
    stored.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(h)).map(|(_, v)| v.clone())
}

fn dynamic(expr: &str) -> Option<String> {
    let e = expr.strip_prefix('$')?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    Some(match e {
        "uuid" | "random.uuid" => uuid(),
        "timestamp" => now.as_secs().to_string(),
        "isoTimestamp" => iso_time(now.as_secs()),
        "randomInt" => (random_u64() % 1001).to_string(),
        "random.alphabetic(10)" | "random.alphanumeric(10)" => {
            (0..10).map(|_| (b'a' + (random_u64() % 26) as u8) as char).collect()
        }
        _ => {
            if let Some(name) = e.strip_prefix("credential.").or_else(|| e.strip_prefix("keychain.")) {
                return crate::features::credentials::get(name);
            }
            if let Some(name) = e.strip_prefix("processEnv.").or_else(|| e.strip_prefix("env.")) {
                return Some(std::env::var(name).unwrap_or_default());
            }
            if let Some(args) = e.strip_prefix("random.integer(").and_then(|s| s.strip_suffix(')')) {
                let mut it = args.split(',').map(|s| s.trim().parse::<i64>());
                let lo = it.next().and_then(|r| r.ok()).unwrap_or(0);
                let hi = it.next().and_then(|r| r.ok()).unwrap_or(1000).max(lo + 1);
                return Some((lo + (random_u64() % (hi - lo) as u64) as i64).to_string());
            }
            return None;
        }
    })
}

pub struct Vars<'a> {
    pub file: &'a [(String, String)],
    pub env: &'a HashMap<String, String>,
    pub session: &'a Session,
}

impl Vars<'_> {
    fn lookup(&self, name: &str) -> Option<String> {
        if let Some(v) = dynamic(name) {
            return Some(v);
        }
        if let Some(v) = response_ref(self.session, name) {
            return Some(v);
        }
        if let Some(v) = self.session.globals.get(name) {
            return Some(v.clone());
        }
        if let Some((_, v)) = self.file.iter().rev().find(|(k, _)| k == name) {
            return Some(v.clone());
        }
        self.env.get(name).cloned()
    }

    pub fn resolve(&self, s: &str, missing: &mut Vec<String>) -> String {
        self.resolve_depth(s, missing, 0)
    }

    fn resolve_depth(&self, s: &str, missing: &mut Vec<String>, depth: usize) -> String {
        let mut out = String::with_capacity(s.len());
        let mut rest = s;
        while let Some(i) = rest.find("{{") {
            out.push_str(&rest[..i]);
            let Some(close) = rest[i + 2..].find("}}") else {
                out.push_str(&rest[i..]);
                return out;
            };
            let name = rest[i + 2..i + 2 + close].trim();
            match self.lookup(name) {
                Some(v) if depth < 8 && v.contains("{{") => out.push_str(&self.resolve_depth(&v, missing, depth + 1)),
                Some(v) => out.push_str(&v),
                None => {
                    if !missing.iter().any(|m| m == name) {
                        missing.push(name.to_string());
                    }
                    out.push_str(&rest[i..i + 4 + close]);
                }
            }
            rest = &rest[i + 4 + close..];
        }
        out.push_str(rest);
        out
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Resolved {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub missing: Vec<String>,
}

fn inside(root: &Path, p: &Path) -> Result<PathBuf, String> {
    let abs = if p.is_absolute() { p.to_path_buf() } else { root.join(p) };
    let parent = abs.parent().ok_or("invalid path")?;
    let canon = parent.canonicalize().map_err(|e| format!("{}: {e}", parent.display()))?;
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    if !canon.starts_with(&root) {
        return Err(format!("{} is outside the project", p.display()));
    }
    Ok(canon.join(abs.file_name().ok_or("invalid path")?))
}

pub fn resolve(req: &Request, vars: &Vars, dir: &Path, root: &Path) -> Result<Resolved, String> {
    let mut missing = Vec::new();
    let mut url = vars.resolve(&req.url, &mut missing);
    if !url.contains("://") && req.method != "GRPC" {
        url = format!("{}://{}", if req.method == "WEBSOCKET" { "ws" } else { "http" }, url.trim_start_matches('/'));
    }
    let headers: Vec<(String, String)> =
        req.headers.iter().map(|(k, v)| (vars.resolve(k, &mut missing), vars.resolve(v, &mut missing))).collect();
    let mut body = Vec::new();
    for part in &req.body {
        match part {
            Part::Text(t) => body.extend_from_slice(vars.resolve(t, &mut missing).as_bytes()),
            Part::File(f) => {
                let f = vars.resolve(f, &mut missing);
                let base = if Path::new(&f).is_absolute() { PathBuf::from(&f) } else { dir.join(&f) };
                let p = inside(root, &base)?;
                body.extend(std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))?);
            }
        }
    }
    let mut headers = headers;
    let mut method = req.method.clone();
    if method == "GRAPHQL" {
        let text = String::from_utf8_lossy(&body).into_owned();
        let (query, variables) = split_graphql(&text);
        body = serde_json::to_vec(&serde_json::json!({ "query": query, "variables": variables })).unwrap_or_default();
        method = "POST".into();
        if !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("content-type")) {
            headers.push(("Content-Type".into(), "application/json".into()));
        }
    }
    Ok(Resolved { method, url, headers, body, missing })
}

pub fn split_graphql(text: &str) -> (String, Value) {
    let t = text.trim_end();
    if t.ends_with('}') {
        let mut depth = 0i32;
        for (i, c) in t.char_indices().rev() {
            match c {
                '}' => depth += 1,
                '{' => {
                    depth -= 1;
                    if depth == 0 {
                        let tail = &t[i..];
                        let head = t[..i].trim_end();
                        if (head.ends_with('}') || head.is_empty())
                            && let Ok(v) = serde_json::from_str::<Value>(tail)
                            && !head.is_empty()
                        {
                            return (head.to_string(), v);
                        }
                        break;
                    }
                }
                _ => {}
            }
        }
    }
    (t.to_string(), Value::Object(Default::default()))
}

fn ws_send(r: &Resolved) -> Result<Response, String> {
    use netwrd::ws::Message;
    let text = String::from_utf8_lossy(&r.body).into_owned();
    let (url, headers) = (r.url.clone(), r.headers.clone());
    let started = Instant::now();
    // The script is the request body: messages separated by "===" lines; "wait-for-server" waits for one answer first.
    let log = crate::net::block(async move {
        let parsed = url::Url::parse(&url).map_err(|e| format!("{url}: {e}"))?;
        let client = crate::net::client(&parsed, Duration::from_secs(60), "Cascade IDE HTTP Client");
        let mut ws =
            netwrd::ws::connect_with(&client, &url, &[], &headers).await.map_err(|e| format!("WebSocket: {e:#}"))?;
        let mut log: Vec<String> = Vec::new();
        /// Reads until `want` messages came (0: any number), the time runs out or the socket closes; false once closed.
        async fn read_for(
            ws: &mut netwrd::ws::WebSocket<netwrd::stream::Stream>,
            secs: u64,
            want: usize,
            log: &mut Vec<String>,
        ) -> bool {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(secs);
            let mut got = 0;
            while want == 0 || got < want {
                match tokio::time::timeout_at(deadline, ws.recv()).await {
                    Err(_) => break,
                    Ok(Ok(Some(Message::Text(t)))) => {
                        log.push(format!("⇐ {t}"));
                        got += 1;
                    }
                    Ok(Ok(Some(Message::Binary(b)))) => {
                        log.push(format!("⇐ <{} bytes binary>", b.len()));
                        got += 1;
                    }
                    Ok(Ok(Some(Message::Close(c)))) => {
                        log.push(format!(
                            "⇐ close {}",
                            c.map(|(code, reason)| format!("{code} {reason}")).unwrap_or_default()
                        ));
                        return false;
                    }
                    Ok(Ok(Some(_))) => {}
                    Ok(Ok(None)) => return false,
                    Ok(Err(e)) => {
                        log.push(format!("⚠ {e:#}"));
                        return false;
                    }
                }
            }
            true
        }
        let mut open = true;
        for chunk in text.split("\n===").map(str::trim).filter(|c| !c.is_empty()) {
            let (directive, msg) = match chunk.strip_prefix("wait-for-server") {
                Some(rest) => (true, rest.trim()),
                None => (false, chunk),
            };
            if directive && open {
                open = read_for(&mut ws, 10, 1, &mut log).await;
            }
            if !msg.is_empty() && open {
                ws.send(Message::Text(msg.to_string())).await.map_err(|e| format!("{e:#}"))?;
                log.push(format!("⇒ {msg}"));
            }
        }
        if open {
            read_for(&mut ws, if text.trim().is_empty() { 5 } else { 3 }, 0, &mut log).await;
            let _ = ws.close(1000, "").await;
        }
        Ok::<_, String>(log)
    })??;
    let body = log.join("\n");
    Ok(Response {
        status: 101,
        reason: "WebSocket".into(),
        url: r.url.clone(),
        headers: Vec::new(),
        size: body.len(),
        body,
        binary: false,
        truncated: false,
        content_type: "text/plain".into(),
        language: None,
        millis: started.elapsed().as_millis(),
        saved_to: None,
        request: r.clone(),
        handler_log: vec![format!("{} message(s)", log.len())],
    })
}

fn grpc_send(r: &Resolved) -> Result<Response, String> {
    let grpcurl = crate::which::which("grpcurl")
        .map_err(|_| "gRPC requests need grpcurl: https://github.com/fullstorydev/grpcurl")?;
    let url = r.url.trim();
    let (tls, rest) = if let Some(x) = url.strip_prefix("grpcs://").or_else(|| url.strip_prefix("https://")) {
        (true, x)
    } else {
        (false, url.trim_start_matches("grpc://").trim_start_matches("http://"))
    };
    let (host, method) = rest.split_once('/').ok_or("use GRPC host:port/package.Service/Method")?;
    let mut cmd = std::process::Command::new(grpcurl);
    if !tls {
        cmd.arg("-plaintext");
    }
    for (k, v) in &r.headers {
        cmd.args(["-H", &format!("{k}: {v}")]);
    }
    let body = String::from_utf8_lossy(&r.body).into_owned();
    cmd.args(["-d", if body.trim().is_empty() { "{}" } else { body.trim() }, host, method]);
    let started = Instant::now();
    let out = cmd.output().map_err(|e| e.to_string())?;
    let ok = out.status.success();
    let text = if ok {
        String::from_utf8_lossy(&out.stdout).into_owned()
    } else {
        String::from_utf8_lossy(&out.stderr).into_owned()
    };
    let pretty = serde_json::from_str::<Value>(&text).ok().and_then(|v| serde_json::to_string_pretty(&v).ok());
    Ok(Response {
        status: if ok { 200 } else { 500 },
        reason: if ok { "OK".into() } else { "gRPC error".into() },
        url: r.url.clone(),
        headers: Vec::new(),
        size: text.len(),
        language: pretty.as_ref().map(|_| "json".to_string()),
        body: pretty.unwrap_or(text),
        binary: false,
        truncated: false,
        content_type: "application/grpc".into(),
        millis: started.elapsed().as_millis(),
        saved_to: None,
        request: r.clone(),
        handler_log: Vec::new(),
    })
}

#[derive(Debug, Clone, Serialize)]
pub struct Response {
    pub status: u16,
    pub reason: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: String,
    pub binary: bool,
    pub truncated: bool,
    pub size: usize,
    pub content_type: String,
    pub language: Option<String>,
    pub millis: u128,
    pub saved_to: Option<String>,
    pub request: Resolved,
    pub handler_log: Vec<String>,
}

fn language_for(ct: &str) -> Option<&'static str> {
    let ct = ct.to_ascii_lowercase();
    Some(if ct.contains("json") {
        "json"
    } else if ct.contains("html") {
        "html"
    } else if ct.contains("xml") {
        "xml"
    } else if ct.contains("javascript") {
        "javascript"
    } else if ct.contains("css") {
        "css"
    } else if ct.contains("yaml") {
        "yaml"
    } else {
        return None;
    })
}

fn is_text(ct: &str, bytes: &[u8]) -> bool {
    let ct = ct.to_ascii_lowercase();
    if ct.starts_with("text/")
        || language_for(&ct).is_some()
        || ct.contains("form-urlencoded")
        || ct.contains("graphql")
    {
        return true;
    }
    if ct.starts_with("image/")
        || ct.starts_with("audio/")
        || ct.starts_with("video/")
        || ct.contains("octet-stream")
        || ct.contains("zip")
        || ct.contains("pdf")
    {
        return false;
    }
    let head = &bytes[..bytes.len().min(4096)];
    !head.contains(&0) && std::str::from_utf8(head).is_ok_or_partial()
}

trait Utf8Partial {
    fn is_ok_or_partial(&self) -> bool;
}

impl Utf8Partial for Result<&str, std::str::Utf8Error> {
    fn is_ok_or_partial(&self) -> bool {
        match self {
            Ok(_) => true,
            Err(e) => e.error_len().is_none(),
        }
    }
}

fn cookie_domain(url: &str) -> String {
    let after = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    after
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .rsplit('@')
        .next()
        .unwrap_or("")
        .split(':')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase()
}

pub fn send(req: &Request, r: Resolved, session: &mut Session, dir: &Path, root: &Path) -> Result<Response, String> {
    if r.method == "WEBSOCKET" {
        return ws_send(&r);
    }
    if r.method == "GRPC" {
        return grpc_send(&r);
    }
    let agent = crate::net::Agent::new(
        Duration::from_secs(60),
        if req.no_redirect { 0 } else { 10 },
        "Cascade IDE HTTP Client",
    );
    let mut builder = crate::net::http::Request::builder().method(r.method.as_str()).uri(r.url.as_str());
    let domain = cookie_domain(&r.url);
    let mut has_cookie = false;
    for (k, v) in &r.headers {
        has_cookie |= k.eq_ignore_ascii_case("cookie");
        builder = builder.header(k.as_str(), v.as_str());
    }
    if !req.no_cookie_jar
        && !has_cookie
        && let Some(c) = session.cookies.get(&domain).filter(|c| !c.is_empty())
    {
        builder = builder.header("Cookie", c.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("; "));
    }
    let started = Instant::now();
    let result = if r.body.is_empty() {
        agent.run(builder.body(()).map_err(|e| e.to_string())?)
    } else {
        agent.run(builder.body(r.body.clone()).map_err(|e| e.to_string())?)
    };
    let mut resp = result.map_err(|e| e.to_string())?;
    let status = resp.status();
    let final_url = resp.get_uri().to_string();
    let headers: Vec<(String, String)> = resp
        .headers()
        .iter()
        .map(|(k, v)| (k.as_str().to_string(), String::from_utf8_lossy(v.as_bytes()).into_owned()))
        .collect();
    let bytes = if r.method == "HEAD" {
        Vec::new()
    } else {
        resp.body_mut().with_config().limit(BODY_LIMIT).read_to_vec().map_err(|e| e.to_string())?
    };
    let millis = started.elapsed().as_millis();
    if !req.no_cookie_jar {
        let jar = session.cookies.entry(domain).or_default();
        for (k, v) in &headers {
            if !k.eq_ignore_ascii_case("set-cookie") {
                continue;
            }
            let Some((name, value)) = v.split(';').next().and_then(|kv| kv.split_once('=')) else { continue };
            let (name, value) = (name.trim().to_string(), value.trim().to_string());
            jar.retain(|(n, _)| *n != name);
            let expired = v.to_ascii_lowercase().contains("max-age=0") || value.is_empty();
            if !expired {
                jar.push((name, value));
            }
        }
    }
    let content_type = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
        .map(|(_, v)| v.clone())
        .unwrap_or_default();
    let binary = !bytes.is_empty() && !is_text(&content_type, &bytes);
    let mut body = if binary { String::new() } else { String::from_utf8_lossy(&bytes).into_owned() };
    let mut language = language_for(&content_type).map(str::to_string);
    if language.is_none() && !binary {
        let t = body.trim_start();
        if (t.starts_with('{') || t.starts_with('[')) && serde_json::from_str::<Value>(&body).is_ok() {
            language = Some("json".into());
        }
    }
    let stored_body = body.clone();
    if language.as_deref() == Some("json")
        && let Ok(v) = serde_json::from_str::<Value>(&body)
    {
        body = serde_json::to_string_pretty(&v).unwrap_or(body);
    }
    let truncated = body.len() > SHOW_LIMIT;
    if truncated {
        let mut cut = SHOW_LIMIT;
        while !body.is_char_boundary(cut) {
            cut -= 1;
        }
        body.truncate(cut);
    }
    let mut saved_to = None;
    if let Some((target, overwrite)) = &req.save_to {
        let target = Vars { file: &[], env: &HashMap::new(), session }.resolve(target, &mut Vec::new());
        let base = if Path::new(&target).is_absolute() { PathBuf::from(&target) } else { dir.join(&target) };
        let mut p = inside(root, &base)?;
        if !overwrite {
            let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            let ext = p.extension().map(|s| format!(".{}", s.to_string_lossy())).unwrap_or_default();
            let mut n = 1;
            while p.exists() {
                p = p.with_file_name(format!("{stem}-{n}{ext}"));
                n += 1;
            }
        }
        std::fs::write(&p, &bytes).map_err(|e| format!("{}: {e}", p.display()))?;
        saved_to = Some(p.to_string_lossy().into_owned());
    }
    let stored = Stored { status: status.as_u16(), headers: headers.clone(), body: stored_body };
    let handler_log = req.handler.as_deref().map(|h| run_handler(h, &stored, session)).unwrap_or_default();
    if let Some(name) = &req.name {
        session.responses.insert(name.clone(), stored);
    }
    Ok(Response {
        status: status.as_u16(),
        reason: status.canonical_reason().unwrap_or("").to_string(),
        url: final_url,
        headers,
        body,
        binary,
        truncated,
        size: bytes.len(),
        content_type,
        language,
        millis,
        saved_to,
        request: r,
        handler_log,
    })
}

fn handler_value(expr: &str, stored: &Stored) -> Option<String> {
    let e = expr.trim();
    if let Some(s) = e
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .or_else(|| e.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
    {
        return Some(s.to_string());
    }
    if e == "response.status" {
        return Some(stored.status.to_string());
    }
    if let Some(h) = e.strip_prefix("response.headers.valueOf(").and_then(|s| s.strip_suffix(')')) {
        let h = h.trim().trim_matches(['"', '\'']);
        return stored.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(h)).map(|(_, v)| v.clone());
    }
    let p = e.strip_prefix("response.body")?;
    if p.is_empty() {
        return Some(stored.body.clone());
    }
    let v: Value = serde_json::from_str(&stored.body).ok()?;
    json_path(&v, p).map(scalar)
}

pub fn run_handler(script: &str, stored: &Stored, session: &mut Session) -> Vec<String> {
    let mut log = Vec::new();
    for stmt in script.split([';', '\n']).map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(args) = stmt.strip_prefix("client.global.set(").and_then(|s| s.strip_suffix(')')) {
            let Some((k, v)) = args.split_once(',') else { continue };
            let k = k.trim().trim_matches(['"', '\'']).to_string();
            match handler_value(v, stored) {
                Some(v) => {
                    log.push(format!(
                        "{k} = {}",
                        if v.len() > 60 {
                            format!("{}…", &v[..v.char_indices().nth(60).map(|(i, _)| i).unwrap_or(v.len())])
                        } else {
                            v.clone()
                        }
                    ));
                    session.globals.insert(k, v);
                }
                None => log.push(format!("{k}: could not read {}", v.trim())),
            }
        } else if let Some(args) = stmt.strip_prefix("client.global.clear(").and_then(|s| s.strip_suffix(')')) {
            session.globals.remove(args.trim().trim_matches(['"', '\'']));
        } else if stmt.starts_with("client.global.clearAll") {
            session.globals.clear();
        } else if let Some(args) = stmt.strip_prefix("client.log(").and_then(|s| s.strip_suffix(')')) {
            log.push(handler_value(args, stored).unwrap_or_else(|| args.to_string()));
        } else if (stmt.starts_with("client.test(") || stmt.starts_with("client.assert("))
            && let Some(ok) = check_assert(stmt, stored)
        {
            log.push(if ok { format!("✓ {stmt}") } else { format!("✗ {stmt}") });
        }
    }
    log
}

fn check_assert(stmt: &str, stored: &Stored) -> Option<bool> {
    let inner = stmt.split_once("assert(")?.1;
    let cond = inner.split([',', ')']).next()?.trim();
    for op in ["===", "!==", "==", "!="] {
        if let Some((a, b)) = cond.split_once(op) {
            let a = handler_value(a, stored).unwrap_or_else(|| a.trim().to_string());
            let b = handler_value(b, stored).unwrap_or_else(|| b.trim().to_string());
            let eq = a == b;
            return Some(if op.starts_with('!') { !eq } else { eq });
        }
    }
    None
}

fn shell_quote(s: &str) -> String {
    if !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_./:=@,+%".contains(c)) {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

pub fn to_curl(r: &Resolved) -> String {
    let implied = if r.body.is_empty() { "GET" } else { "POST" };
    let mut parts = vec![if r.method == implied {
        format!("curl {}", shell_quote(&r.url))
    } else {
        format!("curl -X {} {}", r.method, shell_quote(&r.url))
    }];
    for (k, v) in &r.headers {
        parts.push(format!("-H {}", shell_quote(&format!("{k}: {v}"))));
    }
    if !r.body.is_empty() {
        parts.push(format!("--data-raw {}", shell_quote(&String::from_utf8_lossy(&r.body))));
    }
    parts.join(" \\\n  ")
}

fn split_shell(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut has = false;
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                has = true;
                for c in chars.by_ref() {
                    if c == '\'' {
                        break;
                    }
                    cur.push(c);
                }
            }
            '"' => {
                has = true;
                while let Some(c) = chars.next() {
                    match c {
                        '"' => break,
                        '\\' => {
                            if let Some(n) = chars.next() {
                                if !matches!(n, '"' | '\\' | '$' | '`') {
                                    cur.push('\\');
                                }
                                cur.push(n);
                            }
                        }
                        _ => cur.push(c),
                    }
                }
            }
            '\\' => match chars.next() {
                Some('\n') | Some('\r') => {}
                Some(n) => {
                    has = true;
                    cur.push(n);
                }
                None => {}
            },
            '^' if chars.peek().is_some_and(|c| *c == '\n' || *c == '\r') => {}
            c if c.is_whitespace() => {
                if has {
                    out.push(std::mem::take(&mut cur));
                    has = false;
                }
            }
            c => {
                has = true;
                cur.push(c);
            }
        }
    }
    if has {
        out.push(cur);
    }
    out
}

pub fn from_curl(cmd: &str) -> Result<String, String> {
    let args = split_shell(cmd.trim());
    if args.first().map(String::as_str) != Some("curl") {
        return Err("not a curl command".into());
    }
    let mut method = None;
    let mut url = None;
    let mut headers: Vec<String> = Vec::new();
    let mut data: Vec<String> = Vec::new();
    let mut get = false;
    let mut it = args.into_iter().skip(1);
    while let Some(a) = it.next() {
        let (flag, inline) = match a.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f.to_string(), Some(v.to_string())),
            _ => (a.clone(), None),
        };
        let val = |it: &mut dyn Iterator<Item = String>| inline.clone().or_else(|| it.next()).unwrap_or_default();
        match flag.as_str() {
            "-X" | "--request" => method = Some(val(&mut it).to_uppercase()),
            "-H" | "--header" => headers.push(val(&mut it)),
            "-d" | "--data" | "--data-raw" | "--data-binary" | "--data-ascii" | "--json" => {
                let v = val(&mut it);
                if flag == "--json" {
                    headers.push("Content-Type: application/json".into());
                    headers.push("Accept: application/json".into());
                }
                data.push(match v.strip_prefix('@') {
                    Some(f) if flag != "--data-raw" => format!("< {f}"),
                    _ => v,
                });
            }
            "--data-urlencode" => data.push(val(&mut it)),
            "-u" | "--user" => {
                let v = val(&mut it);
                headers.push(format!("Authorization: Basic {}", base64(v.as_bytes())));
            }
            "-A" | "--user-agent" => headers.push(format!("User-Agent: {}", val(&mut it))),
            "-b" | "--cookie" => headers.push(format!("Cookie: {}", val(&mut it))),
            "-e" | "--referer" => headers.push(format!("Referer: {}", val(&mut it))),
            "-G" | "--get" => get = true,
            "-I" | "--head" => method = Some("HEAD".into()),
            "--url" => url = Some(val(&mut it)),
            "-o" | "--output" | "-m" | "--max-time" | "--connect-timeout" | "-w" | "--write-out" | "-x" | "--proxy"
            | "--retry" | "-K" | "--config" | "--cacert" | "--cert" | "--key" => {
                val(&mut it);
            }
            f if f.starts_with('-') => {}
            _ => {
                if url.is_none() {
                    url = Some(a);
                }
            }
        }
    }
    let mut url = url.ok_or("no URL in the curl command")?;
    if get && !data.is_empty() {
        url.push(if url.contains('?') { '&' } else { '?' });
        url.push_str(&data.join("&"));
        data.clear();
    }
    let method = method.unwrap_or_else(|| if data.is_empty() { "GET".into() } else { "POST".into() });
    if !data.is_empty() && !headers.iter().any(|h| h.to_ascii_lowercase().starts_with("content-type")) {
        headers.push("Content-Type: application/x-www-form-urlencoded".into());
    }
    let mut out = format!("{method} {url}\n");
    for h in headers {
        out.push_str(&h);
        out.push('\n');
    }
    if !data.is_empty() {
        out.push('\n');
        let body = data.join("&");
        match serde_json::from_str::<Value>(&body) {
            Ok(v) if body.trim_start().starts_with(['{', '[']) => {
                out.push_str(&serde_json::to_string_pretty(&v).unwrap_or(body))
            }
            _ => out.push_str(&body),
        }
        out.push('\n');
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "@host = localhost:{{port}}\n\n### Login\nPOST http://{{host}}/login\nContent-Type: application/json\n\n{\"user\": \"{{user}}\"}\n\n> {%\n  client.global.set(\"token\", response.body.data.token);\n%}\n\n###\n# @name items\n# @no-redirect\nGET http://{{host}}/items\n    ?page=1\n    &size=10\nAuthorization: Bearer {{token}}\n\n###\nhttps://example.com/upload\n\n< ./data.json\n>>! out.json\n";

    #[test]
    fn parses_requests() {
        let f = parse(FILE);
        assert_eq!(f.vars, vec![("host".to_string(), "localhost:{{port}}".to_string())]);
        assert_eq!(f.requests.len(), 3);
        let a = &f.requests[0];
        assert_eq!(a.name.as_deref(), Some("Login"));
        assert_eq!((a.method.as_str(), a.url.as_str()), ("POST", "http://{{host}}/login"));
        assert_eq!(a.body, vec![Part::Text("{\"user\": \"{{user}}\"}".into())]);
        assert!(a.handler.as_deref().unwrap().contains("client.global.set"));
        let b = &f.requests[1];
        assert_eq!(b.name.as_deref(), Some("items"));
        assert!(b.no_redirect);
        assert_eq!(b.url, "http://{{host}}/items?page=1&size=10");
        assert_eq!(b.headers, vec![("Authorization".into(), "Bearer {{token}}".into())]);
        assert!(b.body.is_empty());
        let c = &f.requests[2];
        assert_eq!(c.method, "GET");
        assert_eq!(c.body, vec![Part::File("./data.json".into())]);
        assert_eq!(c.save_to, Some(("out.json".into(), true)));
        assert_eq!(at_line(&f, 17), Some(1));
        assert_eq!(at_line(&f, 3), Some(0));
    }

    #[test]
    fn resolves_variables_and_handlers() {
        let f = parse(FILE);
        let mut session = Session::default();
        let stored = Stored {
            status: 200,
            headers: vec![("X-Id".into(), "7".into())],
            body: r#"{"data":{"token":"abc","list":[{"id":5}]}}"#.into(),
        };
        let log = run_handler(f.requests[0].handler.as_deref().unwrap(), &stored, &mut session);
        assert_eq!(log, vec!["token = abc"]);
        session.responses.insert("login".into(), stored);
        let env: HashMap<String, String> =
            [("port".to_string(), "8080".to_string()), ("user".to_string(), "ann".to_string())].into();
        let vars = Vars { file: &f.vars, env: &env, session: &session };
        let dir = std::env::temp_dir();
        let r = resolve(&f.requests[1], &vars, &dir, &dir).unwrap();
        assert_eq!(r.url, "http://localhost:8080/items?page=1&size=10");
        assert_eq!(r.headers[0].1, "Bearer abc");
        assert!(r.missing.is_empty());
        let mut missing = Vec::new();
        assert_eq!(
            vars.resolve(
                "{{login.response.body.$.data.list[0].id}}-{{login.response.headers.x-id}}-{{nope}}",
                &mut missing
            ),
            "5-7-{{nope}}"
        );
        assert_eq!(missing, vec!["nope"]);
        assert_eq!(vars.resolve("{{$uuid}}", &mut missing).len(), 36);
        assert_eq!(iso_time(0), "1970-01-01T00:00:00Z");
        assert_eq!(iso_time(1_700_000_000), "2023-11-14T22:13:20Z");
    }

    #[test]
    fn handles_graphql_and_new_methods() {
        let (q, v) = split_graphql("query Q($id: ID!) {\n  user(id: $id) { name }\n}\n\n{ \"id\": 5 }\n");
        assert_eq!(q, "query Q($id: ID!) {\n  user(id: $id) { name }\n}");
        assert_eq!(v["id"], 5);
        let (q, v) = split_graphql("{ users { id } }");
        assert_eq!((q.as_str(), v.as_object().unwrap().len()), ("{ users { id } }", 0));
        let f = parse(
            "GRAPHQL http://x/graphql\n\n{ a }\n\n###\nws://localhost:1/s\n\n{\"hi\":1}\n===\nbye\n\n###\nGRPC localhost:50051/pkg.S/M\n\n{}\n",
        );
        assert_eq!(
            f.requests.iter().map(|r| r.method.as_str()).collect::<Vec<_>>(),
            vec!["GRAPHQL", "WEBSOCKET", "GRPC"]
        );
        let r = resolve(
            &f.requests[0],
            &Vars { file: &[], env: &HashMap::new(), session: &Session::default() },
            Path::new("."),
            Path::new("."),
        )
        .unwrap();
        assert_eq!(r.method, "POST");
        assert_eq!(String::from_utf8(r.body).unwrap(), r#"{"query":"{ a }","variables":{}}"#);
    }

    #[test]
    fn converts_curl() {
        let http = from_curl("curl -X PUT 'https://api.test/x?a=1' \\\n -H 'Content-Type: application/json' -H \"Authorization: Bearer t\" --data-raw '{\"a\":1}'").unwrap();
        assert_eq!(
            http,
            "PUT https://api.test/x?a=1\nContent-Type: application/json\nAuthorization: Bearer t\n\n{\n  \"a\": 1\n}\n"
        );
        let f = parse(&http);
        let r = resolve(
            &f.requests[0],
            &Vars { file: &[], env: &HashMap::new(), session: &Session::default() },
            Path::new("."),
            Path::new("."),
        )
        .unwrap();
        let curl = to_curl(&r);
        assert!(curl.starts_with("curl -X PUT 'https://api.test/x?a=1'"), "{curl}");
        assert_eq!(from_curl(&curl).unwrap().lines().next(), Some("PUT https://api.test/x?a=1"));
        assert_eq!(base64(b"user:pass"), "dXNlcjpwYXNz");
        assert_eq!(
            from_curl("curl example.com -d a=1").unwrap(),
            "POST example.com\nContent-Type: application/x-www-form-urlencoded\n\na=1\n"
        );
    }

    #[test]
    fn sends_real_requests() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for _ in 0..2 {
                let (mut s, _) = listener.accept().unwrap();
                let mut buf = vec![0u8; 8192];
                let mut got = Vec::new();
                loop {
                    let n = s.read(&mut buf).unwrap();
                    got.extend_from_slice(&buf[..n]);
                    let text = String::from_utf8_lossy(&got).to_string();
                    if let Some(h) = text.find("\r\n\r\n") {
                        let len = text[..h]
                            .lines()
                            .find_map(|l| {
                                l.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .map(|v| v.trim().parse::<usize>().unwrap_or(0))
                            })
                            .unwrap_or(0);
                        if got.len() >= h + 4 + len {
                            break;
                        }
                    }
                    if n == 0 {
                        break;
                    }
                }
                let req = String::from_utf8_lossy(&got).into_owned();
                seen.push(req);
                let body = r#"{"token":"xyz"}"#;
                write!(s, "HTTP/1.1 201 Created\r\nContent-Type: application/json\r\nSet-Cookie: sid=42; Path=/\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            }
            seen
        });
        let text = format!(
            "### login\nPOST http://127.0.0.1:{port}/a\nContent-Type: application/json\n\n{{\"x\": {{{{$randomInt}}}}}}\n\n> {{% client.global.set(\"tok\", response.body.token) %}}\n\n###\nGET http://127.0.0.1:{port}/b\nX-Tok: {{{{tok}}}}\n"
        );
        let f = parse(&text);
        let mut session = Session::default();
        let dir = std::env::temp_dir();
        for req in &f.requests {
            let env = HashMap::new();
            let vars = Vars { file: &f.vars, env: &env, session: &session };
            let r = resolve(req, &vars, &dir, &dir).unwrap();
            let resp = send(req, r, &mut session, &dir, &dir).unwrap();
            assert_eq!(resp.status, 201);
            assert_eq!(resp.language.as_deref(), Some("json"));
            assert!(resp.body.contains("\"token\": \"xyz\""));
        }
        let seen = server.join().unwrap();
        assert!(seen[0].starts_with("POST /a"));
        assert!(seen[1].contains("x-tok: xyz") || seen[1].contains("X-Tok: xyz"), "{}", seen[1]);
        assert!(seen[1].to_ascii_lowercase().contains("cookie: sid=42"), "{}", seen[1]);
        assert!(session.responses.contains_key("login"));
    }
}
