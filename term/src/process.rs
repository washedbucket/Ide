//! Running programs for builds, runs and tasks: secrets removed from their environment and, with the strict setting,
//! an operating-system sandbox (bubblewrap on Linux, sandbox-exec on macOS).

use std::io::Write;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sandbox {
    Standard,
    Strict,
}

#[derive(Debug)]
pub enum Output {
    Stdout(String),
    Stderr(String),
    Exited(Option<i32>),
}

pub struct Job {
    pub rx: Receiver<Output>,
    child: Arc<Mutex<Option<Child>>>,
    stdin: Option<Mutex<ChildStdin>>,
}

impl Job {
    pub fn send_line(&self, line: &str) -> bool {
        match &self.stdin {
            Some(stdin) => {
                let mut w = stdin.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                writeln!(w, "{line}").and_then(|_| w.flush()).is_ok()
            }
            None => false,
        }
    }

    pub fn kill(&self) {
        if let Some(child) = self.child.lock().unwrap_or_else(std::sync::PoisonError::into_inner).as_mut() {
            let _ = child.kill();
        }
    }
}

pub fn is_secret(key: &str) -> bool {
    let k = key.to_ascii_uppercase();
    ["API_KEY", "TOKEN", "SECRET", "PASSWORD", "CREDENTIAL", "PRIVATE_KEY"].iter().any(|s| k.contains(s))
        || k.starts_with("AWS_")
}

fn shell() -> (&'static str, &'static str) {
    if cfg!(windows) { ("cmd", "/C") } else { ("sh", "-c") }
}

fn build_command(
    cmd: &str,
    cwd: &Path,
    sandbox: Sandbox,
    allow_network: bool,
    read_only: &[PathBuf],
    notes: &Sender<Output>,
) -> Command {
    let (sh, flag) = shell();
    if sandbox == Sandbox::Strict {
        if cfg!(target_os = "linux") && crate::which::which("bwrap").is_ok() {
            let project = cwd.to_string_lossy().to_string();
            let mut c = Command::new("bwrap");
            c.args(["--ro-bind", "/", "/", "--dev", "/dev", "--proc", "/proc", "--tmpfs", "/tmp"]);

            if let Ok(home) = std::env::var("HOME") {
                c.args(["--tmpfs", &home]);

                for sub in [".cargo", ".rustup", ".gradle", ".m2", ".npm", ".local", "go", ".dotnet"] {
                    let p = format!("{home}/{sub}");
                    if Path::new(&p).exists() {
                        c.args(["--ro-bind", &p, &p]);
                    }
                }

                for sub in [".cargo/registry", ".cargo/git", ".gradle/caches"] {
                    let p = format!("{home}/{sub}");
                    if Path::new(&p).exists() {
                        c.args(["--bind", &p, &p]);
                    }
                }
            }

            for p in read_only {
                let p = p.to_string_lossy().to_string();
                c.args(["--ro-bind", &p, &p]);
            }
            c.args(["--bind", &project, &project, "--chdir", &project]);
            c.args(["--die-with-parent", "--new-session", "--unshare-pid", "--unshare-ipc"]);
            if !allow_network {
                c.arg("--unshare-net");
            }
            c.args([sh, flag, cmd]);
            return c;
        }
        if cfg!(target_os = "macos") {
            let project = cwd.to_string_lossy().replace('"', "");
            let net = if allow_network { "" } else { "(deny network*)" };
            let profile = format!(
                "(version 1)(allow default){net}(deny file-write*)(allow file-write* (subpath \"{project}\") (subpath \"/private/tmp\") (subpath \"/private/var/folders\") (literal \"/dev/null\"))"
            );
            let mut c = Command::new("sandbox-exec");
            c.args(["-p", &profile, sh, flag, cmd]);
            return c;
        }
        let _ = notes.send(Output::Stderr(
            "[cascade-ide] Strict sandbox unavailable on this system (install bubblewrap on Linux); running with Standard isolation.".into(),
        ));
    }
    let mut c = Command::new(sh);
    c.args([flag, cmd]);
    c
}

