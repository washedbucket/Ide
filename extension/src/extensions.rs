//! Out-of-process extensions: manifests with commands, panels and language servers, discovered in the user's
//! folders, talked to over standard input and output, and scaffolded for new extensions.

use serde::Deserialize;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

use crate::diagnostics::{Diagnostic, Severity};
use crate::process::{self, Job, Output, Sandbox};

pub const API_VERSION: u32 = 2;

#[derive(Clone, Debug, Deserialize)]
pub struct CommandSpec {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub key: Option<String>,
}

#[derive(Clone, Debug, Deserialize, serde::Serialize)]
pub struct PanelSpec {
    pub id: String,
    pub title: String,
}

#[derive(Clone, Debug, Deserialize, serde::Serialize)]
pub struct ServerSpec {
    pub name: String,
    pub languages: Vec<String>,
    pub command: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Manifest {
    pub name: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub description: String,

    pub command: Vec<String>,
    #[serde(default)]
    pub permissions: Vec<String>,
    #[serde(default)]
    pub commands: Vec<CommandSpec>,

    #[serde(default)]
    pub events: Vec<String>,

    #[serde(default)]
    pub file_types: Vec<String>,

    #[serde(default)]
    pub activation: Vec<String>,
    #[serde(default)]
    pub completion: bool,
    #[serde(default)]
    pub hover: bool,
    #[serde(default)]
    pub panels: Vec<PanelSpec>,
    #[serde(default)]
    pub language_servers: Vec<ServerSpec>,
}

impl Manifest {
    pub fn allows(&self, perm: &str) -> bool {
        self.permissions.iter().any(|p| p == perm)
    }
}

type Pending = std::sync::Arc<std::sync::Mutex<std::collections::HashMap<u64, std::sync::mpsc::Sender<Value>>>>;

pub struct Extension {
    pub manifest: Manifest,
    pub dir: PathBuf,
    pub job: Option<Job>,
    pub error: Option<String>,
    pub user_level: bool,
    pending: Pending,
    seq: std::sync::atomic::AtomicU64,
}

#[derive(serde::Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Request {
    Log { extension: String, line: String },
    Message { text: String },
    Problems { extension: String, items: Vec<Diagnostic> },
    ReplaceText { path: PathBuf, text: String },
    OpenFile { path: PathBuf, line: usize },
    Status { extension: String, id: String, text: String, tooltip: String, command: String },
    Panel { extension: String, id: String, items: Value },
    Decorations { extension: String, path: PathBuf, items: Value },
    Execute { extension: String, command: String },
    Prompt { extension: String, request: u64, title: String, value: String, items: Value },
}

pub fn discover(root: &Path) -> Vec<Extension> {
    let user = crate::config_dir().join("extensions");
    let dirs = vec![root.join(".cascade-ide/extensions"), user.clone()];
    let mut out = Vec::new();
    for base in dirs {
        let user_level = base == user;
        let Ok(entries) = std::fs::read_dir(&base) else {
            continue;
        };
        for entry in entries.flatten() {
            let dir = entry.path();
            let manifest_path = dir.join("extension.json");
            let Ok(text) = std::fs::read_to_string(&manifest_path) else {
                continue;
            };
            let (manifest, error) = match serde_json::from_str::<Manifest>(&text) {
                Ok(m) if m.command.is_empty() => (placeholder(&dir), Some("manifest has an empty \"command\"".into())),
                Ok(m) => (m, None),
                Err(e) => (placeholder(&dir), Some(format!("invalid extension.json: {e}"))),
            };
            out.push(Extension::new(manifest, dir, error, user_level));
        }
    }
    out.sort_by(|a, b| a.manifest.name.cmp(&b.manifest.name));
    out
}

fn placeholder(dir: &Path) -> Manifest {
    Manifest {
        name: dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
        version: String::new(),
        description: String::new(),
        command: Vec::new(),
        permissions: Vec::new(),
        commands: Vec::new(),
        events: Vec::new(),
        file_types: Vec::new(),
        activation: Vec::new(),
        completion: false,
        hover: false,
        panels: Vec::new(),
        language_servers: Vec::new(),
    }
}

