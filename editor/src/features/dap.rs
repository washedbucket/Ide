//! The Debug Adapter Protocol: launching or connecting to a debug adapter, breakpoints, stepping and the messages in
//! between.

use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

type Pending = Arc<Mutex<HashMap<i64, Sender<Value>>>>;

pub struct Session {
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    seq: AtomicI64,
    pending: Pending,
    child: Mutex<Option<Child>>,
    pub capabilities: Mutex<Value>,
}

fn write_msg(w: &mut dyn Write, v: &Value) -> std::io::Result<()> {
    let body = serde_json::to_vec(v).unwrap_or_default();
    write!(w, "Content-Length: {}\r\n\r\n", body.len())?;
    w.write_all(&body)?;
    w.flush()
}

fn read_msg(r: &mut dyn BufRead) -> Option<Value> {
    let mut len = None;
    loop {
        let mut line = String::new();
        if r.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let t = line.trim();
        if t.is_empty() {
            if len.is_some() {
                break;
            }
            continue;
        }
        if let Some(v) = t.strip_prefix("Content-Length:") {
            len = v.trim().parse::<usize>().ok();
        }
    }
    let mut buf = vec![0u8; len?];
    r.read_exact(&mut buf).ok()?;
    serde_json::from_slice(&buf).ok()
}

impl Session {
    pub fn request(&self, command: &str, arguments: Value, timeout: Duration) -> Result<Value, String> {
        let seq = self.seq.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = channel();
        self.pending.lock().unwrap_or_else(std::sync::PoisonError::into_inner).insert(seq, tx);
        let msg = json!({ "seq": seq, "type": "request", "command": command, "arguments": arguments });
        write_msg(&mut **self.writer.lock().unwrap_or_else(std::sync::PoisonError::into_inner), &msg)
            .map_err(|e| format!("debug adapter: {e}"))?;
        let resp = rx.recv_timeout(timeout).map_err(|_| format!("the debug adapter did not answer `{command}`"))?;
        if resp["success"].as_bool() == Some(false) {
            let detail = resp["body"]["error"]["format"]
                .as_str()
                .or_else(|| resp["message"].as_str())
                .unwrap_or("request failed");
            return Err(format!("{command}: {detail}"));
        }
        Ok(resp["body"].clone())
    }

    fn respond(&self, request: &Value, body: Value) {
        let seq = self.seq.fetch_add(1, Ordering::SeqCst);
        let msg = json!({ "seq": seq, "type": "response", "request_seq": request["seq"], "success": true, "command": request["command"], "body": body });
        let _ = write_msg(&mut **self.writer.lock().unwrap_or_else(std::sync::PoisonError::into_inner), &msg);
    }

