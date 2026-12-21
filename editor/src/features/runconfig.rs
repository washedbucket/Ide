//! Run configurations: named commands with arguments and environments, saved with the project.

use super::toolsets::quote;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Config {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub command: String,
    pub program: String,
    pub args: Vec<String>,
    pub vm_options: String,
    pub cwd: String,
    pub env: BTreeMap<String, String>,
    pub env_file: String,
    pub before: Vec<String>,
    pub configs: Vec<String>,
    pub image: String,
    pub ports: Vec<String>,
    pub service: String,
    pub url: String,
    pub port: Option<u16>,
    pub target: String,
}

pub fn file(root: &Path) -> PathBuf {
    root.join(".cascade-ide").join("run.json")
}

pub const TEMPLATE: &str = r#"{
  "configurations": [
    {
      "name": "Run app",
      "type": "command",
      "command": "npm start",
      "cwd": ".",
      "env": { "PORT": "3000" },
      "env_file": ".env",
      "before": ["build"]
    }
  ]
}
"#;

pub fn load(root: &Path) -> Result<Vec<Config>, String> {
    let p = file(root);
    let Ok(text) = std::fs::read_to_string(&p) else { return Ok(Vec::new()) };
    let v: serde_json::Value =
        serde_json::from_str(&strip_comments(&text)).map_err(|e| format!("{}: {e}", p.display()))?;
    let list = v.get("configurations").cloned().unwrap_or(serde_json::Value::Array(Vec::new()));
    serde_json::from_value(list).map_err(|e| format!("{}: {e}", p.display()))
}

fn strip_comments(s: &str) -> String {
    s.lines().filter(|l| !l.trim_start().starts_with("//")).collect::<Vec<_>>().join("\n")
}

pub fn save(root: &Path, configs: &[Config]) -> Result<(), String> {
    let p = file(root);
    std::fs::create_dir_all(p.parent().unwrap_or(root)).map_err(|e| e.to_string())?;
    let v = serde_json::json!({ "configurations": configs });
    std::fs::write(&p, serde_json::to_string_pretty(&v).unwrap_or_default() + "\n").map_err(|e| e.to_string())
}

pub fn parse_env_file(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|l| {
            let l = l.trim();
            if l.is_empty() || l.starts_with('#') {
                return None;
            }
            let l = l.strip_prefix("export ").unwrap_or(l);
            let (k, v) = l.split_once('=')?;
            let k = k.trim();
            if k.is_empty() || !k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                return None;
            }
            let v = v.trim();
            let v = if (v.starts_with('"') && v.ends_with('"') || v.starts_with('\'') && v.ends_with('\''))
                && v.len() >= 2
            {
                let inner = &v[1..v.len() - 1];
                if v.starts_with('"') { inner.replace("\\n", "\n").replace("\\\"", "\"") } else { inner.to_string() }
            } else {
                v.split(" #").next().unwrap_or(v).trim().to_string()
            };
            Some((k.to_string(), v))
        })
        .collect()
}

fn inside(root: &Path, rel: &str) -> Result<PathBuf, String> {
    let p = if Path::new(rel).is_absolute() { PathBuf::from(rel) } else { root.join(rel) };
    let canon = p.canonicalize().map_err(|e| format!("{rel}: {e}"))?;
    let r = root.canonicalize().map_err(|e| e.to_string())?;
    if !canon.starts_with(&r) {
        return Err(format!("{rel} is outside the project"));
    }
    Ok(canon)
}

pub struct Plan {
    pub command: String,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
    pub open_url: Option<String>,
    pub parallel: Vec<String>,
}

fn args_text(args: &[String]) -> String {
    args.iter().map(|a| format!(" {}", quote(a))).collect()
}