impl Extension {
    pub fn new(manifest: Manifest, dir: PathBuf, error: Option<String>, user_level: bool) -> Self {
        Extension { manifest, dir, job: None, error, user_level, pending: Default::default(), seq: Default::default() }
    }

    pub fn wants(&self, file: &Path) -> bool {
        let ext = file.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        self.manifest.file_types.is_empty() || self.manifest.file_types.iter().any(|t| t.eq_ignore_ascii_case(&ext))
    }

    pub fn query(
        &self,
        kind: &str,
        file: &Path,
        text: &str,
        offset: usize,
    ) -> Option<std::sync::mpsc::Receiver<Value>> {
        let enabled = match kind {
            "completion" => self.manifest.completion,
            "hover" => self.manifest.hover,
            _ => false,
        };
        if !enabled || !self.running() || !self.wants(file) {
            return None;
        }
        let id = self.seq.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
        let (tx, rx) = std::sync::mpsc::channel();
        self.pending.lock().unwrap_or_else(std::sync::PoisonError::into_inner).insert(id, tx);
        let (file, text) = self.file_payload(Some(file), Some(text));
        self.send(json!({"type": kind, "request": id, "file": file, "text": text, "offset": offset}));
        Some(rx)
    }

    pub fn reply(&self, request: u64, value: Value) {
        self.send(json!({"type": "prompt_result", "request": request, "value": value}));
    }

    pub fn running(&self) -> bool {
        self.job.is_some()
    }

    pub fn start(&mut self, root: &Path, settings: Value) {
        if self.error.is_some() || self.manifest.command.is_empty() {
            return;
        }
        let cmd = self
            .manifest
            .command
            .iter()
            .map(|arg| {
                let local = self.dir.join(arg);
                let arg = if !Path::new(arg).is_absolute() && local.exists() {
                    local.to_string_lossy().to_string()
                } else {
                    arg.clone()
                };
                crate::languages::shell_quote(&arg)
            })
            .collect::<Vec<_>>()
            .join(" ");
        let env = vec![
            ("CASCADE_IDE_API_VERSION".to_string(), API_VERSION.to_string()),
            ("CASCADE_IDE_EXTENSION_DIR".to_string(), self.dir.to_string_lossy().to_string()),
        ];
        let job = process::spawn_with_paths(
            &cmd,
            root,
            Sandbox::Strict,
            self.manifest.allows("network"),
            &env,
            true,
            std::slice::from_ref(&self.dir),
        );
        let init = json!({
            "type": "initialize",
            "api_version": API_VERSION,
            "cascade-ide_version": env!("CARGO_PKG_VERSION"),
            "root": root,
            "permissions": self.manifest.permissions,
            "settings": settings,
        });
        job.send_line(&init.to_string());
        self.job = Some(job);
    }

    pub fn stop(&mut self) {
        if let Some(job) = self.job.take() {
            job.send_line(&json!({"type": "shutdown"}).to_string());
            job.kill();
        }
    }

    fn send(&self, msg: Value) {
        if let Some(job) = &self.job {
            job.send_line(&msg.to_string());
        }
    }

    fn file_payload(&self, file: Option<&Path>, text: Option<&str>) -> (Value, Value) {
        let file_v = file.map(|f| json!(f)).unwrap_or(Value::Null);
        let text_v = if self.manifest.allows("read_files") {
            text.map(|t| json!(t)).unwrap_or(Value::Null)
        } else {
            Value::Null
        };
        (file_v, text_v)
    }

    pub fn run_command(&self, id: &str, file: Option<&Path>, text: Option<&str>, cursor_line: usize) {
        let (file, text) = self.file_payload(file, text);
        self.send(json!({"type": "command", "id": id, "file": file, "text": text, "cursor_line": cursor_line}));
    }

    pub fn notify(&self, event: &str, file: &Path, text: &str) {
        if !self.manifest.events.iter().any(|e| e == event) {
            return;
        }
        let ext = file.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        if !self.manifest.file_types.is_empty()
            && !self.manifest.file_types.iter().any(|t| t.eq_ignore_ascii_case(&ext))
        {
            return;
        }
        let (file, text) = self.file_payload(Some(file), Some(text));
        self.send(json!({"type": "event", "event": event, "file": file, "text": text}));
    }

