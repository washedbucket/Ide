//! The preview server: serves HTML files of the project to the in-app preview with live reload.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

const RELOAD_SCRIPT: &str =
    "<script>(()=>{const s=new EventSource('/__cascadeIde/events');s.onmessage=()=>location.reload();})();</script>";

pub struct Server {
    pub root: PathBuf,
    pub port: u16,
    version: Arc<(Mutex<u64>, Condvar)>,
}

fn content_type(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref() {
        Some("html" | "htm") => "text/html; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("js" | "mjs") => "text/javascript; charset=utf-8",
        Some("json" | "map") => "application/json",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("ico") => "image/x-icon",
        Some("wasm") => "application/wasm",
        Some("woff") => "font/woff",
        Some("woff2") => "font/woff2",
        Some("ttf") => "font/ttf",
        Some("txt" | "md") => "text/plain; charset=utf-8",
        Some("mp4") => "video/mp4",
        Some("webm") => "video/webm",
        Some("mp3") => "audio/mpeg",
        _ => "application/octet-stream",
    }
}

fn decode(path: &str) -> String {
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(b) = u8::from_str_radix(&path[i + 1..i + 3], 16)
        {
            out.push(b);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn respond(stream: &mut TcpStream, status: &str, ctype: &str, body: &[u8]) {
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body);
}

pub fn resolve(root: &Path, url_path: &str) -> Option<PathBuf> {
    let clean = decode(url_path.split(['?', '#']).next().unwrap_or("/"));
    let rel = clean.trim_start_matches('/');
    if rel.split(['/', '\\']).any(|seg| seg == "..") {
        return None;
    }
    let mut p = root.join(rel);
    if p.is_dir() {
        p = p.join("index.html");
    }
    let canon = p.canonicalize().ok()?;
    canon.starts_with(root).then_some(canon)
}

fn handle(mut stream: TcpStream, root: PathBuf, version: Arc<(Mutex<u64>, Condvar)>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let mut reader = BufReader::new(match stream.try_clone() {
        Ok(s) => s,
        Err(_) => return,
    });
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).is_err() {
        return;
    }
    loop {
        let mut h = String::new();
        match reader.read_line(&mut h) {
            Ok(0) | Err(_) => break,
            Ok(_) if h.trim().is_empty() => break,
            _ => {}
        }
    }
    let mut parts = request_line.split_whitespace();
    let (method, path) = (parts.next().unwrap_or(""), parts.next().unwrap_or("/"));
    if method != "GET" && method != "HEAD" {
        respond(&mut stream, "405 Method Not Allowed", "text/plain", b"method not allowed");
        return;
    }
    if path.starts_with("/__cascadeIde/events") {
        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-store\r\nConnection: keep-alive\r\n\r\n: connected\n\n");
        let (lock, cvar) = &*version;
        let mut seen = *lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        loop {
            let guard = lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let (guard, timeout) = cvar.wait_timeout_while(guard, Duration::from_secs(20), |v| *v == seen).unwrap();
            let current = *guard;
            drop(guard);
            let msg: &[u8] = if timeout.timed_out() { b": ping\n\n" } else { b"data: reload\n\n" };
            if stream.write_all(msg).and_then(|_| stream.flush()).is_err() {
                return;
            }
            seen = current;
        }
    }
    let Some(file) = resolve(&root, path) else {
        respond(
            &mut stream,
            "404 Not Found",
            "text/html; charset=utf-8",
            b"<h1>404</h1><p>Not found in this project.</p>",
        );
        return;
    };
    match std::fs::read(&file) {
        Ok(mut body) => {
            let ctype = content_type(&file);
            if ctype.starts_with("text/html") {
                let text = String::from_utf8_lossy(&body).into_owned();
                let injected = match text.rfind("</body>") {
                    Some(i) => format!("{}{RELOAD_SCRIPT}{}", &text[..i], &text[i..]),
                    None => format!("{text}{RELOAD_SCRIPT}"),
                };
                body = injected.into_bytes();
            }
            if method == "HEAD" {
                body.clear();
            }
            respond(&mut stream, "200 OK", ctype, &body);
        }
        Err(_) => respond(&mut stream, "500 Internal Server Error", "text/plain", b"read error"),
    }
}

impl Server {
    pub fn start(root: &Path) -> std::io::Result<Server> {
        let root = root.canonicalize()?;
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let port = listener.local_addr()?.port();
        let version = Arc::new((Mutex::new(0u64), Condvar::new()));
        let (r, v) = (root.clone(), version.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let (r, v) = (r.clone(), v.clone());
                std::thread::spawn(move || handle(stream, r, v));
            }
        });
        Ok(Server { root, port, version })
    }

    pub fn url_for(&self, file: &Path) -> String {
        let rel = file.strip_prefix(&self.root).unwrap_or(Path::new(""));
        let rel: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().replace(' ', "%20")).collect();
        format!("http://127.0.0.1:{}/{}", self.port, rel.join("/"))
    }

    pub fn reload(&self) {
        let (lock, cvar) = &*self.version;
        *lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner) += 1;
        cvar.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    fn get(port: u16, path: &str) -> String {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(s, "GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        out
    }

    #[test]
    fn serves_project_files_with_live_reload_and_blocks_escapes() {
        let dir = std::env::temp_dir().join(format!("cascade-ide-preview-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("site")).unwrap();
        std::fs::write(dir.join("site/index.html"), "<html><body><h1>Hi</h1></body></html>").unwrap();
        std::fs::write(dir.join("site/app.css"), "h1{}").unwrap();
        let server = Server::start(&dir.join("site")).unwrap();
        let page = get(server.port, "/");
        assert!(page.contains("200 OK") && page.contains("<h1>Hi</h1>") && page.contains("/__cascadeIde/events"));
        assert!(get(server.port, "/app.css").contains("text/css"));
        assert!(get(server.port, "/../site/app.css").contains("404"));
        assert!(get(server.port, "/%2e%2e/secret").contains("404"));
        assert!(server.url_for(&dir.join("site/index.html").canonicalize().unwrap()).ends_with("/index.html"));
        std::fs::remove_dir_all(&dir).ok();
    }
}