/// A command line made only of `git` commands joined by `&&`, as the argument lists to run in this process.
fn git_steps(cmd: &str) -> Option<Vec<Vec<String>>> {
    let words = shell_words(cmd)?;
    let mut steps: Vec<Vec<String>> = vec![Vec::new()];
    for w in words {
        if w == "&&" {
            steps.push(Vec::new());
        } else {
            steps.last_mut()?.push(w);
        }
    }
    let mut out = Vec::new();
    for s in steps {
        let (first, rest) = s.split_first()?;
        if first != "git" || rest.is_empty() {
            return None;
        }
        let mut rest = rest.to_vec();
        while rest.first().map(String::as_str) == Some("--no-pager") {
            rest.remove(0);
        }
        out.push(rest);
    }
    Some(out)
}

/// Splits a command line the way the shell would for single quotes, double quotes and backslashes; `None` when it
/// holds anything else a shell would act on (pipes, redirects, variables, `;`, `||`, subshells).
fn shell_words(line: &str) -> Option<Vec<String>> {
    let mut words = Vec::new();
    let mut cur = String::new();
    let mut open = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                open = true;
                loop {
                    match chars.next()? {
                        '\'' => break,
                        x => cur.push(x),
                    }
                }
            }
            '"' => {
                open = true;
                loop {
                    match chars.next()? {
                        '"' if chars.peek() == Some(&'"') && cfg!(windows) => {
                            chars.next();
                            cur.push('"');
                        }
                        '"' => break,
                        '\\' if !cfg!(windows) => cur.push(chars.next()?),
                        '$' | '`' => return None,
                        x => cur.push(x),
                    }
                }
            }
            ' ' | '\t' => {
                if open || !cur.is_empty() {
                    words.push(std::mem::take(&mut cur));
                    open = false;
                }
            }
            '~' if !open => return None,
            '~' => cur.push('~'),
            '|' | ';' | '<' | '>' | '$' | '`' | '(' | ')' | '\n' | '*' | '?' => return None,
            '&' => {
                if chars.next() != Some('&') || open || !cur.is_empty() {
                    return None;
                }
                words.push("&&".into());
            }
            x => {
                cur.push(x);
                open = true;
            }
        }
    }
    if open || !cur.is_empty() {
        words.push(cur);
    }
    Some(words)
}

pub fn spawn(
    cmd: &str,
    cwd: &Path,
    sandbox: Sandbox,
    allow_network: bool,
    extra_env: &[(String, String)],
    interactive: bool,
) -> Job {
    spawn_with_paths(cmd, cwd, sandbox, allow_network, extra_env, interactive, &[])
}