    pub fn kill(&self) {
        if let Some(mut c) = self.child.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct LaunchConfig {
    pub adapter: String,
    pub request: String,
    pub program: String,
    pub args: Vec<String>,
    pub cwd: String,
    pub env: HashMap<String, String>,
    pub stop_on_entry: bool,
    pub pid: Option<u32>,
    pub module: String,
    pub adapter_command: Vec<String>,
    pub extra: Value,
}

pub struct Adapter {
    pub program: String,
    pub args: Vec<String>,
    pub tcp: bool,
    pub kind: &'static str,
}

fn which(bins: &[&str]) -> Option<String> {
    bins.iter().find_map(|b| crate::which::which(b).ok().map(|p| p.to_string_lossy().into_owned()))
}

pub fn adapter_for(name: &str) -> Result<Adapter, String> {
    Ok(match name {
        "lldb" | "rust" | "c" | "cpp" | "swift" => {
            if let Some(p) = which(&["lldb-dap", "lldb-vscode", "lldb-dap-18", "lldb-dap-19", "lldb-dap-20"]) {
                Adapter { program: p, args: Vec::new(), tcp: false, kind: "lldb" }
            } else if let Some(p) = which(&["gdb"]).filter(|g| gdb_supports_dap(g)) {
                Adapter { program: p, args: vec!["-i".into(), "dap".into()], tcp: false, kind: "gdb" }
            } else {
                return Err("install lldb-dap (LLVM 18+) or GDB 14+ for native debugging".into());
            }
        }
        "gdb" => Adapter { program: which(&["gdb"]).ok_or("gdb is not installed")?, args: vec!["-i".into(), "dap".into()], tcp: false, kind: "gdb" },
        "python" | "debugpy" => {
            let py = super::testrun::venv_python(Path::new("\0")).or_else(|| which(&["python3", "python"])).ok_or("Python is not installed")?;
            let ok = Command::new(&py).args(["-c", "import debugpy"]).output().map(|o| o.status.success()).unwrap_or(false);
            if !ok {
                return Err("debugpy is not installed: pip install debugpy".into());
            }
            Adapter { program: py, args: vec!["-m".into(), "debugpy.adapter".into()], tcp: false, kind: "debugpy" }
        }
        "go" | "delve" => Adapter { program: which(&["dlv"]).ok_or("Delve is not installed: go install github.com/go-delve/delve/cmd/dlv@latest")?, args: vec!["dap".into()], tcp: true, kind: "delve" },
        "csharp" | "dotnet" | "netcoredbg" => Adapter { program: which(&["netcoredbg"]).ok_or("netcoredbg is not installed")?, args: vec!["--interpreter=vscode".into()], tcp: false, kind: "netcoredbg" },
        "node" | "js" | "javascript" | "typescript" | "js-debug" => {
            if let Some(p) = which(&["js-debug-adapter"]) {
                Adapter { program: p, args: Vec::new(), tcp: true, kind: "js-debug" }
            } else if let Some(server) = std::env::var_os("JS_DEBUG_PATH").map(PathBuf::from).filter(|p| p.is_file()) {
                Adapter { program: which(&["node"]).ok_or("Node.js is not installed")?, args: vec![server.to_string_lossy().into_owned()], tcp: true, kind: "js-debug" }
            } else {
                return Err("install js-debug (the js-debug-adapter command, or set JS_DEBUG_PATH to js-debug/src/dapDebugServer.js)".into());
            }
        }
        "kotlin" => Adapter { program: which(&["kotlin-debug-adapter"]).ok_or("kotlin-debug-adapter is not installed (github.com/fwcd/kotlin-debug-adapter); build the project with Gradle or Maven first")?, args: Vec::new(), tcp: false, kind: "kotlin" },
        "php" | "xdebug" => return Err("PHP debugging needs a PHP debug adapter command in adapter_command".into()),
        other => return Err(format!("no debug adapter known for `{other}`; set adapter_command")),
    })
}

fn gdb_supports_dap(gdb: &str) -> bool {
    Command::new(gdb)
        .args(["--version"])
        .output()
        .ok()
        .and_then(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .next()
                .and_then(|l| l.split_whitespace().find_map(|w| w.split('.').next()?.parse::<u32>().ok()))
        })
        .is_some_and(|v| v >= 14)
}

pub fn spawn(
    adapter: Adapter,
    cwd: &Path,
    on_event: Arc<dyn Fn(Value) + Send + Sync>,
    on_exit: impl FnOnce() + Send + 'static,
) -> Result<Arc<Session>, String> {
    let mut cmd = Command::new(&adapter.program);
    cmd.args(&adapter.args).current_dir(cwd).stderr(Stdio::piped());
    for (k, _) in std::env::vars() {
        if crate::process::is_secret(&k) {
            cmd.env_remove(&k);
        }
    }
    let mut tcp_port = None;
    let (reader, writer, child): (Box<dyn Read + Send>, Box<dyn Write + Send>, Child) = if adapter.tcp {
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .map_err(|e| e.to_string())?
            .local_addr()
            .map_err(|e| e.to_string())?
            .port();
        tcp_port = Some(port);
        if adapter.kind == "js-debug" {
            cmd.arg(port.to_string()).arg("127.0.0.1");
        } else {
            cmd.arg(format!("--listen=127.0.0.1:{port}"));
        }
        cmd.stdout(Stdio::null()).stdin(Stdio::null());
        let child = cmd.spawn().map_err(|e| format!("{}: {e}", adapter.program))?;
        let mut stream = None;
        for _ in 0..100 {
            if let Ok(s) = std::net::TcpStream::connect(("127.0.0.1", port)) {
                stream = Some(s);
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let s = stream.ok_or("could not connect to the debug adapter")?;
        (Box::new(s.try_clone().map_err(|e| e.to_string())?), Box::new(s), child)
    } else {
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped());
        let mut child = cmd.spawn().map_err(|e| format!("{}: {e}", adapter.program))?;
        let out = child.stdout.take().ok_or("no stdout")?;
        let inp = child.stdin.take().ok_or("no stdin")?;
        (Box::new(out), Box::new(inp), child)
    };
    let mut child = child;
    if let Some(err) = child.stderr.take() {
        let sink = on_event.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(err).lines().map_while(Result::ok) {
                sink(
                    json!({ "type": "event", "event": "output", "body": { "category": "stderr", "output": format!("{line}\n") } }),
                );
            }
        });
    }
    Ok(start_session(reader, writer, Some(child), tcp_port, on_event, on_exit))
}

