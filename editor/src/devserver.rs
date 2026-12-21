//! The built-in development server: serves a web project with live reload, rewrites bare module imports and loads
//! `.env` files, so a page can be previewed without a bundler.

use regex::Regex;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::Duration;

const CLIENT: &str = r#"const es = new EventSource('/__cascadeIde/hmr');
function overlay(msg) {
  let o = document.getElementById('cascade-ide-overlay');
  if (!o) {
    o = document.createElement('div');
    o.id = 'cascade-ide-overlay';
    o.style.cssText = 'position:fixed;inset:0;z-index:2147483647;background:rgba(20,20,24,.92);color:#ff8a8a;font:13px/1.5 ui-monospace,monospace;padding:32px;overflow:auto;white-space:pre-wrap';
    o.onclick = () => o.remove();
    document.documentElement.appendChild(o);
  }
  o.textContent = '[cascade-ide] ' + msg + '\n\nClick to dismiss. Fix the code and save to reload.';
}
es.onmessage = (e) => {
  const m = JSON.parse(e.data);
  if (m.type === 'css') {
    let hit = false;
    document.querySelectorAll('link[rel="stylesheet"]').forEach((l) => {
      const u = new URL(l.href, location.href);
      if (u.pathname === m.path) {
        u.searchParams.set('t', Date.now());
        l.href = u.href;
        hit = true;
      }
    });
    document.querySelectorAll('style[data-cascade-ide-id]').forEach((s) => {
      if (s.dataset.cascadeIdeId === m.path) {
        hit = true;
        fetch(m.path + '?raw&t=' + Date.now()).then((r) => r.text()).then((t) => (s.textContent = t));
      }
    });
    if (!hit) location.reload();
  } else if (m.type === 'reload') location.reload();
  else if (m.type === 'error') overlay(m.message);
  else if (m.type === 'clear') document.getElementById('cascade-ide-overlay')?.remove();
};
window.addEventListener('error', (e) => overlay((e.message || 'error') + '\n' + ((e.error && e.error.stack) || '')));
window.addEventListener('unhandledrejection', (e) => overlay(String((e.reason && e.reason.stack) || e.reason)));
console.log('[cascade-ide] dev server connected');
"#;

const JS_EXT: &[&str] = &["js", "mjs", "cjs", "ts", "mts", "cts", "jsx", "tsx"];
const ASSET_EXT: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "svg", "webp", "avif", "ico", "woff", "woff2", "ttf", "mp4", "webm", "mp3", "wav",
    "wasm", "txt",
];

type EventLog = (Mutex<(u64, Vec<(u64, String)>)>, Condvar);

struct Shared {
    root: PathBuf,
    mode: String,
    env: Value,
    proxy: Vec<(String, String)>,
    esbuild: Option<PathBuf>,
    jsx_source: Option<String>,
    events: EventLog,
    deps: Mutex<(BTreeSet<String>, bool)>,
    failed: Mutex<bool>,
}

pub struct DevServer {
    pub root: PathBuf,
    pub port: u16,
    pub mode: String,
    shared: Arc<Shared>,
}

static CURRENT: OnceLock<Mutex<Option<DevServer>>> = OnceLock::new();

fn current() -> &'static Mutex<Option<DevServer>> {
    CURRENT.get_or_init(|| Mutex::new(None))
}

fn content_type(ext: &str) -> &'static str {
    match ext {
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        "wasm" => "application/wasm",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "txt" | "md" => "text/plain; charset=utf-8",
        e if JS_EXT.contains(&e) => "text/javascript; charset=utf-8",
        _ => "application/octet-stream",
    }
}

pub fn load_env(root: &Path, mode: &str) -> Value {
    let mut vars: Vec<(String, String)> = Vec::new();
    for f in [".env".to_string(), ".env.local".to_string(), format!(".env.{mode}"), format!(".env.{mode}.local")] {
        for line in std::fs::read_to_string(root.join(f)).unwrap_or_default().lines() {
            let l = line.trim().trim_start_matches("export ").trim();
            if l.starts_with('#') {
                continue;
            }
            if let Some((k, v)) = l.split_once('=') {
                let k = k.trim();
                if k.starts_with("VITE_") || k.starts_with("CASCADE_IDE_") || k.starts_with("PUBLIC_") {
                    let v = v.trim();
                    let v = v
                        .strip_prefix('"')
                        .and_then(|x| x.strip_suffix('"'))
                        .or_else(|| v.strip_prefix('\'').and_then(|x| x.strip_suffix('\'')))
                        .unwrap_or(v);
                    vars.retain(|(a, _)| a != k);
                    vars.push((k.to_string(), v.to_string()));
                }
            }
        }
    }
    let mut env = json!({ "MODE": mode, "DEV": mode != "production", "PROD": mode == "production", "BASE_URL": "/", "SSR": false });
    for (k, v) in vars {
        env[k] = json!(v);
    }
    env
}

