//! Language servers: starting them per language, the Language Server Protocol messages and the features they add.

use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

pub struct Spec {
    pub name: &'static str,
    pub languages: &'static [&'static str],
    pub commands: &'static [&'static [&'static str]],
}

pub const SPECS: &[Spec] = &[
    Spec { name: "rust-analyzer", languages: &["rust"], commands: &[&["rust-analyzer"]] },
    Spec {
        name: "python",
        languages: &["python"],
        commands: &[
            &["basedpyright-langserver", "--stdio"],
            &["pyright-langserver", "--stdio"],
            &["pylsp"],
            &["jedi-language-server"],
        ],
    },
    Spec {
        name: "typescript",
        languages: &["typescript", "typescriptreact", "javascript", "javascriptreact"],
        commands: &[&["typescript-language-server", "--stdio"], &["vtsls", "--stdio"]],
    },
    Spec { name: "gopls", languages: &["go"], commands: &[&["gopls"]] },
    Spec {
        name: "clangd",
        languages: &["c", "cpp", "objective-c", "objective-cpp", "cuda"],
        commands: &[&["clangd", "--background-index", "--clang-tidy"]],
    },
    Spec { name: "csharp", languages: &["csharp"], commands: &[&["csharp-ls"], &["OmniSharp", "-lsp"]] },
    Spec { name: "jdtls", languages: &["java"], commands: &[&["jdtls"]] },
    Spec {
        name: "kotlin",
        languages: &["kotlin"],
        commands: &[&["kotlin-language-server"], &["kotlin-lsp", "--stdio"]],
    },
    Spec { name: "lua", languages: &["lua"], commands: &[&["lua-language-server"]] },
    Spec { name: "ruby", languages: &["ruby"], commands: &[&["ruby-lsp"], &["solargraph", "stdio"]] },
    Spec {
        name: "php",
        languages: &["php"],
        commands: &[&["intelephense", "--stdio"], &["phpactor", "language-server"]],
    },
    Spec { name: "zls", languages: &["zig"], commands: &[&["zls"]] },
    Spec { name: "dart", languages: &["dart"], commands: &[&["dart", "language-server", "--protocol=lsp"]] },
    Spec { name: "html", languages: &["html"], commands: &[&["vscode-html-language-server", "--stdio"]] },
    Spec { name: "css", languages: &["css", "scss", "less"], commands: &[&["vscode-css-language-server", "--stdio"]] },
    Spec { name: "json", languages: &["json", "jsonc"], commands: &[&["vscode-json-language-server", "--stdio"]] },
    Spec { name: "yaml", languages: &["yaml", "dockercompose"], commands: &[&["yaml-language-server", "--stdio"]] },
    Spec { name: "bash", languages: &["shellscript"], commands: &[&["bash-language-server", "start"]] },
    Spec { name: "docker", languages: &["dockerfile"], commands: &[&["docker-langserver", "--stdio"]] },
    Spec { name: "toml", languages: &["toml"], commands: &[&["taplo", "lsp", "stdio"]] },
    Spec { name: "haskell", languages: &["haskell"], commands: &[&["haskell-language-server-wrapper", "--lsp"]] },
    Spec { name: "elixir", languages: &["elixir"], commands: &[&["elixir-ls"], &["lexical"]] },
    Spec { name: "swift", languages: &["swift"], commands: &[&["sourcekit-lsp"]] },
    Spec { name: "scala", languages: &["scala"], commands: &[&["metals"]] },
    Spec { name: "ocaml", languages: &["ocaml"], commands: &[&["ocamllsp"]] },
    Spec { name: "terraform", languages: &["terraform"], commands: &[&["terraform-ls", "serve"]] },
    Spec { name: "vue", languages: &["vue"], commands: &[&["vue-language-server", "--stdio"]] },
    Spec { name: "svelte", languages: &["svelte"], commands: &[&["svelteserver", "--stdio"]] },
    Spec { name: "markdown", languages: &["markdown"], commands: &[&["marksman", "server"]] },
    Spec { name: "sql", languages: &["sql"], commands: &[&["sqls"]] },
    Spec { name: "nim", languages: &["nim"], commands: &[&["nimlangserver"]] },
    Spec {
        name: "julia",
        languages: &["julia"],
        commands: &[&["julia", "--startup-file=no", "--history-file=no", "-e", "using LanguageServer; runserver()"]],
    },
    Spec { name: "r", languages: &["r"], commands: &[&["R", "--slave", "-e", "languageserver::run()"]] },
    Spec { name: "erlang", languages: &["erlang"], commands: &[&["erlang_ls"]] },
    Spec { name: "fsharp", languages: &["fsharp"], commands: &[&["fsautocomplete"]] },
    Spec { name: "gleam", languages: &["gleam"], commands: &[&["gleam", "lsp"]] },
];

