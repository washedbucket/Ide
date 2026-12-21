//! The integrated terminal: the shells on this computer, their launch settings, shell integration and history.

use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Shell {
    pub id: String,
    pub name: String,
    pub path: String,
    pub integration: bool,
}

pub struct Launch {
    pub program: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub name: String,
    pub integration: bool,
}

const BASH: &str = r#"if [ -z "$CASCADE_IDE_SHELL_INTEGRATION" ]; then
CASCADE_IDE_SHELL_INTEGRATION=1
[ -r /etc/bash.bashrc ] && . /etc/bash.bashrc
[ -r "$HOME/.bashrc" ] && . "$HOME/.bashrc"
__cascadeIde_precmd() {
  local s=$?
  printf '\033]133;D;%s\007\033]7;file://%s%s\007' "$s" "${HOSTNAME:-localhost}" "$PWD"
}
__cascadeIde_wrap() {
  case "$PS1" in
    *'133;A'*) ;;
    *) PS1="\[\033]133;A\007\]${PS1}\[\033]133;B\007\]" ;;
  esac
}
PROMPT_COMMAND="__cascadeIde_precmd${PROMPT_COMMAND:+;$PROMPT_COMMAND};__cascadeIde_wrap"
PS0="${PS0}\033]133;C\007"
fi
"#;

const ZSHENV: &str = r#"__cascadeIde_zd="$ZDOTDIR"
ZDOTDIR="${CASCADE_IDE_USER_ZDOTDIR:-$HOME}"
[ -f "$ZDOTDIR/.zshenv" ] && . "$ZDOTDIR/.zshenv"
CASCADE_IDE_USER_ZDOTDIR="$ZDOTDIR"
ZDOTDIR="$__cascadeIde_zd"
"#;

const ZSHRC: &str = r#"ZDOTDIR="${CASCADE_IDE_USER_ZDOTDIR:-$HOME}"
[ -f "$ZDOTDIR/.zshrc" ] && . "$ZDOTDIR/.zshrc"
__cascadeIde_precmd() {
  local s=$?
  print -n "\e]133;D;$s\a\e]7;file://${HOST:-localhost}$PWD\a\e]133;A\a"
  [[ "$PS1" == *'133;B'* ]] || PS1="$PS1%{"$'\e]133;B\a'"%}"
}
__cascadeIde_preexec() { print -n "\e]133;C\a" }
precmd_functions=(__cascadeIde_precmd $precmd_functions)
preexec_functions+=(__cascadeIde_preexec)
"#;

const FISH: &str = r#"function __cascadeIde_postexec --on-event fish_postexec
    set -g __cascadeIde_status $status
end
function __cascadeIde_preexec --on-event fish_preexec
    printf '\e]133;C\a'
end
function __cascadeIde_prompt --on-event fish_prompt
    printf '\e]133;D;%s\a\e]7;file://%s%s\a\e]133;A\a' "$__cascadeIde_status" (hostname) "$PWD"
end
if functions -q fish_prompt; and not functions -q __cascadeIde_orig_prompt
    functions -c fish_prompt __cascadeIde_orig_prompt
    function fish_prompt
        __cascadeIde_orig_prompt
        printf '\e]133;B\a'
    end
end
"#;

const PWSH: &str = r#"$global:__cascadeIdeOrigPrompt = $function:prompt
function global:prompt {
  $s = if ($?) { 0 } elseif ($global:LASTEXITCODE) { $global:LASTEXITCODE } else { 1 }
  $e = [char]27; $b = [char]7
  $p = ($PWD.ProviderPath -replace '\\', '/')
  if (-not $p.StartsWith('/')) { $p = '/' + $p }
  $head = "$e]133;D;$s$b$e]7;file://$([Environment]::MachineName)$p$b$e]133;A$b"
  $head + (& $global:__cascadeIdeOrigPrompt) + "$e]133;B$b"
}
try {
  Set-PSReadLineKeyHandler -Chord Enter -ScriptBlock {
    [Console]::Write("$([char]27)]133;C$([char]7)")
    [Microsoft.PowerShell.PSConsoleReadLine]::AcceptLine()
  }
} catch {}
"#;

fn integration_dir() -> PathBuf {
    crate::settings::config_dir().join("shell-integration")
}

fn write_if_changed(path: &Path, content: &str) -> std::io::Result<()> {
    if std::fs::read_to_string(path).ok().as_deref() == Some(content) {
        return Ok(());
    }
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p)?;
    }
    std::fs::write(path, content)
}