fn find_esbuild(root: &Path) -> Option<PathBuf> {
    let local = root.join("node_modules/.bin").join(if cfg!(windows) { "esbuild.cmd" } else { "esbuild" });
    if local.is_file() {
        return Some(local);
    }
    crate::which::which("esbuild").ok()
}

fn valid_spec(s: &str) -> bool {
    !s.is_empty()
        && s.len() < 200
        && !s.contains("..")
        && !s.starts_with('-')
        && s.chars().all(|c| c.is_ascii_alphanumeric() || "@/._-".contains(c))
}

fn safe_name(spec: &str) -> String {
    spec.replace('@', "_at_").replace('/', "__")
}

fn import_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r#"(?m)(\bimport\s*(?:[\w*${}\s,]+?\s*from\s*)?|\bexport\s*(?:\*|\{[^}]*\})\s*(?:as\s+\w+\s*)?from\s*|\bimport\s*\(\s*)(['"])([^'"\n]+)(['"])"#).unwrap())
}

fn is_bare(spec: &str) -> bool {
    !(spec.starts_with('.') || spec.starts_with('/') || spec.contains("://") || spec.starts_with("data:"))
}

pub fn rewrite_imports(code: &str) -> String {
    import_re()
        .replace_all(code, |c: &regex::Captures| {
            let spec = &c[3];
            let new = if is_bare(spec) {
                format!("/@modules/{spec}")
            } else {
                let ext = Path::new(spec.split('?').next().unwrap_or(spec))
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if (ext == "css" || ext == "json" || ASSET_EXT.contains(&ext.as_str())) && !spec.contains('?') {
                    format!("{spec}?import")
                } else {
                    spec.to_string()
                }
            };
            format!("{}{}{}{}", &c[1], &c[2], new, &c[4])
        })
        .into_owned()
}

pub fn scan_bare_imports(root: &Path) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for e in crate::walkdir::WalkDir::new(root)
        .max_depth(10)
        .into_iter()
        .filter_entry(|e| {
            !matches!(
                e.file_name().to_str(),
                Some("node_modules" | ".git" | "dist" | "build" | "target" | ".next" | "out")
            )
        })
        .flatten()
    {
        let ext = e.path().extension().and_then(|x| x.to_str()).unwrap_or("");
        if !e.file_type().is_file() || !(JS_EXT.contains(&ext) || ext == "html" || ext == "vue" || ext == "svelte") {
            continue;
        }
        let text = std::fs::read_to_string(e.path()).unwrap_or_default();
        for c in import_re().captures_iter(&text) {
            let spec = &c[3];
            if is_bare(spec) && valid_spec(spec) && !spec.starts_with("node:") {
                out.insert(spec.to_string());
            }
        }
        if out.len() > 300 {
            break;
        }
    }
    out
}

impl Shared {
    fn push(&self, msg: Value) {
        let (lock, cvar) = &self.events;
        let mut g = lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        g.0 += 1;
        let v = g.0;
        g.1.push((v, msg.to_string()));
        if g.1.len() > 64 {
            g.1.remove(0);
        }
        cvar.notify_all();
    }

    fn error(&self, msg: &str) {
        *self.failed.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = true;
        self.push(json!({ "type": "error", "message": msg }));
    }

    fn ok(&self) {
        let mut f = self.failed.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if *f {
            *f = false;
            drop(f);
            self.push(json!({ "type": "clear" }));
        }
    }

    fn deps_dir(&self) -> PathBuf {
        self.root.join("node_modules/.cascade-ide-deps")
    }

    fn transform(&self, path: &Path, code: &str) -> Result<String, String> {
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("js");
        let mut out = code.to_string();
        let needs = !matches!(ext, "js" | "mjs" | "cjs") || code.contains("import.meta.env");
        if needs {
            let esbuild = self.esbuild.as_ref().ok_or("TypeScript and JSX need esbuild: npm i -D esbuild")?;
            let loader = match ext {
                "ts" | "mts" | "cts" => "ts",
                "tsx" => "tsx",
                "jsx" => "jsx",
                _ => "js",
            };
            let mut cmd = Command::new(esbuild);
            cmd.arg(format!("--loader={loader}"))
                .arg("--format=esm")
                .arg("--sourcemap=inline")
                .arg("--target=es2020")
                .arg(format!("--sourcefile={}", path.display()))
                .arg(format!("--define:import.meta.env={}", self.env))
                .current_dir(&self.root)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            if matches!(loader, "jsx" | "tsx") {
                cmd.arg("--jsx=automatic");
                if let Some(src) = &self.jsx_source {
                    cmd.arg(format!("--jsx-import-source={src}"));
                }
            }
            let mut child = cmd.spawn().map_err(|e| format!("esbuild: {e}"))?;
            if let Some(mut w) = child.stdin.take() {
                w.write_all(code.as_bytes()).map_err(|e| e.to_string())?;
            }
            let o = child.wait_with_output().map_err(|e| e.to_string())?;
            if !o.status.success() {
                return Err(String::from_utf8_lossy(&o.stderr).into_owned());
            }
            out = String::from_utf8_lossy(&o.stdout).into_owned();
        }
        Ok(rewrite_imports(&out))
    }