type Pending = Arc<Mutex<HashMap<i64, Sender<Value>>>>;

pub struct Server {
    pub name: String,
    pub root: PathBuf,
    writer: Mutex<Box<dyn Write + Send>>,
    seq: AtomicI64,
    pending: Pending,
    child: Mutex<Option<Child>>,
    pub caps: Mutex<Value>,
    docs: Mutex<HashMap<String, (i64, String)>>,
    capture: Mutex<Option<Vec<Value>>>,
}

fn write_msg(w: &mut dyn Write, v: &Value) -> std::io::Result<()> {
    let body = v.to_string();
    write!(w, "Content-Length: {}\r\n\r\n", body.len())?;
    w.write_all(body.as_bytes())?;
    w.flush()
}

fn read_msg(r: &mut dyn BufRead) -> Option<Value> {
    let mut len = 0usize;
    loop {
        let mut line = String::new();
        if r.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let t = line.trim();
        if t.is_empty() {
            break;
        }
        if let Some(v) = t.strip_prefix("Content-Length:") {
            len = v.trim().parse().ok()?;
        }
    }
    let mut buf = vec![0u8; len.min(256 * 1024 * 1024)];
    r.read_exact(&mut buf).ok()?;
    serde_json::from_slice(&buf).ok()
}

pub fn uri(p: &Path) -> String {
    let s = p.to_string_lossy().replace('\\', "/");
    let s = if s.starts_with('/') { s } else { format!("/{s}") };
    let enc: String = s
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-_.~/:".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect();
    format!("file://{enc}")
}

pub fn path_of(u: &str) -> Option<PathBuf> {
    let rest = u.strip_prefix("file://")?;
    let bytes = rest.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(b) = u8::from_str_radix(&rest[i + 1..i + 3], 16)
        {
            out.push(b);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    let s = String::from_utf8_lossy(&out).into_owned();
    let s = if cfg!(windows) && s.len() > 2 && s.as_bytes()[2] == b':' { s[1..].to_string() } else { s };
    Some(PathBuf::from(s))
}

pub fn position(text: &str, offset16: usize) -> Value {
    let mut line = 0;
    let mut col = 0;
    let mut n = 0;
    for ch in text.chars() {
        if n >= offset16 {
            break;
        }
        n += ch.len_utf16();
        if ch == '\n' {
            line += 1;
            col = 0;
        } else {
            col += ch.len_utf16();
        }
    }
    json!({ "line": line, "character": col })
}

pub fn offset(text: &str, pos: &Value) -> usize {
    let line = pos["line"].as_u64().unwrap_or(0) as usize;
    let ch = pos["character"].as_u64().unwrap_or(0) as usize;
    let mut n = 0;
    for (i, l) in text.split('\n').enumerate() {
        if i == line {
            let mut c = 0;
            for x in l.chars() {
                if c >= ch {
                    break;
                }
                c += x.len_utf16();
            }
            return n + c.min(ch);
        }
        n += l.encode_utf16().count() + 1;
    }
    text.encode_utf16().count()
}

struct Manager {
    app: Mutex<Option<lwlaf::App>>,
    servers: Mutex<HashMap<String, Arc<Server>>>,
    starting: Mutex<HashSet<String>>,
    failed: Mutex<HashSet<String>>,
    diags: Mutex<HashMap<PathBuf, Vec<Value>>>,
    status: Mutex<HashMap<String, String>>,
    project_local: Mutex<bool>,
    overrides: Mutex<HashMap<String, Vec<String>>>,
    disabled: Mutex<HashSet<String>>,
}

fn mgr() -> &'static Manager {
    static M: OnceLock<Manager> = OnceLock::new();
    M.get_or_init(|| Manager {
        app: Mutex::new(None),
        servers: Mutex::new(HashMap::new()),
        starting: Mutex::new(HashSet::new()),
        failed: Mutex::new(HashSet::new()),
        diags: Mutex::new(HashMap::new()),
        status: Mutex::new(HashMap::new()),
        project_local: Mutex::new(false),
        overrides: Mutex::new(HashMap::new()),
        disabled: Mutex::new(HashSet::new()),
    })
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn emit(event: &str, payload: Value) {
    if let Some(a) = lock(&mgr().app).as_ref() {
        a.emit(event, payload);
    }
}

pub fn init(app: lwlaf::App) {
    *lock(&mgr().app) = Some(app);
}

pub fn configure(project_local: bool, overrides: HashMap<String, Vec<String>>, disabled: Vec<String>) {
    *lock(&mgr().project_local) = project_local;
    *lock(&mgr().overrides) = overrides;
    *lock(&mgr().disabled) = disabled.into_iter().collect();
}

fn spec_for(lang: &str) -> Option<&'static Spec> {
    SPECS.iter().find(|s| s.languages.contains(&lang))
}