pub fn plan(
    root: &Path,
    all: &[Config],
    name: &str,
    builtin: &dyn Fn(&str) -> Option<String>,
    depth: usize,
) -> Result<Plan, String> {
    if depth > 8 {
        return Err("run configurations refer to each other in a loop".into());
    }
    let c = all.iter().find(|c| c.name == name).ok_or_else(|| format!("no run configuration named `{name}`"))?;
    let cwd = if c.cwd.is_empty() { root.canonicalize().unwrap_or(root.to_path_buf()) } else { inside(root, &c.cwd)? };
    let mut env: Vec<(String, String)> = Vec::new();
    if !c.env_file.is_empty() {
        for f in c.env_file.split(',').map(str::trim).filter(|f| !f.is_empty()) {
            let p = inside(root, f)?;
            env.extend(parse_env_file(&std::fs::read_to_string(&p).map_err(|e| format!("{f}: {e}"))?));
        }
    }
    env.extend(c.env.iter().map(|(k, v)| (k.clone(), v.clone())));
    let mut before = Vec::new();
    for b in &c.before {
        if all.iter().any(|x| &x.name == b) {
            before.push(plan(root, all, b, builtin, depth + 1)?.command);
        } else if let Some(cmd) = builtin(b) {
            before.push(cmd);
        } else {
            return Err(format!("unknown before-launch task `{b}` in `{name}`"));
        }
    }
    let mut open_url = None;
    let mut parallel = Vec::new();
    let main = match c.kind.as_str() {
        "" | "command" | "shell" => {
            if c.command.is_empty() {
                return Err(format!("`{name}` has no command"));
            }
            format!("{}{}", c.command, args_text(&c.args))
        }
        "script" | "application" => {
            let prog = if c.program.is_empty() { &c.command } else { &c.program };
            if prog.is_empty() {
                return Err(format!("`{name}` has no program"));
            }
            let ext = Path::new(prog).extension().and_then(|e| e.to_str()).unwrap_or("");
            let runner = match ext {
                "py" => "python".to_string(),
                "js" | "mjs" | "cjs" => "node".into(),
                "ts" => "npx tsx".into(),
                "rb" => "ruby".into(),
                "sh" => "bash".into(),
                "ps1" => "pwsh -File".into(),
                "php" => "php".into(),
                "lua" => "lua".into(),
                "pl" => "perl".into(),
                "jar" => format!("java {} -jar", c.vm_options),
                "go" => "go run".into(),
                _ => String::new(),
            };
            let vm =
                if !c.vm_options.is_empty() && ext != "jar" { format!(" {}", c.vm_options) } else { String::new() };
            format!(
                "{}{}{}{}",
                if runner.is_empty() { String::new() } else { format!("{runner} ") },
                vm.trim_start(),
                if vm.is_empty() { quote(prog) } else { format!(" {}", quote(prog)) },
                args_text(&c.args)
            )
            .trim()
            .to_string()
        }
        "java" => format!("java {} {}{}", c.vm_options, quote(&c.program), args_text(&c.args)),
        "docker" => {
            let mut s = String::from("docker run --rm -it");
            for p in &c.ports {
                s.push_str(&format!(" -p {}", quote(p)));
            }
            for (k, _) in &env {
                s.push_str(&format!(" -e {}", quote(k)));
            }
            if c.image.is_empty() {
                return Err(format!("`{name}` has no image"));
            }
            format!("{s} {}{}", quote(&c.image), args_text(&c.args))
        }
        "compose" => format!(
            "docker compose up{}",
            if c.service.is_empty() { String::new() } else { format!(" {}", quote(&c.service)) }
        ),
        "browser" => {
            open_url = Some(if c.url.is_empty() {
                format!("http://localhost:{}", c.port.unwrap_or(3000))
            } else {
                c.url.clone()
            });
            if c.command.is_empty() { String::from("true") } else { c.command.clone() }
        }
        "test" => builtin(&format!("test:{}", c.target)).ok_or("no test runner")?,
        "compound" => {
            for n in &c.configs {
                plan(root, all, n, builtin, depth + 1)?;
                parallel.push(n.clone());
            }
            String::from("true")
        }
        other => return Err(format!("unknown configuration type `{other}`")),
    };
    if let Some(p) = c.port {
        env.push(("PORT".into(), p.to_string()));
    }
    let command = if before.is_empty() { main } else { format!("{} && {main}", before.join(" && ")) };
    Ok(Plan { command, cwd, env, open_url, parallel })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plans_configurations() {
        let root = std::env::temp_dir().join(format!("cascade-ide-run-{}", std::process::id()));
        std::fs::create_dir_all(root.join("app")).unwrap();
        std::fs::write(root.join(".env"), "# c\nexport A=1\nB=\"two words\"\nC=x # note\n").unwrap();
        let cfgs: Vec<Config> = serde_json::from_str(r#"[
            {"name": "api", "type": "script", "program": "app/main.py", "args": ["--port", "8 0"], "env_file": ".env", "env": {"D": "4"}, "before": ["build", "gen"], "cwd": "app"},
            {"name": "gen", "command": "make gen"},
            {"name": "both", "type": "compound", "configs": ["api", "gen"]},
            {"name": "web", "type": "browser", "port": 5173},
            {"name": "bad", "cwd": "../.."}
        ]"#).unwrap();
        let builtin = |n: &str| (n == "build").then(|| "cargo build".to_string());
        let p = plan(&root, &cfgs, "api", &builtin, 0).unwrap();
        assert_eq!(p.command.replace('"', "'"), "cargo build && make gen && python app/main.py --port '8 0'");
        assert!(p.cwd.ends_with("app"));
        assert_eq!(
            p.env,
            vec![
                ("A".into(), "1".into()),
                ("B".into(), "two words".into()),
                ("C".into(), "x".into()),
                ("D".into(), "4".into())
            ]
        );
        assert_eq!(plan(&root, &cfgs, "both", &builtin, 0).unwrap().parallel, vec!["api", "gen"]);
        assert_eq!(plan(&root, &cfgs, "web", &builtin, 0).unwrap().open_url.as_deref(), Some("http://localhost:5173"));
        assert!(plan(&root, &cfgs, "bad", &builtin, 0).is_err());
        std::fs::remove_dir_all(&root).ok();
    }
}