    fn bundle_deps(&self, wanted: &str) -> Result<PathBuf, String> {
        let mut g = self.deps.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let out_dir = self.deps_dir().join("out");
        let file = out_dir.join(format!("{}.js", safe_name(wanted)));
        if g.1 && g.0.contains(wanted) && file.is_file() {
            return Ok(file);
        }
        g.0.insert(wanted.to_string());
        let esbuild = self.esbuild.as_ref().ok_or("bare imports need esbuild: npm i -D esbuild")?;
        let entries = self.deps_dir().join("entries");
        let _ = std::fs::remove_dir_all(&out_dir);
        std::fs::create_dir_all(&entries).map_err(|e| e.to_string())?;
        let mut args: Vec<String> = Vec::new();
        let mut ok_specs = Vec::new();
        for spec in g.0.iter() {
            let resolvable = self
                .root
                .join("node_modules")
                .join(spec.split('/').take(if spec.starts_with('@') { 2 } else { 1 }).collect::<Vec<_>>().join("/"))
                .exists();
            if !resolvable {
                continue;
            }
            let entry = entries.join(format!("{}.js", safe_name(spec)));
            std::fs::write(
                &entry,
                format!(
                    "export * from {0:?};\nimport * as __m from {0:?};\nexport default (__m.default ?? __m);\n",
                    spec
                ),
            )
            .map_err(|e| e.to_string())?;
            args.push(entry.to_string_lossy().into_owned());
            ok_specs.push(spec.clone());
        }
        if !ok_specs.iter().any(|s| s == wanted) {
            return Err(format!("cannot find package {wanted} in node_modules; run npm install"));
        }
        let o = Command::new(esbuild)
            .args(&args)
            .arg("--bundle")
            .arg("--splitting")
            .arg("--format=esm")
            .arg("--platform=browser")
            .arg("--target=es2020")
            .arg(format!("--outdir={}", out_dir.display()))
            .arg(format!(
                "--define:process.env.NODE_ENV={:?}",
                if self.mode == "production" { "production" } else { "development" }
            ))
            .arg("--log-level=error")
            .current_dir(&self.root)
            .output()
            .map_err(|e| format!("esbuild: {e}"))?;
        if !o.status.success() {
            g.0.remove(wanted);
            return Err(String::from_utf8_lossy(&o.stderr).into_owned());
        }
        g.1 = true;
        Ok(file)
    }
}

fn respond(stream: &mut TcpStream, status: &str, ctype: &str, body: &[u8], head_only: bool) {
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nCache-Control: no-cache\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    if !head_only {
        let _ = stream.write_all(body);
    }
}