fn find_command(root: &Path, spec: &Spec) -> Option<Vec<String>> {
    if let Some(cmd) = lock(&mgr().overrides).get(spec.name).filter(|c| !c.is_empty()) {
        return Some(cmd.clone());
    }
    for cmd in spec.commands {
        if *lock(&mgr().project_local) {
            let local = root.join("node_modules/.bin").join(if cfg!(windows) {
                format!("{}.cmd", cmd[0])
            } else {
                cmd[0].to_string()
            });
            if local.is_file() {
                let mut v = vec![local.to_string_lossy().into_owned()];
                v.extend(cmd[1..].iter().map(|s| s.to_string()));
                return Some(v);
            }
        }
        if let Ok(p) = crate::which::which(cmd[0]) {
            let mut v = vec![p.to_string_lossy().into_owned()];
            v.extend(cmd[1..].iter().map(|s| s.to_string()));
            return Some(v);
        }
    }
    None
}

pub fn available() -> Vec<Value> {
    let root = PathBuf::from(".");
    let running: HashSet<String> = lock(&mgr().servers).values().map(|s| s.name.clone()).collect();
    let status = lock(&mgr().status).clone();
    SPECS.iter().map(|s| json!({ "name": s.name, "languages": s.languages, "command": find_command(&root, s).map(|c| c.join(" ")), "install": s.commands.iter().map(|c| c[0]).collect::<Vec<_>>(), "running": running.contains(s.name), "status": status.get(s.name), "disabled": lock(&mgr().disabled).contains(s.name) })).collect()
}

impl Server {
    fn start(name: &str, cmd: &[String], root: &Path) -> Result<Arc<Server>, String> {
        let mut c = Command::new(&cmd[0]);
        c.args(&cmd[1..]).current_dir(root).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        for (k, _) in std::env::vars() {
            if crate::process::is_secret(&k) {
                c.env_remove(k);
            }
        }
        let mut child = c.spawn().map_err(|e| format!("{}: {e}", cmd[0]))?;
        let out = child.stdout.take().ok_or("no stdout")?;
        let inp = child.stdin.take().ok_or("no stdin")?;
        if let Some(err) = child.stderr.take() {
            let n = name.to_string();
            std::thread::spawn(move || {
                for line in BufReader::new(err).lines().map_while(Result::ok).take(5000) {
                    if std::env::var("CASCADE_IDE_LSP_TRACE").is_ok() {
                        eprintln!("!! {line}");
                    }
                    crate::ipc::log_line(&format!("lsp {n}: {line}"));
                }
            });
        }
        let s = Arc::new(Server {
            name: name.into(),
            root: root.into(),
            writer: Mutex::new(Box::new(inp)),
            seq: AtomicI64::new(1),
            pending: Arc::new(Mutex::new(HashMap::new())),
            child: Mutex::new(Some(child)),
            caps: Mutex::new(Value::Null),
            docs: Mutex::new(HashMap::new()),
            capture: Mutex::new(None),
        });
        let s2 = s.clone();
        std::thread::spawn(move || {
            let mut r = BufReader::new(out);
            while let Some(msg) = read_msg(&mut r) {
                if std::env::var("CASCADE_IDE_LSP_TRACE").is_ok() {
                    eprintln!("<< {}", msg.to_string().chars().take(250).collect::<String>());
                }
                if msg.get("method").is_some() && msg.get("id").is_some() {
                    s2.on_request(&msg);
                } else if let Some(m) = msg["method"].as_str() {
                    s2.on_notification(m, &msg["params"]);
                } else if let Some(id) = msg["id"].as_i64()
                    && let Some(tx) = lock(&s2.pending).remove(&id)
                {
                    let _ = tx.send(msg);
                }
            }
            for (_, tx) in lock(&s2.pending).drain() {
                let _ = tx.send(json!({ "error": { "message": "the language server exited" } }));
            }
            let key = format!("{}|{}", s2.name, s2.root.display());
            lock(&mgr().servers).remove(&key);
            lock(&mgr().status).insert(s2.name.clone(), "stopped".into());
            emit("lsp-status", json!({ "server": s2.name, "status": "stopped" }));
        });
        let init = s.request("initialize", json!({
            "processId": std::process::id(),
            "clientInfo": { "name": "Cascade IDE" },
            "rootUri": uri(root),
            "rootPath": root,
            "workspaceFolders": [{ "uri": uri(root), "name": root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default() }],
            "capabilities": {
                "general": { "positionEncodings": ["utf-16"] },
                "window": { "workDoneProgress": true, "showMessage": {} },
                "workspace": { "applyEdit": true, "workspaceEdit": { "documentChanges": true }, "configuration": true, "symbol": {}, "didChangeConfiguration": {} },
                "textDocument": {
                    "synchronization": { "didSave": true, "willSave": false, "dynamicRegistration": false },
                    "completion": { "completionItem": { "snippetSupport": true, "documentationFormat": ["markdown", "plaintext"], "resolveSupport": { "properties": ["documentation", "detail", "additionalTextEdits"] }, "insertReplaceSupport": false, "labelDetailsSupport": true }, "contextSupport": true },
                    "hover": { "contentFormat": ["markdown", "plaintext"] },
                    "signatureHelp": { "signatureInformation": { "documentationFormat": ["markdown", "plaintext"], "parameterInformation": { "labelOffsetSupport": true } } },
                    "definition": { "linkSupport": true }, "typeDefinition": { "linkSupport": true }, "implementation": { "linkSupport": true }, "declaration": { "linkSupport": true },
                    "references": {}, "documentHighlight": {}, "documentSymbol": { "hierarchicalDocumentSymbolSupport": true },
                    "codeAction": { "codeActionLiteralSupport": { "codeActionKind": { "valueSet": ["", "quickfix", "refactor", "refactor.extract", "refactor.inline", "refactor.rewrite", "source", "source.organizeImports", "source.fixAll"] } }, "resolveSupport": { "properties": ["edit"] }, "dataSupport": true },
                    "formatting": {}, "rangeFormatting": {}, "rename": { "prepareSupport": true },
                    "publishDiagnostics": { "relatedInformation": true, "tagSupport": { "valueSet": [1, 2] } },
                    "inlayHint": {}, "callHierarchy": {}, "typeHierarchy": {}, "foldingRange": {}, "semanticTokens": { "requests": { "full": true }, "tokenTypes": [], "tokenModifiers": [], "formats": ["relative"] }
                }
            },
            "initializationOptions": init_options(name),
        }), Duration::from_secs(60))?;
        *lock(&s.caps) = init["capabilities"].clone();
        s.notify("initialized", json!({}));
        Ok(s)
    }