fn which(bin: &str) -> Option<PathBuf> {
    if Path::new(bin).is_absolute() {
        return Path::new(bin).is_file().then(|| PathBuf::from(bin));
    }
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        for name in exe_names(bin) {
            let p = dir.join(&name);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

fn exe_names(bin: &str) -> Vec<String> {
    if cfg!(windows) && !bin.contains('.') {
        vec![format!("{bin}.exe"), format!("{bin}.cmd"), format!("{bin}.bat")]
    } else {
        vec![bin.to_string()]
    }
}

fn kind_of(path: &str) -> &'static str {
    let base = Path::new(path).file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
    match base.as_str() {
        "bash" => "bash",
        "zsh" => "zsh",
        "fish" => "fish",
        "pwsh" | "powershell" => "pwsh",
        "cmd" => "cmd",
        "nu" => "nu",
        "sh" | "dash" | "ash" => "sh",
        _ => "other",
    }
}

pub fn shells() -> Vec<Shell> {
    let mut out: Vec<Shell> = Vec::new();
    let mut add = |id: &str, name: &str, path: PathBuf| {
        let p = path.to_string_lossy().to_string();
        if !out.iter().any(|s| s.path == p || s.id == id) {
            let k = kind_of(&p);
            out.push(Shell {
                id: id.into(),
                name: name.into(),
                path: p,
                integration: matches!(k, "bash" | "zsh" | "fish" | "pwsh" | "cmd"),
            });
        }
    };
    if cfg!(windows) {
        for (id, name, bin) in [
            ("pwsh", "PowerShell 7", "pwsh"),
            ("powershell", "Windows PowerShell", "powershell"),
            ("cmd", "Command Prompt", "cmd"),
            ("wsl", "WSL", "wsl"),
            ("nu", "Nushell", "nu"),
        ] {
            if let Some(p) = which(bin) {
                add(id, name, p);
            }
        }
        for base in
            [std::env::var("ProgramFiles").unwrap_or_default(), std::env::var("ProgramW6432").unwrap_or_default()]
        {
            let p = Path::new(&base).join("Git").join("bin").join("bash.exe");
            if !base.is_empty() && p.is_file() {
                add("gitbash", "Git Bash", p);
            }
        }
    } else {
        if let Ok(sh) = std::env::var("SHELL")
            && Path::new(&sh).is_file()
        {
            let k = kind_of(&sh);
            add(
                k,
                &format!(
                    "{} (default)",
                    Path::new(&sh).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()
                ),
                PathBuf::from(sh),
            );
        }
        for (id, name, bin) in [
            ("bash", "bash", "bash"),
            ("zsh", "zsh", "zsh"),
            ("fish", "fish", "fish"),
            ("pwsh", "PowerShell", "pwsh"),
            ("nu", "Nushell", "nu"),
            ("sh", "sh", "sh"),
        ] {
            if let Some(p) = which(bin) {
                add(id, name, p);
            }
        }
    }
    out
}

fn default_shell() -> String {
    if cfg!(windows) {
        which("pwsh")
            .or_else(|| which("powershell"))
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_else(|| std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".into()))
    } else {
        std::env::var("SHELL").ok().filter(|s| Path::new(s).is_file()).unwrap_or_else(|| {
            if cfg!(any(target_os = "freebsd", target_os = "openbsd", target_os = "netbsd", target_os = "dragonfly")) {
                "/bin/sh"
            } else {
                "/bin/bash"
            }
            .into()
        })
    }
}

pub fn launch(pref: &str, extra_args: &[String], integration: bool) -> Result<Launch, String> {
    let program = if pref.is_empty() {
        default_shell()
    } else if let Some(s) = shells().into_iter().find(|s| s.id == pref || s.path == pref) {
        s.path
    } else {
        which(pref).map(|p| p.to_string_lossy().to_string()).ok_or_else(|| format!("shell `{pref}` was not found"))?
    };
    let kind = kind_of(&program);
    let name =
        Path::new(&program).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "shell".into());
    let mut args: Vec<String> = Vec::new();
    let mut env: Vec<(String, String)> = Vec::new();
    let mut on = false;
    if integration && extra_args.is_empty() {
        let dir = integration_dir();
        match kind {
            "bash" => {
                let f = dir.join("cascade-ide.bash");
                if write_if_changed(&f, BASH).is_ok() {
                    args = vec!["--rcfile".into(), f.to_string_lossy().to_string(), "-i".into()];
                    on = true;
                }
            }
            "zsh" => {
                let zd = dir.join("zsh");
                if write_if_changed(&zd.join(".zshenv"), ZSHENV).is_ok()
                    && write_if_changed(&zd.join(".zshrc"), ZSHRC).is_ok()
                {
                    let user = std::env::var("ZDOTDIR").unwrap_or_else(|_| std::env::var("HOME").unwrap_or_default());
                    env.push(("CASCADE_IDE_USER_ZDOTDIR".into(), user));
                    env.push(("ZDOTDIR".into(), zd.to_string_lossy().to_string()));
                    args = vec!["-i".into()];
                    on = true;
                }
            }
            "fish" => {
                let f = dir.join("cascade-ide.fish");
                if write_if_changed(&f, FISH).is_ok() {
                    args =
                        vec!["--init-command".into(), format!("source '{}'", f.to_string_lossy().replace('\'', "\\'"))];
                    on = true;
                }
            }
            "pwsh" => {
                let f = dir.join("cascade-ide.ps1");
                if write_if_changed(&f, PWSH).is_ok() {
                    args = vec![
                        "-NoLogo".into(),
                        "-NoExit".into(),
                        "-Command".into(),
                        format!(". '{}'", f.to_string_lossy().replace('\'', "''")),
                    ];
                    on = true;
                }
            }
            "cmd" => {
                env.push(("PROMPT".into(), "$e]133;D$e\\$e]133;A$e\\$P$G$e]133;B$e\\".into()));
                on = true;
            }
            _ => {}
        }
    }
    if !extra_args.is_empty() {
        args = extra_args.to_vec();
    }
    env.push(("CASCADE_IDE_TERMINAL".into(), "1".into()));
    Ok(Launch { program, args, env, name, integration: on })
}

fn tail_text(path: &Path, max: u64) -> String {
    let Ok(meta) = std::fs::metadata(path) else { return String::new() };
    let Ok(bytes) = std::fs::read(path) else { return String::new() };
    let start = meta.len().saturating_sub(max) as usize;
    String::from_utf8_lossy(&bytes[start.min(bytes.len())..]).into_owned()
}

pub fn history(limit: usize) -> Vec<String> {
    let home = PathBuf::from(std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")).unwrap_or_default());
    let mut entries: Vec<String> = Vec::new();
    let bash = std::env::var("HISTFILE").map(PathBuf::from).unwrap_or_else(|_| home.join(".bash_history"));
    entries.extend(tail_text(&bash, 512 * 1024).lines().filter(|l| !l.starts_with('#')).map(str::to_string));
    for z in [home.join(".zsh_history"), home.join(".zhistory")] {
        for l in tail_text(&z, 512 * 1024).lines() {
            let cmd = if l.starts_with(": ") { l.split_once(';').map_or(l, |x| x.1) } else { l };
            entries.push(cmd.to_string());
        }
    }
    for l in tail_text(&home.join(".local/share/fish/fish_history"), 512 * 1024).lines() {
        if let Some(c) = l.strip_prefix("- cmd: ") {
            entries.push(c.replace("\\n", "\n"));
        }
    }
    let appdata = std::env::var("APPDATA").map(PathBuf::from).unwrap_or_else(|_| home.join(".local/share"));
    for p in [
        appdata.join("Microsoft/Windows/PowerShell/PSReadLine/ConsoleHost_history.txt"),
        home.join(".local/share/powershell/PSReadLine/ConsoleHost_history.txt"),
    ] {
        entries.extend(tail_text(&p, 512 * 1024).lines().map(str::to_string));
    }
    let mut seen = std::collections::HashSet::new();
    let mut out: Vec<String> = Vec::new();
    for e in entries.into_iter().rev() {
        let t = e.trim();
        if t.is_empty() || t.len() > 2000 {
            continue;
        }
        if seen.insert(t.to_string()) {
            out.push(t.to_string());
            if out.len() >= limit {
                break;
            }
        }
    }
    out
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Item {
    pub label: String,
    pub detail: String,
    pub kind: &'static str,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Completion {
    pub token: String,
    pub items: Vec<Item>,
}

fn tokenize(line: &str) -> (Vec<String>, String) {
    let mut words = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut esc = false;
    for ch in line.chars() {
        if esc {
            cur.push(ch);
            esc = false;
            continue;
        }
        match (ch, quote) {
            ('\\', None) if !cfg!(windows) => esc = true,
            ('"' | '\'', None) => quote = Some(ch),
            (c, Some(q)) if c == q => quote = None,
            (c, None) if c.is_whitespace() => {
                if !cur.is_empty() {
                    words.push(std::mem::take(&mut cur));
                }
            }
            ('|' | ';' | '&', None) => {
                words.clear();
                cur.clear();
            }
            (c, _) => cur.push(c),
        }
    }
    (words, cur)
}

fn path_executables() -> &'static Vec<String> {
    static CACHE: OnceLock<Vec<String>> = OnceLock::new();
    CACHE.get_or_init(|| {
        let mut out = std::collections::BTreeSet::new();
        if let Some(path) = std::env::var_os("PATH") {
            for dir in std::env::split_paths(&path) {
                let Ok(rd) = std::fs::read_dir(&dir) else { continue };
                for e in rd.flatten().take(5000) {
                    let name = e.file_name().to_string_lossy().to_string();
                    let exec = if cfg!(windows) {
                        let l = name.to_lowercase();
                        l.ends_with(".exe") || l.ends_with(".cmd") || l.ends_with(".bat") || l.ends_with(".ps1")
                    } else {
                        use_unix_exec(&e.path())
                    };
                    if exec {
                        let n = if cfg!(windows) {
                            name.rsplit_once('.').map_or(name.clone(), |x| x.0.to_string())
                        } else {
                            name
                        };
                        out.insert(n);
                    }
                }
            }
        }
        out.into_iter().collect()
    })
}

#[cfg(unix)]
fn use_unix_exec(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn use_unix_exec(_p: &Path) -> bool {
    false
}

fn quick(cmd: &str, args: &[&str], cwd: &Path) -> String {
    let mut c = std::process::Command::new(cmd);
    c.args(args)
        .current_dir(cwd)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000);
    }
    let Ok(mut child) = c.spawn() else { return String::new() };
    let deadline = std::time::Instant::now() + Duration::from_millis(1500);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if std::time::Instant::now() < deadline => std::thread::sleep(Duration::from_millis(15)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return String::new();
            }
        }
    }
    let mut out = String::new();
    if let Some(mut so) = child.stdout.take() {
        use std::io::Read;
        let _ = so.read_to_string(&mut out);
    }
    out
}