fn decode(path: &str) -> String {
    let b = path.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Ok(x) = u8::from_str_radix(&path[i + 1..i + 3], 16)
        {
            out.push(x);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn resolve(root: &Path, rel: &str) -> Option<PathBuf> {
    if rel.split(['/', '\\']).any(|s| s == "..") {
        return None;
    }
    let rel = rel.trim_start_matches('/');
    for base in [root.join("public"), root.to_path_buf()] {
        let mut p = base.join(rel);
        if p.is_dir() {
            p = p.join("index.html");
        }
        if !p.is_file() && p.extension().is_none() {
            for ext in ["ts", "tsx", "js", "jsx", "mjs"] {
                let c = p.with_extension(ext);
                if c.is_file() {
                    p = c;
                    break;
                }
            }
        }
        if let Ok(c) = p.canonicalize()
            && c.starts_with(root)
            && c.is_file()
        {
            return Some(c);
        }
    }
    None
}

fn proxy(stream: &mut TcpStream, target: &str, method: &str, path: &str, headers: &[(String, String)], body: Vec<u8>) {
    let url = format!("{}{path}", target.trim_end_matches('/'));
    let agent: crate::net::Agent = crate::net::Agent::new(Duration::from_secs(60), 0, "Cascade IDE");
    let mut b = crate::net::http::Request::builder().method(method).uri(url.as_str());
    for (k, v) in headers {
        if !matches!(k.to_ascii_lowercase().as_str(), "host" | "connection" | "content-length" | "accept-encoding") {
            b = b.header(k.as_str(), v.as_str());
        }
    }
    let result = match b.body(body) {
        Ok(req) => agent.run(req),
        Err(e) => return respond(stream, "502 Bad Gateway", "text/plain", e.to_string().as_bytes(), false),
    };
    match result {
        Ok(mut r) => {
            let status = r.status();
            let ctype = r
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("application/octet-stream")
                .to_string();
            let bytes = r.body_mut().with_config().limit(50 * 1024 * 1024).read_to_vec().unwrap_or_default();
            respond(
                stream,
                &format!("{} {}", status.as_u16(), status.canonical_reason().unwrap_or("")),
                &ctype,
                &bytes,
                false,
            );
        }
        Err(e) => {
            respond(stream, "502 Bad Gateway", "text/plain", format!("proxy to {url} failed: {e}").as_bytes(), false)
        }
    }
}

fn handle(mut stream: TcpStream, sh: Arc<Shared>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(15)));
    let Ok(clone) = stream.try_clone() else { return };
    let mut reader = BufReader::new(clone);
    let mut line = String::new();
    if reader.read_line(&mut line).is_err() {
        return;
    }
    let mut headers = Vec::new();
    loop {
        let mut h = String::new();
        match reader.read_line(&mut h) {
            Ok(0) | Err(_) => break,
            Ok(_) if h.trim().is_empty() => break,
            _ => {
                if let Some((k, v)) = h.split_once(':') {
                    headers.push((k.trim().to_string(), v.trim().to_string()));
                }
            }
        }
    }
    let mut parts = line.split_whitespace();
    let (method, raw_path) = (parts.next().unwrap_or("").to_string(), parts.next().unwrap_or("/").to_string());
    if let Some((prefix, target)) = sh.proxy.iter().find(|(p, _)| raw_path.starts_with(p.as_str())) {
        let _ = prefix;
        let len = headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
            .and_then(|(_, v)| v.parse::<usize>().ok())
            .unwrap_or(0)
            .min(50 * 1024 * 1024);
        let mut body = vec![0; len];
        if len > 0 && reader.read_exact(&mut body).is_err() {
            return;
        }
        return proxy(&mut stream, target, &method, &raw_path, &headers, body);
    }
    if method != "GET" && method != "HEAD" {
        return respond(&mut stream, "405 Method Not Allowed", "text/plain", b"method not allowed", false);
    }
    let head = method == "HEAD";
    let (path_part, query) = raw_path.split_once('?').map_or((raw_path.as_str(), ""), |(a, b)| (a, b));
    let path = decode(path_part.split('#').next().unwrap_or("/"));
    if path.split(['/', '\\']).any(|seg| seg == "..") {
        return respond(&mut stream, "404 Not Found", "text/plain", b"not found", head);
    }
    if path == "/__cascadeIde/hmr" {
        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-store\r\nConnection: keep-alive\r\n\r\n: connected\n\n");
        let (lock, cvar) = &sh.events;
        let mut seen = lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner).0;
        loop {
            let g = lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let (g, t) = cvar
                .wait_timeout_while(g, Duration::from_secs(20), |v| v.0 == seen)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let msgs: Vec<String> =
                g.1.iter().filter(|(v, _)| *v > seen).map(|(_, m)| format!("data: {m}\n\n")).collect();
            seen = g.0;
            drop(g);
            let data = if t.timed_out() && msgs.is_empty() { ": ping\n\n".to_string() } else { msgs.concat() };
            if stream.write_all(data.as_bytes()).and_then(|_| stream.flush()).is_err() {
                return;
            }
        }
    }
    if path == "/@cascade-ide/client.js" {
        return respond(&mut stream, "200 OK", "text/javascript; charset=utf-8", CLIENT.as_bytes(), head);
    }
    if let Some(spec) = path.strip_prefix("/@modules/") {
        if let Some(chunk) = spec
            .strip_prefix("chunk-")
            .filter(|c| c.ends_with(".js") && c.chars().all(|ch| ch.is_ascii_alphanumeric() || "-_.".contains(ch)))
        {
            let f = sh.deps_dir().join("out").join(format!("chunk-{chunk}"));
            return match std::fs::read(&f) {
                Ok(b) => respond(&mut stream, "200 OK", "text/javascript; charset=utf-8", &b, head),
                Err(_) => respond(&mut stream, "404 Not Found", "text/plain", b"chunk not found", head),
            };
        }
        if !valid_spec(spec) {
            return respond(&mut stream, "400 Bad Request", "text/plain", b"invalid module", head);
        }
        return match sh.bundle_deps(spec).and_then(|f| std::fs::read(f).map_err(|e| e.to_string())) {
            Ok(b) => respond(&mut stream, "200 OK", "text/javascript; charset=utf-8", &b, head),
            Err(e) => {
                sh.error(&format!("dependency {spec}: {e}"));
                respond(
                    &mut stream,
                    "500 Internal Server Error",
                    "text/javascript",
                    format!("throw new Error({:?});", format!("[cascade-ide] {spec}: {e}")).as_bytes(),
                    head,
                )
            }
        };
    }
    let file = match resolve(&sh.root, &path) {
        Some(f) => f,
        None if Path::new(&path).extension().is_none() => match resolve(&sh.root, "index.html") {
            Some(f) => f,
            None => return respond(&mut stream, "404 Not Found", "text/plain", b"not found", head),
        },
        None => return respond(&mut stream, "404 Not Found", "text/plain", b"not found", head),
    };
    let ext = file.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    let flags: Vec<&str> = query.split('&').collect();
    let url_path =
        format!("/{}", file.strip_prefix(&sh.root).map(|p| p.to_string_lossy().replace('\\', "/")).unwrap_or_default());
    let url_path = url_path
        .strip_prefix("/public")
        .filter(|_| file.starts_with(sh.root.join("public")))
        .map(str::to_string)
        .unwrap_or(url_path);
    let Ok(bytes) = std::fs::read(&file) else {
        return respond(&mut stream, "500 Internal Server Error", "text/plain", b"read error", head);
    };
    if ext == "html" {
        let text = String::from_utf8_lossy(&bytes);
        let tag = "<script type=\"module\" src=\"/@cascade-ide/client.js\"></script>";
        let out = match text.find("<head>") {
            Some(i) => format!("{}{tag}{}", &text[..i + 6], &text[i + 6..]),
            None => format!("{tag}{text}"),
        };
        return respond(&mut stream, "200 OK", "text/html; charset=utf-8", out.as_bytes(), head);
    }
    if flags.contains(&"import") {
        let js = match ext.as_str() {
            "css" => format!(
                "const css = {};\nlet s = document.querySelector('style[data-cascade-ide-id=\"{url_path}\"]');\nif (!s) {{ s = document.createElement('style'); s.dataset.cascadeIdeId = {:?}; document.head.appendChild(s); }}\ns.textContent = css;\nexport default css;\n",
                serde_json::to_string(&String::from_utf8_lossy(&bytes)).unwrap_or_default(),
                url_path
            ),
            "json" => match serde_json::from_slice::<Value>(&bytes) {
                Ok(v) => format!("export default {v};\n"),
                Err(e) => {
                    sh.error(&format!("{url_path}: {e}"));
                    format!("throw new Error({:?});", e.to_string())
                }
            },
            _ => format!("export default {url_path:?};\n"),
        };
        return respond(&mut stream, "200 OK", "text/javascript; charset=utf-8", js.as_bytes(), head);
    }
    if JS_EXT.contains(&ext.as_str()) && !file.starts_with(sh.root.join("node_modules")) {
        let code = String::from_utf8_lossy(&bytes);
        return match sh.transform(&file, &code) {
            Ok(js) => {
                sh.ok();
                respond(&mut stream, "200 OK", "text/javascript; charset=utf-8", js.as_bytes(), head)
            }
            Err(e) => {
                sh.error(&e);
                respond(
                    &mut stream,
                    "200 OK",
                    "text/javascript; charset=utf-8",
                    format!("throw new Error({:?});", e).as_bytes(),
                    head,
                )
            }
        };
    }
    respond(&mut stream, "200 OK", content_type(&ext), &bytes, head);
}