pub fn spawn_with_paths(
    cmd: &str,
    cwd: &Path,
    sandbox: Sandbox,
    allow_network: bool,
    extra_env: &[(String, String)],
    interactive: bool,
    read_only: &[PathBuf],
) -> Job {
    let (tx, rx) = channel();
    if let Some(steps) = git_steps(cmd) {
        let dir = cwd.to_path_buf();
        let sender = tx.clone();
        let env: Vec<(String, String)> = extra_env.to_vec();
        std::thread::spawn(move || {
            let mut code = 0;
            for args in steps {
                let _ = &env;
                let out = git::cli::run(&dir, args, &[]);
                for line in out.text().lines() {
                    let _ = sender.send(Output::Stdout(line.to_string()));
                }
                for line in String::from_utf8_lossy(&out.stderr).lines() {
                    let _ = sender.send(Output::Stderr(line.to_string()));
                }
                if !out.success() {
                    code = out.status;
                    break;
                }
            }
            let _ = sender.send(Output::Exited(Some(code)));
        });
        return Job { rx, child: Arc::new(Mutex::new(None)), stdin: None };
    }
    let mut command = build_command(cmd, cwd, sandbox, allow_network, read_only, &tx);
    command
        .current_dir(cwd)
        .stdin(if interactive { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, _) in std::env::vars() {
        if is_secret(&k) {
            command.env_remove(&k);
        }
    }
    for (k, v) in extra_env {
        command.env(k, v);
    }

    command.env("CARGO_TERM_COLOR", "never").env("NO_COLOR", "1").env("TERM", "dumb");

    let child_slot = Arc::new(Mutex::new(None));
    let mut stdin = None;
    match command.spawn() {
        Ok(mut child) => {
            stdin = child.stdin.take().map(Mutex::new);
            let stdout = child.stdout.take();
            let stderr = child.stderr.take();
            *child_slot.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(child);
            let mut readers = Vec::new();
            if let Some(out) = stdout {
                let tx = tx.clone();
                readers.push(std::thread::spawn(move || {
                    for line in BufReader::new(out).lines().map_while(Result::ok) {
                        let _ = tx.send(Output::Stdout(line));
                    }
                }));
            }
            if let Some(err) = stderr {
                let tx = tx.clone();
                readers.push(std::thread::spawn(move || {
                    for line in BufReader::new(err).lines().map_while(Result::ok) {
                        let _ = tx.send(Output::Stderr(line));
                    }
                }));
            }
            let slot = child_slot.clone();
            std::thread::spawn(move || {
                for r in readers {
                    let _ = r.join();
                }

                let code = loop {
                    let status =
                        slot.lock().unwrap_or_else(std::sync::PoisonError::into_inner).as_mut().map(|c| c.try_wait());
                    match status {
                        Some(Ok(Some(s))) => break s.code(),
                        Some(Ok(None)) => std::thread::sleep(std::time::Duration::from_millis(20)),
                        _ => break None,
                    }
                };
                let _ = tx.send(Output::Exited(code));
            });
        }
        Err(e) => {
            let _ = tx.send(Output::Stderr(format!("[cascade-ide] failed to start `{cmd}`: {e}")));
            let _ = tx.send(Output::Exited(None));
        }
    }
    Job { rx, child: child_slot, stdin }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_are_detected() {
        assert!(is_secret("ANTHROPIC_API_KEY"));
        assert!(is_secret("github_token"));
        assert!(!is_secret("PATH"));
    }

    #[cfg(unix)]
    #[test]
    fn streams_output_and_hides_secrets() {
        unsafe { std::env::set_var("CASCADE_IDE_TEST_API_KEY", "shh") };
        let job =
            spawn("echo hi; echo \"k=$CASCADE_IDE_TEST_API_KEY\"", Path::new("."), Sandbox::Standard, true, &[], false);
        let mut lines = Vec::new();
        for msg in job.rx.iter() {
            match msg {
                Output::Stdout(l) => lines.push(l),
                Output::Exited(code) => {
                    assert_eq!(code, Some(0));
                    break;
                }
                Output::Stderr(_) => {}
            }
        }
        assert_eq!(lines, vec!["hi", "k="]);
    }
}

#[cfg(all(test, target_os = "linux"))]
mod sandbox_tests {
    use super::*;

    fn run(cmd: &str, cwd: &Path) -> (Vec<String>, Option<i32>) {
        let job = spawn(cmd, cwd, Sandbox::Strict, false, &[], false);
        let mut lines = Vec::new();
        for msg in job.rx.iter() {
            match msg {
                Output::Stdout(l) | Output::Stderr(l) => lines.push(l),
                Output::Exited(c) => return (lines, c),
            }
        }
        (lines, None)
    }

    #[test]
    fn strict_sandbox_limits_writes_to_project() {
        if crate::which::which("bwrap").is_err() {
            return;
        }
        let project = std::env::temp_dir().join(format!("cascade-ide-sbx-{}", std::process::id()));
        std::fs::create_dir_all(&project).unwrap();
        let (_, inside) = run("echo ok > inside.txt", &project);
        assert_eq!(inside, Some(0));
        assert!(project.join("inside.txt").exists());
        let outside = std::env::temp_dir().join("cascade-ide-sbx-escape.txt");
        let _ = run(&format!("echo bad > {}", outside.display()), &project);
        assert!(!outside.exists(), "write outside the project must not reach the real filesystem");
        std::fs::remove_dir_all(&project).ok();
    }
}