fn items(list: &[(&str, &str)], kind: &'static str) -> Vec<Item> {
    list.iter().map(|(l, d)| Item { label: l.to_string(), detail: d.to_string(), kind }).collect()
}

const GIT: &[(&str, &str)] = &[
    ("status", "working tree status"),
    ("add", "stage changes"),
    ("commit", "record changes"),
    ("push", "upload commits"),
    ("pull", "fetch and integrate"),
    ("fetch", "download objects"),
    ("checkout", "switch branches or restore files"),
    ("switch", "switch branches"),
    ("branch", "list, create or delete branches"),
    ("merge", "join histories"),
    ("rebase", "reapply commits"),
    ("log", "show commit logs"),
    ("diff", "show changes"),
    ("stash", "stash changes"),
    ("reset", "reset HEAD"),
    ("restore", "restore files"),
    ("clone", "clone a repository"),
    ("init", "create a repository"),
    ("remote", "manage remotes"),
    ("tag", "manage tags"),
    ("cherry-pick", "apply commits"),
    ("revert", "revert commits"),
    ("show", "show objects"),
    ("blame", "line authorship"),
    ("bisect", "binary search for a bug"),
    ("worktree", "manage worktrees"),
    ("submodule", "manage submodules"),
    ("clean", "remove untracked files"),
    ("reflog", "reference logs"),
    ("config", "get and set options"),
];
const GIT_REF_SUBS: &[&str] = &[
    "checkout",
    "switch",
    "merge",
    "rebase",
    "branch",
    "diff",
    "log",
    "cherry-pick",
    "reset",
    "show",
    "revert",
    "push",
    "pull",
];
const GIT_FILE_SUBS: &[&str] = &["add", "restore", "rm", "diff", "checkout", "blame", "mv"];
const GIT_OPTS: &[(&str, &[(&str, &str)])] = &[
    (
        "commit",
        &[
            ("-m", "message"),
            ("-a", "stage tracked changes"),
            ("--amend", "amend last commit"),
            ("--no-verify", "skip hooks"),
            ("--fixup", "fixup commit"),
            ("-S", "GPG sign"),
        ],
    ),
    (
        "push",
        &[
            ("-u", "set upstream"),
            ("--force-with-lease", "safe force push"),
            ("--tags", "push tags"),
            ("--delete", "delete remote ref"),
            ("--dry-run", "simulate"),
        ],
    ),
    ("pull", &[("--rebase", "rebase instead of merge"), ("--ff-only", "fast-forward only"), ("--no-rebase", "merge")]),
    (
        "log",
        &[
            ("--oneline", "one line per commit"),
            ("--graph", "ASCII graph"),
            ("--all", "all refs"),
            ("-p", "show patches"),
            ("--stat", "diffstat"),
            ("--author", "filter by author"),
            ("--since", "date filter"),
        ],
    ),
    ("checkout", &[("-b", "create branch"), ("--", "restore files"), ("-", "previous branch")]),
    ("switch", &[("-c", "create branch"), ("-", "previous branch"), ("--detach", "detach HEAD")]),
    (
        "branch",
        &[
            ("-d", "delete merged"),
            ("-D", "force delete"),
            ("-a", "all branches"),
            ("-m", "rename"),
            ("--show-current", "current branch"),
        ],
    ),
    (
        "stash",
        &[
            ("push", "stash changes"),
            ("pop", "apply and drop"),
            ("apply", "apply"),
            ("list", "list stashes"),
            ("drop", "drop a stash"),
            ("show", "show a stash"),
            ("-u", "include untracked"),
        ],
    ),
    (
        "reset",
        &[
            ("--soft", "keep index and tree"),
            ("--mixed", "keep tree"),
            ("--hard", "discard everything"),
            ("HEAD~1", "previous commit"),
        ],
    ),
    (
        "rebase",
        &[
            ("-i", "interactive"),
            ("--continue", "continue"),
            ("--abort", "abort"),
            ("--skip", "skip commit"),
            ("--onto", "rebase onto"),
        ],
    ),
    (
        "diff",
        &[
            ("--staged", "staged changes"),
            ("--stat", "diffstat"),
            ("--name-only", "file names"),
            ("--word-diff", "word diff"),
        ],
    ),
];
const NODE_SUBS: &[(&str, &str)] = &[
    ("install", "install dependencies"),
    ("run", "run a script"),
    ("test", "run tests"),
    ("start", "start script"),
    ("build", "build script"),
    ("add", "add a dependency"),
    ("remove", "remove a dependency"),
    ("exec", "run a package binary"),
    ("ci", "clean install"),
    ("update", "update dependencies"),
    ("outdated", "list outdated"),
    ("audit", "security audit"),
    ("init", "create package.json"),
    ("publish", "publish package"),
    ("dlx", "run without installing"),
    ("why", "explain a dependency"),
];
const CARGO_SUBS: &[(&str, &str)] = &[
    ("build", "compile"),
    ("run", "build and run"),
    ("test", "run tests"),
    ("check", "type-check"),
    ("clippy", "lint"),
    ("fmt", "format"),
    ("doc", "build docs"),
    ("add", "add a dependency"),
    ("remove", "remove a dependency"),
    ("update", "update Cargo.lock"),
    ("bench", "benchmarks"),
    ("clean", "remove target"),
    ("install", "install a binary"),
    ("publish", "publish crate"),
    ("tree", "dependency tree"),
    ("new", "new package"),
    ("init", "init package"),
    ("fix", "apply compiler suggestions"),
    ("metadata", "package metadata"),
];
const DOCKER_SUBS: &[(&str, &str)] = &[
    ("ps", "list containers"),
    ("images", "list images"),
    ("build", "build an image"),
    ("run", "run a container"),
    ("exec", "run in a container"),
    ("logs", "container logs"),
    ("pull", "pull an image"),
    ("push", "push an image"),
    ("compose", "multi-container apps"),
    ("stop", "stop containers"),
    ("start", "start containers"),
    ("restart", "restart containers"),
    ("rm", "remove containers"),
    ("rmi", "remove images"),
    ("network", "manage networks"),
    ("volume", "manage volumes"),
    ("system", "manage Docker"),
    ("inspect", "low-level info"),
    ("login", "log in to a registry"),
];
const COMPOSE_SUBS: &[(&str, &str)] = &[
    ("up", "create and start"),
    ("down", "stop and remove"),
    ("ps", "list containers"),
    ("logs", "view output"),
    ("build", "build services"),
    ("pull", "pull images"),
    ("restart", "restart services"),
    ("exec", "run in a service"),
    ("run", "one-off command"),
    ("config", "validate config"),
    ("stop", "stop services"),
    ("start", "start services"),
];
const GO_SUBS: &[(&str, &str)] = &[
    ("build", "compile packages"),
    ("run", "compile and run"),
    ("test", "test packages"),
    ("mod", "module maintenance"),
    ("get", "add dependencies"),
    ("install", "install packages"),
    ("fmt", "gofmt"),
    ("vet", "report suspicious constructs"),
    ("generate", "run generators"),
    ("env", "environment"),
    ("version", "Go version"),
    ("work", "workspaces"),
    ("clean", "remove object files"),
    ("tool", "run a tool"),
    ("list", "list packages"),
];
const GO_MOD: &[(&str, &str)] = &[
    ("tidy", "sync go.mod"),
    ("download", "download modules"),
    ("init", "new module"),
    ("vendor", "vendor dependencies"),
    ("why", "explain dependencies"),
    ("graph", "requirement graph"),
    ("edit", "edit go.mod"),
    ("verify", "verify dependencies"),
];
const KUBECTL_SUBS: &[(&str, &str)] = &[
    ("get", "display resources"),
    ("describe", "show details"),
    ("apply", "apply a configuration"),
    ("delete", "delete resources"),
    ("logs", "print logs"),
    ("exec", "run in a container"),
    ("port-forward", "forward ports"),
    ("config", "kubeconfig"),
    ("rollout", "manage rollouts"),
    ("scale", "set replicas"),
    ("create", "create a resource"),
    ("edit", "edit a resource"),
    ("top", "resource usage"),
];
const K8S_RES: &[(&str, &str)] = &[
    ("pods", ""),
    ("services", ""),
    ("deployments", ""),
    ("nodes", ""),
    ("namespaces", ""),
    ("configmaps", ""),
    ("secrets", ""),
    ("ingresses", ""),
    ("jobs", ""),
    ("cronjobs", ""),
    ("statefulsets", ""),
    ("daemonsets", ""),
    ("events", ""),
    ("pv", ""),
    ("pvc", ""),
];
const PY_MODULES: &[(&str, &str)] = &[
    ("pip", "package installer"),
    ("venv", "virtual environments"),
    ("pytest", "tests"),
    ("http.server", "static file server"),
    ("json.tool", "pretty-print JSON"),
    ("unittest", "tests"),
    ("pdb", "debugger"),
    ("cProfile", "profiler"),
    ("timeit", "micro benchmarks"),
    ("black", "formatter"),
    ("ruff", "linter"),
    ("mypy", "type checker"),
    ("build", "build packages"),
    ("uvicorn", "ASGI server"),
    ("flask", "Flask CLI"),
    ("django", "Django admin"),
];
const BUILTINS: &[&str] = &[
    "cd", "export", "source", "alias", "unalias", "echo", "exit", "history", "pushd", "popd", "set", "unset", "type",
    "which", "exec", "jobs", "fg", "bg", "kill", "wait", "clear",
];