    fn send(&self, v: &Value) {
        let _ = write_msg(&mut **lock(&self.writer), v);
    }

    pub fn notify(&self, method: &str, params: Value) {
        self.send(&json!({ "jsonrpc": "2.0", "method": method, "params": params }));
    }

    pub fn request(&self, method: &str, params: Value, timeout: Duration) -> Result<Value, String> {
        let id = self.seq.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = channel();
        lock(&self.pending).insert(id, tx);
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        match rx.recv_timeout(timeout) {
            Ok(r) => {
                if let Some(e) = r.get("error").filter(|e| !e.is_null()) {
                    return Err(e["message"].as_str().unwrap_or("request failed").to_string());
                }
                Ok(r["result"].clone())
            }
            Err(_) => {
                lock(&self.pending).remove(&id);
                self.notify("$/cancelRequest", json!({ "id": id }));
                Err(format!("{} did not answer {method} in time", self.name))
            }
        }
    }

    pub fn execute(&self, command: &str, arguments: Value, timeout: Duration) -> Result<Value, String> {
        self.request("workspace/executeCommand", json!({ "command": command, "arguments": arguments }), timeout)
    }

    pub fn edits(&self, edit: &Value) -> Vec<Value> {
        let docs = lock(&self.docs).clone();
        workspace_edit(edit, &|p: &Path| {
            docs.get(&uri(p)).map(|(_, t)| t.clone()).or_else(|| std::fs::read_to_string(p).ok())
        })
    }

    pub fn execute_capturing(&self, command: &Value, arguments: &Value) -> Vec<Value> {
        *lock(&self.capture) = Some(Vec::new());
        let _ = self.request(
            "workspace/executeCommand",
            json!({ "command": command, "arguments": arguments }),
            Duration::from_secs(30),
        );
        lock(&self.capture).take().unwrap_or_default()
    }