impl DevServer {
    pub fn start(root: &Path, mode: &str) -> Result<DevServer, String> {
        let root = root.canonicalize().map_err(|e| e.to_string())?;
        let cfg: Value = std::fs::read_to_string(root.join(".cascade-ide/dev.json"))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or(Value::Null);
        let proxy = cfg["proxy"]
            .as_object()
            .map(|o| {
                o.iter()
                    .filter_map(|(k, v)| {
                        v.as_str()
                            .filter(|t| t.starts_with("http://") || t.starts_with("https://"))
                            .map(|t| (k.clone(), t.to_string()))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let port = cfg["port"].as_u64().and_then(|p| u16::try_from(p).ok()).unwrap_or(5173);
        let listener = TcpListener::bind(("127.0.0.1", port))
            .or_else(|_| TcpListener::bind(("127.0.0.1", 0)))
            .map_err(|e| e.to_string())?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let pkg: Value = std::fs::read_to_string(root.join("package.json"))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or(Value::Null);
        let has = |d: &str| ["dependencies", "devDependencies"].iter().any(|k| !pkg[k][d].is_null());
        let jsx_source = if has("react") {
            None
        } else if has("preact") {
            Some("preact".to_string())
        } else if has("solid-js") {
            Some("solid-js/h".to_string())
        } else {
            None
        };
        let mut deps = scan_bare_imports(&root);
        if has("react") {
            deps.insert("react/jsx-runtime".into());
            deps.insert("react/jsx-dev-runtime".into());
        }
        if jsx_source.as_deref() == Some("preact") {
            deps.insert("preact/jsx-runtime".into());
        }
        let shared = Arc::new(Shared {
            root: root.clone(),
            mode: mode.to_string(),
            env: load_env(&root, mode),
            proxy,
            esbuild: find_esbuild(&root),
            jsx_source,
            events: (Mutex::new((0, Vec::new())), Condvar::new()),
            deps: Mutex::new((deps, false)),
            failed: Mutex::new(false),
        });
        let sh = shared.clone();
        std::thread::spawn(move || {
            for s in listener.incoming().flatten() {
                let sh = sh.clone();
                std::thread::spawn(move || handle(s, sh));
            }
        });
        Ok(DevServer { root, port, mode: mode.to_string(), shared })
    }

    pub fn notify(&self, path: &Path) {
        let Ok(rel) = path.strip_prefix(&self.root) else { return };
        let rel = rel.to_string_lossy().replace('\\', "/");
        if rel == "package.json" || rel.starts_with("node_modules/") {
            self.shared.deps.lock().unwrap_or_else(std::sync::PoisonError::into_inner).1 = false;
            return self.shared.push(json!({ "type": "reload" }));
        }
        let url = format!("/{}", rel.strip_prefix("public/").unwrap_or(&rel));
        if rel.ends_with(".css") {
            self.shared.push(json!({ "type": "css", "path": url }));
        } else {
            self.shared.push(json!({ "type": "reload" }));
        }
    }
}

pub fn start(root: &Path, mode: &str) -> Result<(String, bool), String> {
    let mut g = current().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(s) = g.as_ref().filter(|s| s.root == root.canonicalize().unwrap_or_default() && s.mode == mode) {
        return Ok((format!("http://127.0.0.1:{}/", s.port), s.shared.esbuild.is_some()));
    }
    let s = DevServer::start(root, mode)?;
    let r = (format!("http://127.0.0.1:{}/", s.port), s.shared.esbuild.is_some());
    *g = Some(s);
    Ok(r)
}

pub fn stop() {
    *current().lock().unwrap_or_else(std::sync::PoisonError::into_inner) = None;
}

pub fn notify(path: &Path) {
    if let Some(s) = current().lock().unwrap_or_else(std::sync::PoisonError::into_inner).as_ref() {
        s.notify(path);
    }
}

pub fn status() -> Option<(String, String)> {
    current()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()
        .map(|s| (format!("http://127.0.0.1:{}/", s.port), s.mode.clone()))
}

#[derive(serde::Serialize)]
pub struct BundleFile {
    pub path: String,
    pub size: u64,
    pub gzip: u64,
}

pub fn bundle_report(dir: &Path) -> Vec<BundleFile> {
    use extras::flate::{Compression, write::GzEncoder};
    let mut out = Vec::new();
    for e in crate::walkdir::WalkDir::new(dir).max_depth(8).into_iter().flatten() {
        if !e.file_type().is_file() {
            continue;
        }
        let Ok(bytes) = std::fs::read(e.path()) else { continue };
        let mut gz = GzEncoder::new(Vec::new(), Compression::new(9));
        let _ = gz.write_all(&bytes);
        let gzip = gz.finish().map(|v| v.len() as u64).unwrap_or(0);
        out.push(BundleFile {
            path: e.path().strip_prefix(dir).unwrap_or(e.path()).to_string_lossy().replace('\\', "/"),
            size: bytes.len() as u64,
            gzip,
        });
    }
    out.sort_by_key(|a| std::cmp::Reverse(a.size));
    out
}

pub fn scaffold(dir: &Path, name: &str, template: &str) -> Result<Vec<String>, String> {
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c)) || name.starts_with('.')
    {
        return Err("use letters, digits, - _ . for the project name".into());
    }
    let root = dir.join(name);
    if root.exists() && std::fs::read_dir(&root).map(|mut d| d.next().is_some()).unwrap_or(false) {
        return Err(format!("{} is not empty", root.display()));
    }
    let ts = template.ends_with("-ts");
    let base = template.trim_end_matches("-ts");
    let ext = if ts { "ts" } else { "js" };
    let jsx = if ts { "tsx" } else { "jsx" };
    let (deps, dev, entry, files): (Value, Value, String, Vec<(String, String)>) = match base {
        "vanilla" => (json!({}), json!({}), format!("/src/main.{ext}"), vec![(format!("src/main.{ext}"), format!("import './style.css';\n\nconst app = document.querySelector{}('#app');\nlet count = 0;\napp{}.innerHTML = `<h1>{name}</h1><button id=\"counter\">count is 0</button>`;\nconst btn = document.querySelector{}('#counter');\nbtn{}.addEventListener('click', () => {{\n  count += 1;\n  btn{}.textContent = `count is ${{count}}`;\n}});\n", if ts { "<HTMLDivElement>" } else { "" }, if ts { "!" } else { "" }, if ts { "<HTMLButtonElement>" } else { "" }, if ts { "!" } else { "" }, if ts { "!" } else { "" }))]),
        "react" => (json!({ "react": "^19.0.0", "react-dom": "^19.0.0" }), if ts { json!({ "@types/react": "^19.0.0", "@types/react-dom": "^19.0.0", "@vitejs/plugin-react": "^5.0.0" }) } else { json!({ "@vitejs/plugin-react": "^5.0.0" }) }, format!("/src/main.{jsx}"), vec![
            (format!("src/main.{jsx}"), format!("import {{ StrictMode }} from 'react';\nimport {{ createRoot }} from 'react-dom/client';\nimport App from './App';\nimport './style.css';\n\ncreateRoot(document.getElementById('app'){}).render(\n  <StrictMode>\n    <App />\n  </StrictMode>,\n);\n", if ts { "!" } else { "" })),
            (format!("src/App.{jsx}"), format!("import {{ useState }} from 'react';\n\nexport default function App() {{\n  const [count, setCount] = useState(0);\n  return (\n    <main>\n      <h1>{name}</h1>\n      <button onClick={{() => setCount((c) => c + 1)}}>count is {{count}}</button>\n    </main>\n  );\n}}\n")),
        ]),
        "preact" => (json!({ "preact": "^10.24.0" }), json!({ "@preact/preset-vite": "^2.9.0" }), format!("/src/main.{jsx}"), vec![
            (format!("src/main.{jsx}"), format!("import {{ render }} from 'preact';\nimport {{ useState }} from 'preact/hooks';\nimport './style.css';\n\nfunction App() {{\n  const [count, setCount] = useState(0);\n  return (\n    <main>\n      <h1>{name}</h1>\n      <button onClick={{() => setCount(count + 1)}}>count is {{count}}</button>\n    </main>\n  );\n}}\n\nrender(<App />, document.getElementById('app'){});\n", if ts { "!" } else { "" })),
        ]),
        "lit" => (json!({ "lit": "^3.2.0" }), json!({}), format!("/src/main.{ext}"), vec![
            (format!("src/main.{ext}"), format!("import {{ LitElement, html, css }} from 'lit';\nimport './style.css';\n\nclass MyCounter extends LitElement {{\n  static properties = {{ count: {{ type: Number }} }};\n  static styles = css`button {{ font-size: 1rem; }}`;\n  constructor() {{\n    super();\n    this.count = 0;\n  }}\n  render() {{\n    return html`<h1>{name}</h1><button @click=${{() => this.count++}}>count is ${{this.count}}</button>`;\n  }}\n}}\ncustomElements.define('my-counter', MyCounter);\ndocument.getElementById('app'){}.innerHTML = '<my-counter></my-counter>';\n", if ts { "!" } else { "" })),
        ]),
        "vue" => (json!({ "vue": "^3.5.0" }), json!({ "@vitejs/plugin-vue": "^6.0.0" }), format!("/src/main.{ext}"), vec![
            (format!("src/main.{ext}"), format!("import {{ createApp, ref }} from 'vue';\nimport './style.css';\n\ncreateApp({{\n  setup() {{\n    const count = ref(0);\n    return {{ count }};\n  }},\n  template: `<h1>{name}</h1><button @click=\"count++\">count is {{{{ count }}}}</button>`,\n}}).mount('#app');\n")),
        ]),
        "svelte" => (json!({}), json!({ "svelte": "^5.0.0", "@sveltejs/vite-plugin-svelte": "^6.0.0" }), format!("/src/main.{ext}"), vec![
            (format!("src/main.{ext}"), "import { mount } from 'svelte';\nimport App from './App.svelte';\nimport './style.css';\n\nmount(App, { target: document.getElementById('app') });\n".to_string()),
            ("src/App.svelte".to_string(), format!("<script>\n  let count = $state(0);\n</script>\n\n<h1>{name}</h1>\n<button onclick={{() => count++}}>count is {{count}}</button>\n")),
        ]),
        _ => return Err(format!("unknown template {template}")),
    };
    let mut dev = dev;
    dev["vite"] = json!("^7.0.0");
    dev["esbuild"] = json!("^0.25.0");
    if ts {
        dev["typescript"] = json!("^5.6.0");
    }
    if base == "vue" {
        dev["vue"] = json!("^3.5.0");
    }
    let pkg = json!({ "name": name, "private": true, "version": "0.0.0", "type": "module", "scripts": { "dev": "vite", "build": if ts { "tsc --noEmit && vite build" } else { "vite build" }, "preview": "vite preview" }, "dependencies": deps, "devDependencies": dev });
    let plugin = match base {
        "react" => Some(("@vitejs/plugin-react", "react")),
        "vue" => Some(("@vitejs/plugin-vue", "vue")),
        "svelte" => Some(("@sveltejs/vite-plugin-svelte", "svelte")),
        "preact" => Some(("@preact/preset-vite", "preact")),
        _ => None,
    };
    let vite_config = match plugin {
        Some((pkg_name, f)) => format!(
            "import {{ defineConfig }} from 'vite';\nimport {f} from '{pkg_name}';\n\nexport default defineConfig({{\n  plugins: [{f}()],\n}});\n"
        ),
        None => "import { defineConfig } from 'vite';\n\nexport default defineConfig({});\n".to_string(),
    };
    let vite_config = if base == "vue" {
        vite_config.replace(
            "plugins: [vue()],",
            "plugins: [vue()],\n  resolve: { alias: { vue: 'vue/dist/vue.esm-bundler.js' } },",
        )
    } else {
        vite_config
    };
    let mut all: Vec<(String, String)> = vec![
        ("package.json".into(), serde_json::to_string_pretty(&pkg).unwrap_or_default() + "\n"),
        ("index.html".into(), format!("<!doctype html>\n<html lang=\"en\">\n  <head>\n    <meta charset=\"UTF-8\" />\n    <meta name=\"viewport\" content=\"width=device-width, initial-scale=1.0\" />\n    <title>{name}</title>\n  </head>\n  <body>\n    <div id=\"app\"></div>\n    <script type=\"module\" src=\"{entry}\"></script>\n  </body>\n</html>\n")),
        ("src/style.css".into(), ":root {\n  font-family: system-ui, sans-serif;\n  color-scheme: light dark;\n}\n\nbody {\n  margin: 0;\n  display: grid;\n  place-items: center;\n  min-height: 100vh;\n}\n\nbutton {\n  padding: 0.6em 1.2em;\n  border-radius: 8px;\n  cursor: pointer;\n}\n".into()),
        (format!("vite.config.{ext}"), vite_config),
        (".gitignore".into(), "node_modules\ndist\n*.local\n.env.local\n".into()),
        (".env".into(), format!("VITE_APP_TITLE={name}\n")),
        ("public/.gitkeep".into(), String::new()),
    ];
    if ts {
        all.push(("tsconfig.json".into(), serde_json::to_string_pretty(&json!({ "compilerOptions": { "target": "ES2022", "module": "ESNext", "moduleResolution": "bundler", "strict": true, "jsx": "react-jsx", "jsxImportSource": if base == "preact" { "preact" } else { "react" }, "skipLibCheck": true, "noEmit": true, "isolatedModules": true, "types": ["vite/client"] }, "include": ["src"] })).unwrap_or_default() + "\n"));
    }
    all.extend(files);
    let mut written = Vec::new();
    for (rel, content) in all {
        let p = root.join(&rel);
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::write(&p, content).map_err(|e| e.to_string())?;
        written.push(rel);
    }
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn get(port: u16, path: &str) -> String {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(s, "GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        out
    }

    #[test]
    fn rewrites_imports() {
        let src = "import React from 'react';\nimport { a } from \"./a.js\";\nimport './style.css';\nexport * from 'lodash-es/fp';\nconst m = import('./data.json');\nimport logo from './logo.svg';";
        let out = rewrite_imports(src);
        assert!(out.contains("from '/@modules/react'"));
        assert!(out.contains("from \"./a.js\""));
        assert!(out.contains("import './style.css?import'"));
        assert!(out.contains("from '/@modules/lodash-es/fp'"));
        assert!(out.contains("import('./data.json?import')"));
        assert!(out.contains("'./logo.svg?import'"));
    }

    #[test]
    fn serves_with_hmr_env_and_fallback() {
        let dir = std::env::temp_dir().join(format!("cascade-ide-dev-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::create_dir_all(dir.join("public")).unwrap();
        std::fs::write(dir.join("index.html"), "<html><head></head><body></body></html>").unwrap();
        std::fs::write(dir.join("src/main.js"), "import './a.css';\nimport x from './d.json';\n").unwrap();
        std::fs::write(dir.join("src/a.css"), "h1{color:red}").unwrap();
        std::fs::write(dir.join("src/d.json"), "{\"k\":1}").unwrap();
        std::fs::write(dir.join("public/robots.txt"), "ok").unwrap();
        std::fs::write(dir.join(".env"), "VITE_TITLE=\"Hi\"\nSECRET=x\n").unwrap();
        let env = load_env(&dir, "development");
        assert_eq!(env["VITE_TITLE"], "Hi");
        assert!(env["SECRET"].is_null());
        let s = DevServer::start(&dir, "development").unwrap();
        assert!(get(s.port, "/").contains("/@cascade-ide/client.js"));
        assert!(get(s.port, "/some/route").contains("/@cascade-ide/client.js"));
        assert!(get(s.port, "/src/main.js").contains("./a.css?import"));
        assert!(get(s.port, "/src/a.css?import").contains("data-cascade-ide-id"));
        assert!(get(s.port, "/src/d.json?import").contains("export default {\"k\":1}"));
        assert!(get(s.port, "/robots.txt").ends_with("ok"));
        assert!(get(s.port, "/../etc/passwd").contains("404"));
        assert!(get(s.port, "/@modules/..%2Fx").contains("404"));
        assert!(get(s.port, "/@modules/a;b").contains("400"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn scaffolds_templates() {
        let dir = std::env::temp_dir().join(format!("cascade-ide-scaffold-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let files = scaffold(&dir, "app", "react-ts").unwrap();
        assert!(files.contains(&"src/App.tsx".to_string()) && files.contains(&"tsconfig.json".to_string()));
        let pkg: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("app/package.json")).unwrap()).unwrap();
        assert_eq!(pkg["dependencies"]["react"], "^19.0.0");
        assert!(scaffold(&dir, "app", "vanilla").is_err());
        assert!(scaffold(&dir, "../x", "vanilla").is_err());
        let r = bundle_report(&dir.join("app"));
        assert!(r.iter().any(|f| f.path == "package.json" && f.gzip > 0));
        std::fs::remove_dir_all(&dir).ok();
    }
}