fn find_up(cwd: &Path, name: &str) -> Option<PathBuf> {
    let mut d = Some(cwd);
    while let Some(dir) = d {
        let p = dir.join(name);
        if p.is_file() {
            return Some(p);
        }
        d = dir.parent();
    }
    None
}

fn npm_scripts(cwd: &Path) -> Vec<Item> {
    let Some(p) = find_up(cwd, "package.json") else { return Vec::new() };
    let v: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(p).unwrap_or_default()).unwrap_or_default();
    v.get("scripts")
        .and_then(|s| s.as_object())
        .map(|o| {
            o.iter()
                .map(|(k, v)| Item {
                    label: k.clone(),
                    detail: v.as_str().unwrap_or("").chars().take(60).collect(),
                    kind: "script",
                })
                .collect()
        })
        .unwrap_or_default()
}

fn make_targets(cwd: &Path) -> Vec<Item> {
    let text = ["Makefile", "makefile", "GNUmakefile"]
        .iter()
        .map(|f| cwd.join(f))
        .find(|p| p.is_file())
        .and_then(|p| std::fs::read_to_string(p).ok())
        .unwrap_or_default();
    let re = regex::Regex::new(r"(?m)^([A-Za-z0-9_][A-Za-z0-9_.\-/]*)\s*:([^=]|$)").expect("valid");
    let mut seen = std::collections::HashSet::new();
    re.captures_iter(&text)
        .filter_map(|c| {
            seen.insert(c[1].to_string()).then(|| Item {
                label: c[1].to_string(),
                detail: "make target".into(),
                kind: "target",
            })
        })
        .take(200)
        .collect()
}