    fn respond(&self, id: &Value, result: Value) {
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "result": result }));
    }

    fn on_request(&self, msg: &Value) {
        let id = &msg["id"];
        match msg["method"].as_str().unwrap_or("") {
            "workspace/configuration" => {
                let n = msg["params"]["items"].as_array().map_or(0, Vec::len);
                self.respond(id, json!(vec![Value::Null; n]));
            }
            "workspace/applyEdit" => {
                let edits = self.edits(&msg["params"]["edit"]);
                let mut cap = lock(&self.capture);
                match cap.as_mut() {
                    Some(list) => list.extend(edits),
                    None => emit("lsp-apply-edit", json!({ "label": msg["params"]["label"], "edits": edits })),
                }
                drop(cap);
                self.respond(id, json!({ "applied": true }));
            }
            "workspace/workspaceFolders" => self.respond(id, json!([{ "uri": uri(&self.root), "name": "root" }])),
            "window/showMessageRequest" => {
                emit("lsp-message", json!({ "server": self.name, "message": msg["params"]["message"] }));
                self.respond(id, Value::Null);
            }
            _ => self.respond(id, Value::Null),
        }
    }

    fn on_notification(&self, method: &str, p: &Value) {
        match method {
            "textDocument/publishDiagnostics" => {
                if let Some(path) = p["uri"].as_str().and_then(path_of) {
                    let list = p["diagnostics"].as_array().cloned().unwrap_or_default();
                    lock(&mgr().diags).insert(path.clone(), list);
                    emit("lsp-diagnostics", json!({ "path": path }));
                }
            }
            "$/progress" => {
                let v = &p["value"];
                let text = match v["kind"].as_str() {
                    Some("end") => "ready".to_string(),
                    _ => format!(
                        "{}{}{}",
                        v["title"].as_str().unwrap_or(""),
                        v["message"].as_str().map(|m| format!(" {m}")).unwrap_or_default(),
                        v["percentage"].as_u64().map(|x| format!(" {x}%")).unwrap_or_default()
                    ),
                };
                lock(&mgr().status).insert(self.name.clone(), text.clone());
                emit("lsp-status", json!({ "server": self.name, "status": text }));
            }
            "window/showMessage" => {
                emit("lsp-message", json!({ "server": self.name, "message": p["message"], "type": p["type"] }))
            }
            "window/logMessage" => {
                crate::ipc::log_line(&format!("lsp {}: {}", self.name, p["message"].as_str().unwrap_or("")))
            }
            _ => {}
        }
    }

    pub fn sync(&self, path: &Path, lang: &str, text: &str) {
        let u = uri(path);
        let mut docs = lock(&self.docs);
        match docs.get_mut(&u) {
            Some((v, old)) if old == text => {
                let _ = v;
            }
            Some((v, old)) => {
                *v += 1;
                *old = text.to_string();
                let version = *v;
                drop(docs);
                self.notify(
                    "textDocument/didChange",
                    json!({ "textDocument": { "uri": u, "version": version }, "contentChanges": [{ "text": text }] }),
                );
            }
            None => {
                docs.insert(u.clone(), (1, text.to_string()));
                drop(docs);
                self.notify(
                    "textDocument/didOpen",
                    json!({ "textDocument": { "uri": u, "languageId": lang, "version": 1, "text": text } }),
                );
            }
        }
    }

    pub fn has(&self, cap: &str) -> bool {
        let c = &lock(&self.caps)[cap];
        !c.is_null() && c != &json!(false)
    }

    fn shutdown(&self) {
        let _ = self.request("shutdown", Value::Null, Duration::from_secs(2));
        self.notify("exit", Value::Null);
        if let Some(mut c) = lock(&self.child).take() {
            std::thread::sleep(Duration::from_millis(200));
            let _ = c.kill();
        }
    }
}

fn init_options(name: &str) -> Value {
    match name {
        "jdtls" => {
            json!({ "bundles": java_debug_bundles(), "extendedClientCapabilities": { "classFileContentsSupport": true }, "settings": { "java": { "import": { "maven": { "enabled": true }, "gradle": { "enabled": true } } } } })
        }
        _ => Value::Null,
    }
}

pub fn java_debug_bundles() -> Vec<String> {
    if let Some(p) = std::env::var_os("JAVA_DEBUG_JAR").map(PathBuf::from).filter(|p| p.is_file()) {
        return vec![p.to_string_lossy().into_owned()];
    }
    let home =
        std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from).unwrap_or_default();
    let mut dirs_to_scan = vec![crate::settings::config_dir().join("java-debug")];
    for ext in [".vscode/extensions", ".vscode-server/extensions", ".vscode-oss/extensions"] {
        if let Ok(rd) = std::fs::read_dir(home.join(ext)) {
            dirs_to_scan.extend(
                rd.flatten()
                    .filter(|e| e.file_name().to_string_lossy().starts_with("vscjava.vscode-java-debug-"))
                    .map(|e| e.path().join("server")),
            );
        }
    }
    let mut out: Vec<String> = dirs_to_scan
        .iter()
        .filter_map(|d| std::fs::read_dir(d).ok())
        .flat_map(|rd| rd.flatten())
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("com.microsoft.java.debug.plugin") && n.ends_with(".jar"))
        })
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    out.sort();
    out.into_iter().last().into_iter().collect()
}