pub fn connect(
    port: u16,
    on_event: Arc<dyn Fn(Value) + Send + Sync>,
    on_exit: impl FnOnce() + Send + 'static,
) -> Result<Arc<Session>, String> {
    let s = std::net::TcpStream::connect(("127.0.0.1", port))
        .map_err(|e| format!("could not connect to the debug adapter: {e}"))?;
    Ok(start_session(
        Box::new(s.try_clone().map_err(|e| e.to_string())?),
        Box::new(s),
        None,
        Some(port),
        on_event,
        on_exit,
    ))
}

fn start_session(
    reader: Box<dyn Read + Send>,
    writer: Box<dyn Write + Send>,
    child: Option<Child>,
    port: Option<u16>,
    on_event: Arc<dyn Fn(Value) + Send + Sync>,
    on_exit: impl FnOnce() + Send + 'static,
) -> Arc<Session> {
    let session = Arc::new(Session {
        writer: Arc::new(Mutex::new(writer)),
        seq: AtomicI64::new(1),
        pending: Arc::new(Mutex::new(HashMap::new())),
        child: Mutex::new(child),
        capabilities: Mutex::new(Value::Null),
    });
    let s2 = session.clone();
    std::thread::spawn(move || {
        let mut r = BufReader::new(reader);
        while let Some(msg) = read_msg(&mut r) {
            match msg["type"].as_str() {
                Some("response") => {
                    if let Some(tx) = msg["request_seq"]
                        .as_i64()
                        .and_then(|q| s2.pending.lock().unwrap_or_else(std::sync::PoisonError::into_inner).remove(&q))
                    {
                        let _ = tx.send(msg);
                    }
                }
                Some("request") => {
                    if msg["command"] == "runInTerminal" {
                        let args = &msg["arguments"];
                        let argv: Vec<String> = args["args"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|v| v.as_str().map(String::from))
                            .collect();
                        let mut pid = Value::Null;
                        if let Some((prog, rest)) = argv.split_first() {
                            let mut c = Command::new(prog);
                            c.args(rest);
                            if let Some(cwd) = args["cwd"].as_str() {
                                c.current_dir(cwd);
                            }
                            if let Some(env) = args["env"].as_object() {
                                for (k, v) in env {
                                    if let Some(v) = v.as_str() {
                                        c.env(k, v);
                                    }
                                }
                            }
                            if let Ok(ch) = c.spawn() {
                                pid = json!(ch.id());
                            }
                        }
                        s2.respond(&msg, json!({ "processId": pid }));
                    } else if msg["command"] == "startDebugging" {
                        s2.respond(&msg, json!({}));
                        on_event(
                            json!({ "type": "event", "event": "startDebugging", "body": { "port": port, "request": msg["arguments"]["request"], "configuration": msg["arguments"]["configuration"] } }),
                        );
                    } else {
                        s2.respond(&msg, json!({}));
                    }
                }
                Some("event") => on_event(msg),
                _ => {}
            }
        }
        for (_, tx) in s2.pending.lock().unwrap_or_else(std::sync::PoisonError::into_inner).drain() {
            let _ = tx.send(json!({ "success": false, "message": "the debug adapter exited" }));
        }
        on_exit();
    });
    session
}

#[derive(Debug, Clone, Deserialize)]
pub struct SourceBreakpoints {
    pub path: PathBuf,
    pub breakpoints: Vec<Value>,
}