fn ssh_hosts() -> Vec<Item> {
    let home = PathBuf::from(std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")).unwrap_or_default());
    std::fs::read_to_string(home.join(".ssh/config"))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.trim().strip_prefix("Host ").or_else(|| l.trim().strip_prefix("host ")))
        .flat_map(|h| h.split_whitespace().map(str::to_string).collect::<Vec<_>>())
        .filter(|h| !h.contains('*') && !h.contains('?'))
        .map(|h| Item { label: h, detail: "ssh host".into(), kind: "host" })
        .collect()
}

fn escape_path(s: &str) -> String {
    if cfg!(windows) {
        if s.contains(' ') { format!("\"{s}\"") } else { s.to_string() }
    } else {
        s.chars().flat_map(|c| if " '\"\\$&;|()<>*?`!#".contains(c) { vec!['\\', c] } else { vec![c] }).collect()
    }
}

fn paths(cwd: &Path, token: &str, dirs_only: bool) -> Vec<Item> {
    let home = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")).unwrap_or_default();
    let expanded = if let Some(rest) = token.strip_prefix('~') { format!("{home}{rest}") } else { token.to_string() };
    let sep = expanded.rfind(['/', '\\']);
    let (dir_part, base) = match sep {
        Some(i) => (&expanded[..=i], &expanded[i + 1..]),
        None => ("", expanded.as_str()),
    };
    let shown_dir = match token.rfind(['/', '\\']) {
        Some(i) => &token[..=i],
        None => "",
    };
    let dir = if dir_part.is_empty() {
        cwd.to_path_buf()
    } else if Path::new(dir_part).is_absolute() {
        PathBuf::from(dir_part)
    } else {
        cwd.join(dir_part)
    };
    let Ok(rd) = std::fs::read_dir(&dir) else { return Vec::new() };
    let lower = base.to_lowercase();
    let mut out: Vec<Item> = Vec::new();
    for e in rd.flatten().take(3000) {
        let name = e.file_name().to_string_lossy().to_string();
        if name.starts_with('.') && !base.starts_with('.') {
            continue;
        }
        let matches = if cfg!(windows) { name.to_lowercase().starts_with(&lower) } else { name.starts_with(base) };
        if !matches {
            continue;
        }
        let is_dir = e.file_type().is_ok_and(|t| t.is_dir() || t.is_symlink() && e.path().is_dir());
        if dirs_only && !is_dir {
            continue;
        }
        let label = format!("{}{}{}", shown_dir, escape_path(&name), if is_dir { "/" } else { "" });
        out.push(Item {
            label,
            detail: if is_dir { "folder".into() } else { String::new() },
            kind: if is_dir { "dir" } else { "file" },
        });
    }
    out.sort_by(|a, b| {
        (a.kind != "dir").cmp(&(b.kind != "dir")).then(a.label.to_lowercase().cmp(&b.label.to_lowercase()))
    });
    out.truncate(300);
    out
}