    pub fn poll(&mut self, root: &Path) -> Vec<Request> {
        let name = self.manifest.name.clone();
        let mut out = Vec::new();
        let mut exited = None;
        if let Some(job) = &self.job {
            for msg in job.rx.try_iter() {
                match msg {
                    Output::Stdout(line) => {
                        if let Ok(v) = serde_json::from_str::<Value>(&line)
                            && v["type"] == "response"
                        {
                            let tx = v["request"].as_u64().and_then(|id| {
                                self.pending.lock().unwrap_or_else(std::sync::PoisonError::into_inner).remove(&id)
                            });
                            if let Some(tx) = tx {
                                let _ = tx.send(v["result"].clone());
                            }
                            continue;
                        }
                        out.extend(parse_message(&name, &line, &self.manifest, root))
                    }
                    Output::Stderr(line) => out.push(Request::Log { extension: name.clone(), line }),
                    Output::Exited(code) => exited = Some(code),
                }
            }
        }
        if let Some(code) = exited {
            self.job = None;
            if code != Some(0) {
                self.error = Some(format!("stopped (exit {})", code.map_or("killed".into(), |c| c.to_string())));
            }
        }
        out
    }
}

pub fn inside_root(root: &Path, file: &str) -> Option<PathBuf> {
    let p = Path::new(file);
    let p = if p.is_absolute() { p.to_path_buf() } else { root.join(p) };
    let canon = p.canonicalize().ok()?;
    let root = root.canonicalize().ok()?;
    canon.starts_with(&root).then_some(canon)
}

fn parse_message(name: &str, line: &str, manifest: &Manifest, root: &Path) -> Option<Request> {
    let Ok(v) = serde_json::from_str::<Value>(line) else {
        return Some(Request::Log { extension: name.to_string(), line: line.to_string() });
    };
    let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
    match v["type"].as_str()? {
        "log" => Some(Request::Log { extension: name.to_string(), line: s("message") }),
        "message" => Some(Request::Message { text: format!("[{name}] {}", s("message")) }),
        "problems" => {
            let file = v["file"].as_str().and_then(|f| inside_root(root, f));
            let items = v["items"].as_array()?;
            let diags = items
                .iter()
                .take(10_000)
                .map(|it| Diagnostic {
                    severity: match it["severity"].as_str() {
                        Some("warning") => Severity::Warning,
                        Some("info" | "note") => Severity::Note,
                        _ => Severity::Error,
                    },
                    file: it["file"].as_str().and_then(|f| inside_root(root, f)).or_else(|| file.clone()),
                    line: it["line"].as_u64().unwrap_or(1) as usize,
                    column: it["column"].as_u64().unwrap_or(0) as usize,
                    code: it["code"].as_str().map(|c| format!("{name}:{c}")).or_else(|| Some(name.to_string())),
                    message: it["message"].as_str().unwrap_or("").to_string(),
                })
                .collect();
            Some(Request::Problems { extension: name.to_string(), items: diags })
        }
        "replace_text" => {
            if !manifest.allows("edit_files") {
                return Some(Request::Log {
                    extension: name.to_string(),
                    line: "blocked replace_text: extension lacks \"edit_files\" permission".into(),
                });
            }
            match inside_root(root, &s("file")) {
                Some(p) => Some(Request::ReplaceText { path: p, text: s("text") }),
                None => Some(Request::Log {
                    extension: name.to_string(),
                    line: "blocked replace_text: file is outside the project".into(),
                }),
            }
        }
        "status" => Some(Request::Status {
            extension: name.to_string(),
            id: s("id"),
            text: s("text").chars().take(80).collect(),
            tooltip: s("tooltip"),
            command: s("command"),
        }),
        "panel" => {
            if !manifest.panels.iter().any(|p| p.id == s("id")) {
                return Some(Request::Log {
                    extension: name.to_string(),
                    line: format!("blocked panel: \"{}\" is not declared in extension.json", s("id")),
                });
            }
            Some(Request::Panel { extension: name.to_string(), id: s("id"), items: v["items"].clone() })
        }
        "decorations" => inside_root(root, &s("file")).map(|p| Request::Decorations {
            extension: name.to_string(),
            path: p,
            items: v["items"].clone(),
        }),
        "execute" => {
            if !manifest.allows("commands") {
                return Some(Request::Log {
                    extension: name.to_string(),
                    line: "blocked execute: extension lacks \"commands\" permission".into(),
                });
            }
            Some(Request::Execute { extension: name.to_string(), command: s("command") })
        }
        "prompt" | "pick" => Some(Request::Prompt {
            extension: name.to_string(),
            request: v["request"].as_u64().unwrap_or(0),
            title: s("title"),
            value: s("value"),
            items: v["items"].clone(),
        }),
        "open_file" => inside_root(root, &s("file"))
            .map(|p| Request::OpenFile { path: p, line: v["line"].as_u64().unwrap_or(1) as usize }),
        _ => Some(Request::Log { extension: name.to_string(), line: format!("unknown message type: {line}") }),
    }
}