pub fn launch_args(cfg: &LaunchConfig, kind: &str, cwd: &Path) -> Value {
    let mut a = json!({
        "program": cfg.program,
        "args": cfg.args,
        "cwd": if cfg.cwd.is_empty() { cwd.to_string_lossy().into_owned() } else { cfg.cwd.clone() },
        "env": cfg.env,
        "stopOnEntry": cfg.stop_on_entry,
        "name": "Cascade IDE",
        "type": kind,
        "request": if cfg.request.is_empty() { "launch" } else { cfg.request.as_str() },
    });
    match kind {
        "debugpy" => {
            a["console"] = json!("internalConsole");
            a["justMyCode"] = json!(true);
            a["redirectOutput"] = json!(true);
            if !cfg.module.is_empty() {
                a["module"] = json!(cfg.module);
                a.as_object_mut().map(|o| o.remove("program"));
            }
        }
        "delve" => {
            a["mode"] = json!(if cfg.request == "attach" {
                "local"
            } else if cfg.program.ends_with(".go") || Path::new(&cfg.program).is_dir() {
                "debug"
            } else {
                "exec"
            });
            if cfg.request == "attach" {
                a["processId"] = json!(cfg.pid);
            }
        }
        "js-debug" => {
            a["type"] = json!("pwa-node");
            a["console"] = json!("internalConsole");
            a["outputCapture"] = json!("std");
            a["sourceMaps"] = json!(true);
            a["skipFiles"] = json!(["<node_internals>/**"]);
            if cfg.request == "attach" {
                a["processId"] = json!(cfg.pid.map(|p| p.to_string()));
            }
        }
        "gdb" | "lldb" => {
            if cfg.request == "attach" {
                a["pid"] = json!(cfg.pid);
            }
            a["stopAtBeginningOfMainSubprogram"] = json!(cfg.stop_on_entry);
        }
        "kotlin" => return super::jvm::kotlin_args(cfg, cwd),
        _ => {}
    }
    if cfg.request == "attach" && kind != "js-debug" {
        a["processId"] = json!(cfg.pid);
    }
    if let Some(o) = cfg.extra.as_object() {
        for (k, v) in o {
            a[k] = v.clone();
        }
    }
    a
}

#[derive(Debug, serde::Serialize)]
pub struct Process {
    pub pid: u32,
    pub name: String,
    pub command: String,
}

pub fn processes() -> Vec<Process> {
    // `-ax` and one `-o` per column: BSD `ps` reads `-e` as "show the environment" and `a=,b=` as one header.
    let out = if cfg!(windows) {
        Command::new("tasklist").args(["/fo", "csv", "/nh"]).output()
    } else {
        Command::new("ps").args(["-ax", "-o", "pid=", "-o", "comm=", "-o", "args="]).output()
    };
    let Ok(out) = out else { return Vec::new() };
    let text = String::from_utf8_lossy(&out.stdout);
    let me = std::process::id();
    text.lines()
        .filter_map(|l| {
            if cfg!(windows) {
                let f: Vec<&str> = l.split("\",\"").map(|x| x.trim_matches('"')).collect();
                Some(Process {
                    pid: f.get(1)?.parse().ok()?,
                    name: f.first()?.to_string(),
                    command: f.first()?.to_string(),
                })
            } else {
                let l = l.trim_start();
                let (pid, rest) = l.split_once(' ')?;
                let rest = rest.trim_start();
                let (name, cmd) = rest.split_once(' ').unwrap_or((rest, rest));
                Some(Process { pid: pid.parse().ok()?, name: name.to_string(), command: cmd.trim().to_string() })
            }
        })
        .filter(|p| p.pid != me)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_messages() {
        let mut buf = Vec::new();
        write_msg(&mut buf, &json!({"a": 1})).unwrap();
        write_msg(&mut buf, &json!({"b": "é"})).unwrap();
        let mut r = BufReader::new(&buf[..]);
        assert_eq!(read_msg(&mut r).unwrap(), json!({"a": 1}));
        assert_eq!(read_msg(&mut r).unwrap(), json!({"b": "é"}));
        assert!(read_msg(&mut r).is_none());
        let cfg = LaunchConfig { program: "main.go".into(), ..Default::default() };
        assert_eq!(launch_args(&cfg, "delve", Path::new("/p"))["mode"], "debug");
        assert!(!processes().is_empty());
    }
}