fn git_refs(cwd: &Path) -> Vec<Item> {
    quick(
        "git",
        &[
            "for-each-ref",
            "--format=%(refname:short)\t%(objecttype)",
            "--sort=-committerdate",
            "refs/heads",
            "refs/remotes",
            "refs/tags",
        ],
        cwd,
    )
    .lines()
    .filter_map(|l| l.split('\t').next())
    .filter(|r| !r.ends_with("/HEAD"))
    .take(300)
    .map(|r| Item { label: r.to_string(), detail: "branch".into(), kind: "ref" })
    .collect()
}

fn git_changed(cwd: &Path) -> Vec<Item> {
    quick("git", &["status", "--porcelain", "--untracked-files=all"], cwd)
        .lines()
        .filter(|l| l.len() > 3)
        .map(|l| {
            let p = l[3..].rsplit(" -> ").next().unwrap_or(&l[3..]).trim_matches('"');
            Item { label: escape_path(p), detail: format!("changed ({})", l[..2].trim()), kind: "file" }
        })
        .take(300)
        .collect()
}

pub fn complete(line: &str, cwd: &Path) -> Completion {
    let (words, token) = tokenize(line);
    let mut out: Vec<Item> = Vec::new();
    let tok_opt = token.starts_with('-');
    if words.is_empty() {
        if token.contains('/') || token.contains('\\') || token.starts_with('.') || token.starts_with('~') {
            out = paths(cwd, &token, false);
        } else if !token.is_empty() {
            out.extend(BUILTINS.iter().filter(|b| b.starts_with(token.as_str())).map(|b| Item {
                label: b.to_string(),
                detail: "builtin".into(),
                kind: "builtin",
            }));
            out.extend(path_executables().iter().filter(|e| e.starts_with(token.as_str())).take(300).map(|e| Item {
                label: e.clone(),
                detail: String::new(),
                kind: "command",
            }));
        }
    } else {
        let cmd = Path::new(&words[0]).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        let n = words.len();
        match cmd.as_str() {
            "git" if n == 1 => out = items(GIT, "subcommand"),
            "git" => {
                let sub = words[1].as_str();
                if (tok_opt || sub == "stash" && n == 2 || sub == "reset" && n == 2)
                    && let Some((_, opts)) = GIT_OPTS.iter().find(|(s, _)| *s == sub)
                {
                    out = items(opts, "option");
                }
                if !tok_opt {
                    if GIT_REF_SUBS.contains(&sub) {
                        out.extend(git_refs(cwd));
                    }
                    if GIT_FILE_SUBS.contains(&sub) {
                        out.extend(git_changed(cwd));
                        out.extend(paths(cwd, &token, false));
                    }
                }
            }
            "npm" | "pnpm" | "yarn" | "bun" => {
                if n == 1 {
                    out = items(NODE_SUBS, "subcommand");
                    if cmd != "npm" {
                        out.extend(npm_scripts(cwd));
                    }
                } else if words[1] == "run" || words[1] == "run-script" {
                    out = npm_scripts(cwd);
                } else {
                    out = paths(cwd, &token, false);
                }
            }
            "cargo" if n == 1 => out = items(CARGO_SUBS, "subcommand"),
            "docker" if n == 1 => out = items(DOCKER_SUBS, "subcommand"),
            "docker" if words[1] == "compose" && n == 2 => out = items(COMPOSE_SUBS, "subcommand"),
            "docker"
                if matches!(words[1].as_str(), "exec" | "logs" | "stop" | "start" | "restart" | "rm" | "inspect") =>
            {
                out = quick("docker", &["ps", "-a", "--format", "{{.Names}}\t{{.Status}}"], cwd)
                    .lines()
                    .filter_map(|l| l.split_once('\t'))
                    .map(|(n, s)| Item { label: n.to_string(), detail: s.to_string(), kind: "container" })
                    .collect();
            }
            "go" if n == 1 => out = items(GO_SUBS, "subcommand"),
            "go" if words[1] == "mod" && n == 2 => out = items(GO_MOD, "subcommand"),
            "kubectl" if n == 1 => out = items(KUBECTL_SUBS, "subcommand"),
            "kubectl" if n == 2 && matches!(words[1].as_str(), "get" | "describe" | "delete" | "edit") => {
                out = items(K8S_RES, "resource")
            }
            "python" | "python3" | "py" if words.last().is_some_and(|w| w == "-m") => out = items(PY_MODULES, "module"),
            "make" => out = make_targets(cwd),
            "ssh" | "scp" | "sftp" | "mosh" => {
                out = ssh_hosts();
                if cmd == "scp" {
                    out.extend(paths(cwd, &token, false));
                }
            }
            "cd" | "pushd" | "rmdir" => out = paths(cwd, &token, true),
            _ => out = paths(cwd, &token, false),
        }
        if !token.is_empty() {
            let t = token.clone();
            out.retain(|i| {
                i.label.starts_with(&t)
                    || i.kind == "file"
                    || i.kind == "dir"
                    || i.label.to_lowercase().starts_with(&t.to_lowercase())
            });
        }
    }
    let mut seen = std::collections::HashSet::new();
    out.retain(|i| seen.insert(i.label.clone()));
    out.truncate(300);
    Completion { token, items: out }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokenizes_and_completes() {
        assert_eq!(
            tokenize("git commit -m \"a b\" --am"),
            (vec!["git".into(), "commit".into(), "-m".into(), "a b".into()], "--am".into())
        );
        assert_eq!(tokenize("ls && cd sr").0, vec!["cd".to_string()]);
        let d = std::env::temp_dir().join(format!("cascade-ide-term-{}", std::process::id()));
        std::fs::create_dir_all(d.join("src/deep")).unwrap();
        std::fs::write(d.join("src/main file.rs"), "").unwrap();
        std::fs::write(d.join("package.json"), r#"{"scripts":{"dev":"vite","test":"vitest"}}"#).unwrap();
        std::fs::write(d.join("Makefile"), "all: build\nbuild:\n\tcc x.c\n%.o: %.c\n").unwrap();
        let c = complete("cd sr", &d);
        assert_eq!(c.token, "sr");
        assert_eq!(c.items[0].label, "src/");
        let c = complete("cat src/ma", &d);
        assert_eq!(c.items[0].label, if cfg!(windows) { "src/\"main file.rs\"" } else { "src/main\\ file.rs" });
        let c = complete("npm run ", &d);
        assert_eq!(c.items.iter().map(|i| i.label.as_str()).collect::<Vec<_>>(), vec!["dev", "test"]);
        let c = complete("git che", &d);
        assert!(c.items.iter().any(|i| i.label == "checkout") && c.items.iter().all(|i| i.label.starts_with("che")));
        let c = complete("git commit --a", &d);
        assert!(c.items.iter().any(|i| i.label == "--amend"));
        let c = complete("make ", &d);
        assert_eq!(c.items.iter().map(|i| i.label.as_str()).collect::<Vec<_>>(), vec!["all", "build"]);
        std::fs::remove_dir_all(&d).ok();
        assert!(!shells().is_empty() || cfg!(windows));
    }

    #[test]
    fn launches_with_integration() {
        if cfg!(windows) || which("bash").is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("cascade-ide-cfg-{}", std::process::id()));
        unsafe { std::env::set_var("CASCADE_IDE_CONFIG_DIR", &dir) };
        let l = launch("bash", &[], true).unwrap();
        assert!(l.integration && l.args[0] == "--rcfile");
        let (tx, rx) = std::sync::mpsc::channel();
        let mut pty = crate::pty::Pty::open(
            Path::new("/tmp"),
            100,
            30,
            Some(l.program.clone()),
            &l.args,
            &l.env,
            move |s| {
                let _ = tx.send(s);
            },
            || {},
        )
        .unwrap();
        pty.write("echo hi-$((1+1)); false\n").unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let mut all = String::new();
        while std::time::Instant::now() < deadline && !(all.contains("133;D;1") && all.contains("hi-2")) {
            if let Ok(s) = rx.recv_timeout(Duration::from_millis(100)) {
                all.push_str(&s);
            }
        }
        pty.kill();
        std::fs::remove_dir_all(&dir).ok();
        assert!(
            all.contains("\x1b]133;A")
                && all.contains("\x1b]133;B")
                && all.contains("\x1b]133;C")
                && all.contains("133;D;1")
                && all.contains("\x1b]7;file://"),
            "{all:?}"
        );
    }
}