pub const API_DOC: &str = include_str!("../../editor/docs/EXTENSIONS.md");

pub fn scaffold(root: &Path, name: &str) -> Result<PathBuf, String> {
    if name.is_empty()
        || name.len() > 64
        || !name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    {
        return Err("use lowercase letters, digits and dashes".into());
    }
    let dir = root.join(".cascade-ide/extensions").join(name);
    if dir.exists() {
        return Err(format!("{} already exists", dir.display()));
    }
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let manifest = json!({ "name": name, "version": "0.1.0", "description": "", "command": ["python3", "main.py"], "permissions": ["read_files"], "commands": [{ "id": "hello", "title": "Say hello" }], "events": ["save"] });
    std::fs::write(dir.join("extension.json"), serde_json::to_string_pretty(&manifest).unwrap_or_default())
        .map_err(|e| e.to_string())?;
    std::fs::write(dir.join("main.py"), SKELETON).map_err(|e| e.to_string())?;
    Ok(dir.join("extension.json"))
}

const SKELETON: &str = r#"import json
import sys

def send(msg):
    print(json.dumps(msg), flush=True)

for raw in sys.stdin:
    msg = json.loads(raw)
    kind = msg.get("type")
    if kind == "command" and msg["id"] == "hello":
        send({"type": "message", "message": "Hello from your extension"})
    elif kind == "event" and msg["event"] == "save":
        send({"type": "status", "id": "saved", "text": "saved " + str(msg["file"]).rsplit("/", 1)[-1]})
    elif kind == "shutdown":
        break