pub fn server_wait(root: &Path, lang: &str, timeout: Duration) -> Result<Arc<Server>, String> {
    let end = std::time::Instant::now() + timeout;
    loop {
        if let Some(s) = server(root, lang) {
            return Ok(s);
        }
        let key = spec_for(lang)
            .map(|s| format!("{}|{}", s.name, root.display()))
            .ok_or_else(|| format!("no language server is known for {lang}"))?;
        if lock(&mgr().failed).contains(&key) {
            return Err(format!("the {lang} language server is not installed or failed to start"));
        }
        if std::time::Instant::now() > end {
            return Err(format!("the {lang} language server did not start in time"));
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

type Extras = Mutex<HashMap<String, (String, Vec<String>)>>;

fn extras() -> &'static Extras {
    static X: OnceLock<Extras> = OnceLock::new();
    X.get_or_init(Default::default)
}

pub fn register(name: &str, languages: &[String], command: Vec<String>) {
    if command.is_empty() {
        return;
    }
    let mut x = lock(extras());
    for l in languages {
        x.insert(l.clone(), (name.to_string(), command.clone()));
    }
}

pub fn server(root: &Path, lang: &str) -> Option<Arc<Server>> {
    let extra = lock(extras()).get(lang).cloned();
    let (name, cmd): (String, Option<Vec<String>>) = match extra {
        Some((n, c)) => (n, Some(c)),
        None => {
            let spec = spec_for(lang)?;
            (spec.name.to_string(), None)
        }
    };
    if lock(&mgr().disabled).contains(&name) {
        return None;
    }
    let key = format!("{}|{}", name, root.display());
    if let Some(s) = lock(&mgr().servers).get(&key) {
        return Some(s.clone());
    }
    if lock(&mgr().failed).contains(&key) || !lock(&mgr().starting).insert(key.clone()) {
        return None;
    }
    let Some(cmd) = cmd.or_else(|| spec_for(lang).and_then(|spec| find_command(root, spec))) else {
        lock(&mgr().starting).remove(&key);
        lock(&mgr().failed).insert(key);
        return None;
    };
    let root = root.to_path_buf();
    std::thread::spawn(move || {
        lock(&mgr().status).insert(name.clone(), "starting".into());
        emit("lsp-status", json!({ "server": name, "status": "starting" }));
        match Server::start(&name, &cmd, &root) {
            Ok(s) => {
                lock(&mgr().servers).insert(key.clone(), s);
                lock(&mgr().status).insert(name.clone(), "ready".into());
                emit("lsp-status", json!({ "server": name, "status": "ready" }));
            }
            Err(e) => {
                crate::ipc::log_line(&format!("lsp {name}: {e}"));
                lock(&mgr().failed).insert(key.clone());
                lock(&mgr().status).insert(name.clone(), format!("failed: {e}"));
                emit("lsp-status", json!({ "server": name, "status": format!("failed: {e}") }));
            }
        }
        lock(&mgr().starting).remove(&key);
    });
    None
}

pub fn restart_all() {
    let all: Vec<Arc<Server>> = lock(&mgr().servers).drain().map(|(_, s)| s).collect();
    lock(&mgr().failed).clear();
    for s in all {
        std::thread::spawn(move || s.shutdown());
    }
}

pub fn diagnostics(path: &Path) -> Option<Vec<Value>> {
    let p = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let d = lock(&mgr().diags);
    d.get(&p).or_else(|| d.get(path)).cloned()
}

pub fn did_save(root: &Path, lang: &str, path: &Path) {
    if let Some(s) = lock(&mgr().servers).get(&format!("{}|{}", spec_for(lang).map_or("", |s| s.name), root.display()))
    {
        s.notify("textDocument/didSave", json!({ "textDocument": { "uri": uri(path) } }));
    }
}

pub fn edit_list(text_of: &dyn Fn(&Path) -> Option<String>, path: &Path, edits: &[Value]) -> Vec<Value> {
    let Some(text) = text_of(path) else { return Vec::new() };
    edits.iter().map(|e| {
        let s16 = offset(&text, &e["range"]["start"]);
        let e16 = offset(&text, &e["range"]["end"]);
        json!({ "path": path, "start16": s16, "end16": e16, "start": crate::ipc::utf16_to_byte(&text, s16), "end": crate::ipc::utf16_to_byte(&text, e16), "text": e["newText"].as_str().unwrap_or("") })
    }).collect()
}

pub fn workspace_edit(edit: &Value, read: &dyn Fn(&Path) -> Option<String>) -> Vec<Value> {
    let mut out = Vec::new();
    if let Some(changes) = edit["changes"].as_object() {
        for (u, list) in changes {
            if let Some(p) = path_of(u) {
                out.extend(edit_list(read, &p, list.as_array().map(Vec::as_slice).unwrap_or(&[])));
            }
        }
    }
    for dc in edit["documentChanges"].as_array().into_iter().flatten() {
        if let Some(p) = dc["textDocument"]["uri"].as_str().and_then(path_of) {
            out.extend(edit_list(read, &p, dc["edits"].as_array().map(Vec::as_slice).unwrap_or(&[])));
        }
    }
    out
}

pub fn locations(v: &Value) -> Vec<(PathBuf, Value)> {
    let list: Vec<Value> = match v {
        Value::Array(a) => a.clone(),
        Value::Null => Vec::new(),
        other => vec![other.clone()],
    };
    list.into_iter()
        .filter_map(|l| {
            let u = l["uri"].as_str().or(l["targetUri"].as_str())?;
            let range = if l["range"].is_object() { l["range"].clone() } else { l["targetSelectionRange"].clone() };
            Some((path_of(u)?, range))
        })
        .collect()
}

pub fn markdown_of(contents: &Value) -> String {
    match contents {
        Value::String(s) => s.clone(),
        Value::Array(a) => a.iter().map(markdown_of).collect::<Vec<_>>().join("\n\n"),
        Value::Object(o) => {
            let v = o.get("value").and_then(|v| v.as_str()).unwrap_or("");
            match o.get("language").and_then(|l| l.as_str()) {
                Some(l) => format!("```{l}\n{v}\n```"),
                None => v.to_string(),
            }
        }
        _ => String::new(),
    }
}

pub fn severity(n: u64) -> &'static str {
    match n {
        1 => "error",
        2 => "warning",
        3 => "info",
        _ => "hint",
    }
}

pub fn kind_name(k: u64) -> &'static str {
    match k {
        2 => "method",
        3 => "function",
        4 => "constructor",
        5 | 10 => "field",
        6 => "variable",
        7 => "class",
        8 => "interface",
        9 => "module",
        12 => "enum_member",
        13 => "enum",
        14 => "keyword",
        15 => "snippet",
        21 => "constant",
        22 => "struct",
        25 => "type",
        _ => "text",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_and_uris() {
        let t = "ab\nçd€x\n";
        assert_eq!(position(t, 5), json!({ "line": 1, "character": 2 }));
        assert_eq!(offset(t, &json!({ "line": 1, "character": 2 })), 5);
        assert_eq!(offset(t, &json!({ "line": 9, "character": 0 })), t.encode_utf16().count());
        let p = PathBuf::from("/tmp/a b/ç.rs");
        assert_eq!(path_of(&uri(&p)).unwrap(), p);
        assert_eq!(
            markdown_of(&json!([{ "language": "rust", "value": "fn x()" }, "doc"])),
            "```rust\nfn x()\n```\n\ndoc"
        );
        assert_eq!(
            locations(
                &json!({ "targetUri": "file:///a", "targetSelectionRange": { "start": { "line": 1, "character": 0 } } })
            )[0]
            .0,
            PathBuf::from("/a")
        );
    }

    #[test]
    fn talks_to_a_fake_server() {
        let script = r#"
import sys, json
def read():
    n = 0
    while True:
        l = sys.stdin.buffer.readline()
        if not l: sys.exit(0)
        l = l.strip()
        if not l: break
        if l.lower().startswith(b'content-length:'): n = int(l.split(b':')[1])
    return json.loads(sys.stdin.buffer.read(n))
def send(o):
    b = json.dumps(o).encode()
    sys.stdout.buffer.write(b'Content-Length: %d\r\n\r\n' % len(b) + b); sys.stdout.buffer.flush()
while True:
    m = read()
    if m.get('method') == 'initialize': send({'jsonrpc':'2.0','id':m['id'],'result':{'capabilities':{'hoverProvider':True}}})
    elif m.get('method') == 'textDocument/didOpen': send({'jsonrpc':'2.0','method':'textDocument/publishDiagnostics','params':{'uri':m['params']['textDocument']['uri'],'diagnostics':[{'message':'bad','severity':1,'range':{'start':{'line':0,'character':0},'end':{'line':0,'character':1}}}]}})
    elif m.get('method') == 'textDocument/hover': send({'jsonrpc':'2.0','id':m['id'],'result':{'contents':{'kind':'markdown','value':'**hi**'}}})
    elif 'id' in m: send({'jsonrpc':'2.0','id':m['id'],'result':None})
"#;
        // On Windows `python3` is usually the Store placeholder.
        let python = if cfg!(windows) { "python" } else { "python3" };
        if crate::which::which(python).is_err() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("cascade-ide-lsp-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("srv.py"), script).unwrap();
        let s =
            Server::start("fake", &[python.into(), dir.join("srv.py").to_string_lossy().into_owned()], &dir).unwrap();
        assert!(s.has("hoverProvider"));
        let file = dir.join("a.txt");
        s.sync(&file, "plaintext", "x");
        let h = s
            .request(
                "textDocument/hover",
                json!({ "textDocument": { "uri": uri(&file) }, "position": position("x", 0) }),
                Duration::from_secs(5),
            )
            .unwrap();
        assert_eq!(markdown_of(&h["contents"]), "**hi**");
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(diagnostics(&file).unwrap()[0]["message"], "bad");
        s.shutdown();
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    #[ignore]
    fn live_pyright() {
        let Ok(bin) = crate::which::which("pyright-langserver") else { return };
        let dir = std::env::temp_dir().join(format!("cascade-ide-pyright-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("m.py");
        let text = "def add(a: int, b: int) -> int:\n    return a + b\n\nx = add(1, 2)\nx.\nundefined_name\n";
        std::fs::write(&file, text).unwrap();
        let s = Server::start("pyright", &[bin.to_string_lossy().into_owned(), "--stdio".into()], &dir).unwrap();
        s.sync(&file, "python", text);
        let off = text.find("add(1").unwrap();
        let d = s
            .request(
                "textDocument/definition",
                json!({ "textDocument": { "uri": uri(&file) }, "position": position(text, off) }),
                Duration::from_secs(30),
            )
            .unwrap();
        assert_eq!(locations(&d)[0].1["start"]["line"], 0, "{d}");
        let h = s
            .request(
                "textDocument/hover",
                json!({ "textDocument": { "uri": uri(&file) }, "position": position(text, off) }),
                Duration::from_secs(30),
            )
            .unwrap();
        assert!(markdown_of(&h["contents"]).contains("int"), "{h}");
        let c = s.request("textDocument/completion", json!({ "textDocument": { "uri": uri(&file) }, "position": position(text, text.find("x.\n").unwrap() + 2), "context": { "triggerKind": 2, "triggerCharacter": "." } }), Duration::from_secs(30)).unwrap();
        let items = c.as_array().cloned().or_else(|| c["items"].as_array().cloned()).unwrap();
        assert!(items.iter().any(|i| i["label"] == "bit_length"), "{c}");
        for _ in 0..50 {
            if diagnostics(&file).is_some_and(|d| !d.is_empty()) {
                break;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        assert!(
            diagnostics(&file).unwrap().iter().any(|d| d["message"].as_str().unwrap_or("").contains("undefined_name"))
        );
        s.shutdown();
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    #[ignore]
    fn live_typescript_refactor() {
        let Ok(bin) = crate::which::which("typescript-language-server") else { return };
        let dir = std::env::temp_dir().join(format!("cascade-ide-tsls-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("m.ts");
        let text = "export function area(w: number, h: number) {\n  return w * h + 2 * (w + h);\n}\n";
        std::fs::write(&file, text).unwrap();
        let s = Server::start("typescript", &[bin.to_string_lossy().into_owned(), "--stdio".into()], &dir).unwrap();
        s.sync(&file, "typescript", text);
        let (a, b) = (text.find("2 * (w + h)").unwrap(), text.find(");").unwrap() + 1);
        let r = s.request("textDocument/codeAction", json!({ "textDocument": { "uri": uri(&file) }, "range": { "start": position(text, a), "end": position(text, b) }, "context": { "diagnostics": [], "triggerKind": 1, "only": ["refactor.extract"] } }), Duration::from_secs(60)).unwrap();
        let acts = r.as_array().cloned().unwrap_or_default();
        let act = acts
            .iter()
            .find(|x| x["title"].as_str().is_some_and(|t| t.contains("constant in enclosing")))
            .unwrap_or_else(|| panic!("{r}"));
        let mut edits = s.edits(&act["edit"]);
        if act["command"].is_object() {
            edits.extend(s.execute_capturing(&act["command"]["command"], &act["command"]["arguments"]));
        }
        assert!(edits.iter().any(|e| e["text"].as_str().is_some_and(|t| t.contains("const "))), "{edits:?}");
        let apply = |text: &str, edits: &[Value]| {
            let mut list = edits.to_vec();
            list.sort_by_key(|e| std::cmp::Reverse(e["start16"].as_u64()));
            let mut out = text.to_string();
            for e in list {
                out.replace_range(
                    e["start16"].as_u64().unwrap() as usize..e["end16"].as_u64().unwrap() as usize,
                    e["text"].as_str().unwrap(),
                );
            }
            out
        };
        let extracted = apply(text, &edits);
        s.sync(&file, "typescript", &extracted);
        let at = extracted.rfind("newLocal").unwrap();
        let r = s.request("textDocument/rename", json!({ "textDocument": { "uri": uri(&file) }, "position": position(&extracted, at), "newName": "bonus" }), Duration::from_secs(30)).unwrap();
        let renamed = apply(&extracted, &s.edits(&r));
        assert!(!renamed.contains("newLocal") && renamed.matches("bonus").count() == 2, "{renamed}");
        s.shutdown();
        std::fs::remove_dir_all(&dir).ok();
    }
}