"#;

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(perms: &[&str]) -> Manifest {
        Manifest {
            name: "t".into(),
            version: String::new(),
            description: String::new(),
            command: vec!["x".into()],
            permissions: perms.iter().map(|s| s.to_string()).collect(),
            commands: vec![],
            events: vec![],
            file_types: vec![],
            activation: vec![],
            completion: false,
            hover: false,
            panels: vec![],
            language_servers: vec![],
        }
    }

    #[test]
    fn edit_requires_permission_and_project_path() {
        let root = std::env::temp_dir().join(format!("cascade-ide-ext-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("a.txt"), "x").unwrap();
        let msg = r#"{"type":"replace_text","file":"a.txt","text":"y"}"#;
        assert!(matches!(parse_message("t", msg, &manifest(&[]), &root), Some(Request::Log { .. })));
        assert!(matches!(
            parse_message("t", msg, &manifest(&["edit_files"]), &root),
            Some(Request::ReplaceText { .. })
        ));
        let escape = r#"{"type":"replace_text","file":"/etc/passwd","text":"y"}"#;
        assert!(matches!(parse_message("t", escape, &manifest(&["edit_files"]), &root), Some(Request::Log { .. })));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn v2_messages_are_checked() {
        let root = std::env::temp_dir().join(format!("cascade-ide-ext2-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let mut m = manifest(&[]);
        m.panels = vec![PanelSpec { id: "p".into(), title: "P".into() }];
        assert!(matches!(
            parse_message("t", r#"{"type":"panel","id":"p","items":[]}"#, &m, &root),
            Some(Request::Panel { .. })
        ));
        assert!(matches!(
            parse_message("t", r#"{"type":"panel","id":"other","items":[]}"#, &m, &root),
            Some(Request::Log { .. })
        ));
        assert!(matches!(
            parse_message("t", r#"{"type":"execute","command":"editor.format"}"#, &m, &root),
            Some(Request::Log { .. })
        ));
        assert!(matches!(
            parse_message("t", r#"{"type":"execute","command":"editor.format"}"#, &manifest(&["commands"]), &root),
            Some(Request::Execute { .. })
        ));
        assert!(parse_message("t", r#"{"type":"decorations","file":"/etc/passwd","items":[]}"#, &m, &root).is_none());
        assert!(scaffold(&root, "Bad Name").is_err());
        assert!(scaffold(&root, "good-one").unwrap().is_file());
        assert!(scaffold(&root, "good-one").is_err());
        std::fs::remove_dir_all(&root).ok();
    }

    #[cfg(unix)]
    #[test]
    fn word_stats_answers_queries() {
        if std::process::Command::new("python3").arg("--version").output().is_err() {
            return;
        }
        let root = std::env::temp_dir().join(format!("cascade-ide-ext-ws-{}", std::process::id()));
        let ext_dir = root.join(".cascade-ide/extensions/word-stats");
        std::fs::create_dir_all(&ext_dir).unwrap();
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/extensions/word-stats");
        for f in ["extension.json", "main.py"] {
            std::fs::copy(src.join(f), ext_dir.join(f)).unwrap();
        }
        let file = root.join("a.md");
        let text = "banana bandana banana\nban";
        std::fs::write(&file, text).unwrap();
        let mut exts = discover(&root);
        let ext = exts.iter_mut().find(|e| e.manifest.name == "word-stats").expect("found");
        ext.start(&root, Value::Null);
        assert!(ext.query("completion", &root.join("a.rs"), text, 0).is_none());
        let shared = std::sync::Arc::new(std::sync::Mutex::new(std::mem::take(&mut exts)));
        let (s2, r2) = (shared.clone(), root.clone());
        let poller = std::thread::spawn(move || {
            for _ in 0..100 {
                std::thread::sleep(std::time::Duration::from_millis(40));
                for e in s2.lock().unwrap().iter_mut() {
                    e.poll(&r2);
                }
            }
        });
        std::thread::sleep(std::time::Duration::from_millis(500));
        let rx = shared.lock().unwrap().iter().find_map(|e| e.query("completion", &file, text, text.len())).unwrap();
        let got = rx.recv_timeout(std::time::Duration::from_millis(600));
        assert!(got.is_ok(), "threaded query timed out");
        poller.join().unwrap();
        let mut exts = std::mem::take(&mut *shared.lock().unwrap());
        let ext = exts.iter_mut().find(|e| e.manifest.name == "word-stats").expect("found");
        let rx = ext.query("completion", &file, text, text.len()).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let mut result = None;
        while std::time::Instant::now() < deadline && result.is_none() {
            ext.poll(&root);
            result = rx.try_recv().ok();
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        ext.stop();
        let items = result.expect("completion response");
        let labels: Vec<&str> = items["items"].as_array().unwrap().iter().filter_map(|i| i["label"].as_str()).collect();
        assert_eq!(labels, ["banana", "bandana"]);
        std::fs::remove_dir_all(&root).ok();
    }

    #[cfg(unix)]
    #[test]
    fn example_extension_round_trip() {
        if std::process::Command::new("python3").arg("--version").output().is_err() {
            return;
        }
        let root = std::env::temp_dir().join(format!("cascade-ide-ext-rt-{}", std::process::id()));
        let ext_dir = root.join(".cascade-ide/extensions/todo");
        std::fs::create_dir_all(&ext_dir).unwrap();
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/extensions/todo-finder");
        for f in ["extension.json", "main.py"] {
            std::fs::copy(src.join(f), ext_dir.join(f)).unwrap();
        }
        std::fs::write(root.join("a.py"), "x = 1  # TODO fix\n").unwrap();
        let mut exts = discover(&root);
        let ext = exts.iter_mut().find(|e| e.manifest.name == "todo-finder").expect("found");
        ext.start(&root, Value::Null);
        ext.run_command("todo.find", Some(&root.join("a.py")), Some("x = 1  # TODO fix\n"), 1);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let mut found = None;
        while std::time::Instant::now() < deadline && found.is_none() {
            for r in ext.poll(&root) {
                if let Request::Problems { items: d, .. } = r {
                    found = Some(d);
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        ext.stop();
        let d = found.expect("extension replied with problems");
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].line, 1);
        std::fs::remove_dir_all(&root).ok();
    }
}
