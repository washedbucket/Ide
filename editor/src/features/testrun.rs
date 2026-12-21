//! Test discovery and runs for the common frameworks of each language, with results mapped back to the tests.

use super::toolsets::quote;
use crate::lang::Language;
use crate::lang::lexer::{Tok, lex};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct TestItem {
    pub name: String,
    pub qualified: String,
    pub line: usize,
    pub suite: bool,
}

fn js_like(id: &str) -> bool {
    matches!(id, "javascript" | "javascriptreact" | "typescript" | "typescriptreact")
}

fn unquote(s: &str) -> String {
    let s = s.trim();
    let inner = s.strip_prefix(['"', '\'', '`']).and_then(|x| x.strip_suffix(['"', '\'', '`'])).unwrap_or(s);
    inner.replace("\\'", "'").replace("\\\"", "\"")
}

pub fn discover(lang: &Language, path: &str, text: &str) -> Vec<TestItem> {
    match lang.id.as_str() {
        "python" => discover_python(path, text),
        "go" if path.ends_with("_test.go") => discover_brace(lang, text),
        "go" => Vec::new(),
        "rust" | "java" | "kotlin" | "csharp" => discover_brace(lang, text),
        id if js_like(id) => discover_brace(lang, text),
        _ => Vec::new(),
    }
}

fn discover_python(path: &str, text: &str) -> Vec<TestItem> {
    let file = Path::new(path).file_name().and_then(|f| f.to_str()).unwrap_or("");
    let test_file = file.starts_with("test_") || file.ends_with("_test.py") || file == "tests.py";
    let mut out = Vec::new();
    let mut classes: Vec<(usize, String, bool)> = Vec::new();
    for (i, raw) in text.lines().enumerate() {
        let t = raw.trim_start();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let indent = raw.len() - t.len();
        while classes.last().is_some_and(|(ind, _, _)| indent <= *ind) {
            classes.pop();
        }
        if let Some(rest) = t.strip_prefix("class ") {
            let name: String = rest.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
            let is_test = name.starts_with("Test") || rest.contains("TestCase");
            let outer_ok = classes.iter().all(|(_, _, t)| *t);
            if is_test && outer_ok && !name.is_empty() {
                let q =
                    classes.iter().map(|(_, n, _)| n.as_str()).chain([name.as_str()]).collect::<Vec<_>>().join("::");
                out.push(TestItem { name: name.clone(), qualified: q, line: i + 1, suite: true });
            }
            classes.push((indent, name, is_test && outer_ok));
            continue;
        }
        let def = t.strip_prefix("async def ").or_else(|| t.strip_prefix("def "));
        if let Some(rest) = def {
            let name: String = rest.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
            if !name.starts_with("test") {
                continue;
            }
            let in_test_class = classes.last().is_some_and(|(_, _, t)| *t) && classes.iter().all(|(_, _, t)| *t);
            let top = classes.is_empty() && indent == 0;
            if in_test_class || (top && test_file) {
                let q =
                    classes.iter().map(|(_, n, _)| n.as_str()).chain([name.as_str()]).collect::<Vec<_>>().join("::");
                out.push(TestItem { name, qualified: q, line: i + 1, suite: false });
            }
        }
    }
    out
}

struct Scope {
    name: String,
    depth: usize,
    line: usize,
    index: Option<usize>,
    tests: usize,
}

fn discover_brace(lang: &Language, text: &str) -> Vec<TestItem> {
    let id = lang.id.as_str();
    let toks: Vec<_> = lex(lang, text).tokens.into_iter().filter(|t| t.is_significant()).collect();
    let tx = |i: usize| toks.get(i).map(|t| t.text(text)).unwrap_or("");
    let mut out: Vec<TestItem> = Vec::new();
    let mut scopes: Vec<Scope> = Vec::new();
    let mut depth = 0usize;
    let mut pending_scope: Option<(String, usize)> = None;
    let mut pending_test = false;
    let mut prefix = String::new();
    let sep = if js_like(id) {
        " "
    } else if id == "rust" || id == "python" {
        "::"
    } else {
        "."
    };
    let qualify = |scopes: &[Scope], prefix: &str, name: &str| -> String {
        let mut parts: Vec<&str> = Vec::new();
        if !prefix.is_empty() {
            parts.push(prefix);
        }
        parts.extend(scopes.iter().map(|s| s.name.as_str()));
        parts.push(name);
        parts.join(sep)
    };
    let mut i = 0;
    while i < toks.len() {
        let t = tx(i);
        let line = toks[i].line as usize;
        match t {
            "{" => {
                depth += 1;
                if let Some((name, l)) = pending_scope.take() {
                    scopes.push(Scope { name, depth, line: l, index: None, tests: 0 });
                }
                i += 1;
                continue;
            }
            "}" => {
                if let Some(s) = scopes.pop_if(|s| s.depth == depth) {
                    if s.tests > 0 && s.index.is_none() {
                        let q = qualify(&scopes, &prefix, &s.name);
                        out.push(TestItem { name: s.name, qualified: q, line: s.line, suite: true });
                    }
                    if let Some(p) = scopes.last_mut() {
                        p.tests += s.tests;
                    }
                }
                depth = depth.saturating_sub(1);
                i += 1;
                continue;
            }
            ";" if pending_scope.is_some() && id != "rust" => {}
            ";" => pending_scope = None,
            _ => {}
        }
        match id {
            "rust" => {
                if t == "#" && tx(i + 1) == "[" {
                    let mut j = i + 2;
                    let mut words = Vec::new();
                    while j < toks.len() && tx(j) != "]" {
                        words.push(tx(j));
                        j += 1;
                    }
                    if words.iter().any(|w| matches!(*w, "test" | "rstest" | "test_case" | "quickcheck"))
                        && words.first() != Some(&"cfg")
                    {
                        pending_test = true;
                    }
                    i = j + 1;
                    continue;
                }
                if t == "mod" && toks.get(i + 1).is_some_and(|x| x.kind == Tok::Ident) && tx(i + 2) == "{" {
                    pending_scope = Some((tx(i + 1).to_string(), line));
                } else if t == "fn" && pending_test {
                    pending_test = false;
                    let name = tx(i + 1).to_string();
                    let q = qualify(&scopes, &prefix, &name);
                    out.push(TestItem { name, qualified: q, line, suite: false });
                    if let Some(s) = scopes.last_mut() {
                        s.tests += 1;
                    }
                }
            }
            "go" => {
                if t == "func" && toks.get(i + 1).is_some_and(|x| x.kind == Tok::Ident) && tx(i + 2) == "(" {
                    let name = tx(i + 1);
                    let rest = ["Test", "Benchmark", "Example", "Fuzz"].iter().find_map(|p| name.strip_prefix(p));
                    if rest.is_some_and(|r| r.is_empty() || !r.starts_with(|c: char| c.is_lowercase())) {
                        out.push(TestItem { name: name.to_string(), qualified: name.to_string(), line, suite: false });
                    }
                }
            }
            "java" | "kotlin" | "csharp" => {
                if t == "package" || t == "namespace" {
                    let mut j = i + 1;
                    let mut p = String::new();
                    while j < toks.len() && !matches!(tx(j), ";" | "{") && toks[j].line == toks[i].line {
                        p.push_str(tx(j));
                        j += 1;
                    }
                    if tx(j) == "{" {
                        pending_scope = None;
                    }
                    prefix = p;
                    i = j;
                    continue;
                }
                let annotation = if t == "@" { Some(tx(i + 1)) } else { t.strip_prefix('@') };
                let skip = if t == "@" { 2 } else { 1 };
                let is_attr = annotation.is_some_and(|a| {
                    matches!(a, "Test" | "ParameterizedTest" | "RepeatedTest" | "TestFactory" | "TestTemplate")
                }) || (t == "["
                    && matches!(tx(i + 1), "Test" | "TestMethod" | "Fact" | "Theory" | "TestCase" | "DataTestMethod"));
                if is_attr {
                    pending_test = true;
                    i += if t == "[" { 2 } else { skip };
                    continue;
                }
                if pending_test && (annotation.is_some() || t == "[") {
                    let mut j = if t == "[" { i } else { i + skip };
                    if matches!(tx(j), "(" | "[") {
                        let mut level = 0i32;
                        while j < toks.len() {
                            match tx(j) {
                                "(" | "[" | "{" => level += 1,
                                ")" | "]" | "}" => level -= 1,
                                _ => {}
                            }
                            j += 1;
                            if level == 0 {
                                break;
                            }
                        }
                    }
                    i = j;
                    continue;
                }
                if matches!(t, "class" | "object")
                    && toks.get(i + 1).is_some_and(|x| matches!(x.kind, Tok::Ident | Tok::Type))
                {
                    pending_scope = Some((tx(i + 1).to_string(), line));
                } else if pending_test && tx(i + 1) == "(" && (toks[i].kind == Tok::Ident || t.starts_with('`')) {
                    pending_test = false;
                    let name = t.trim_matches('`').to_string();
                    let q = qualify(&scopes, &prefix, &name);
                    out.push(TestItem { name, qualified: q, line, suite: false });
                    if let Some(s) = scopes.last_mut() {
                        s.tests += 1;
                    }
                } else if pending_test && t == "fun" && tx(i + 1).starts_with('`') {
                    pending_test = false;
                    let name = tx(i + 1).trim_matches('`').to_string();
                    let q = qualify(&scopes, &prefix, &name);
                    out.push(TestItem { name, qualified: q, line, suite: false });
                    if let Some(s) = scopes.last_mut() {
                        s.tests += 1;
                    }
                    i += 2;
                    continue;
                }
            }
            _ => {
                let callee = matches!(
                    t,
                    "describe"
                        | "it"
                        | "test"
                        | "suite"
                        | "context"
                        | "fdescribe"
                        | "fit"
                        | "xit"
                        | "xdescribe"
                        | "xtest"
                );
                if callee && toks[i].kind != Tok::Punct && (i == 0 || tx(i - 1) != ".") {
                    let mut j = i + 1;
                    while tx(j) == "." && matches!(tx(j + 1), "only" | "skip" | "concurrent" | "todo" | "failing") {
                        j += 2;
                    }
                    if tx(j) == "(" && toks.get(j + 1).is_some_and(|x| x.kind == Tok::Str) {
                        let name = unquote(tx(j + 1));
                        let suite = matches!(t, "describe" | "suite" | "context" | "fdescribe" | "xdescribe");
                        let q = qualify(&scopes, "", &name);
                        if suite {
                            out.push(TestItem { name: name.clone(), qualified: q, line, suite: true });
                            pending_scope = Some((name, line));
                            let idx = out.len() - 1;
                            let mut k = j + 2;
                            let mut paren = 1i32;
                            while k < toks.len() {
                                match tx(k) {
                                    "(" => paren += 1,
                                    ")" => {
                                        paren -= 1;
                                        if paren == 0 {
                                            break;
                                        }
                                    }
                                    "{" => break,
                                    _ => {}
                                }
                                k += 1;
                            }
                            i = k;
                            if tx(k) == "{" {
                                depth += 1;
                                let (n, l) = pending_scope.take().unwrap();
                                scopes.push(Scope { name: n, depth, line: l, index: Some(idx), tests: 0 });
                                i += 1;
                            } else {
                                pending_scope = None;
                            }
                            continue;
                        }
                        out.push(TestItem { name, qualified: q, line, suite: false });
                        if let Some(s) = scopes.last_mut() {
                            s.tests += 1;
                        }
                    }
                }
            }
        }
        i += 1;
    }
    out.sort_by_key(|t| (t.line, !t.suite));
    out
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Framework {
    Cargo,
    Pytest,
    Unittest,
    Go,
    Jest,
    Vitest,
    Maven,
    Gradle,
    Dotnet,
    Ctest,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct Target {
    pub file: Option<String>,
    pub name: Option<String>,
    #[serde(default)]
    pub suite: bool,
    #[serde(default)]
    pub names: Vec<String>,
    #[serde(default)]
    pub coverage: bool,
}

#[derive(Debug, Clone)]
pub struct Plan {
    pub framework: Framework,
    pub command: String,
    pub cwd: PathBuf,
    pub report: Option<PathBuf>,
    pub started: SystemTime,
    pub label: String,
    pub coverage: Option<PathBuf>,
}

fn find_up(from: &Path, root: &Path, markers: &[&str]) -> Option<PathBuf> {
    let mut d = if from.is_dir() { Some(from) } else { from.parent() };
    while let Some(dir) = d {
        if markers.iter().any(|m| {
            if let Some(ext) = m.strip_prefix("*.") {
                std::fs::read_dir(dir)
                    .map(|r| r.flatten().any(|e| e.path().extension().is_some_and(|x| x == ext)))
                    .unwrap_or(false)
            } else {
                dir.join(m).exists()
            }
        }) {
            return Some(dir.to_path_buf());
        }
        if dir == root {
            break;
        }
        d = dir.parent();
    }
    None
}

fn package_json_has(dir: &Path, dep: &str) -> bool {
    std::fs::read_to_string(dir.join("package.json")).map(|s| s.contains(&format!("\"{dep}\""))).unwrap_or(false)
}

fn python_framework(dir: &Path) -> Framework {
    for f in [
        "pytest.ini",
        "conftest.py",
        "tox.ini",
        "setup.cfg",
        "pyproject.toml",
        "requirements.txt",
        "requirements-dev.txt",
    ] {
        if let Ok(s) = std::fs::read_to_string(dir.join(f))
            && s.contains("pytest")
        {
            return Framework::Pytest;
        }
    }
    if crate::which::which("pytest").is_ok() { Framework::Pytest } else { Framework::Unittest }
}

fn detect(root: &Path, file: Option<&Path>) -> Result<(Framework, PathBuf), String> {
    let from = file.unwrap_or(root);
    let ext = file.and_then(|f| f.extension()).and_then(|e| e.to_str()).unwrap_or("");
    let by = |markers: &[&str], fw: Framework| find_up(from, root, markers).map(|d| (fw, d));
    let hit = match ext {
        "rs" => by(&["Cargo.toml"], Framework::Cargo),
        "go" => by(&["go.mod"], Framework::Go),
        "py" => Some(
            find_up(from, root, &["pyproject.toml", "setup.py", "setup.cfg", "pytest.ini", "tox.ini"])
                .unwrap_or_else(|| root.to_path_buf()),
        )
        .map(|d| (python_framework(&d), d)),
        "js" | "jsx" | "ts" | "tsx" | "mjs" | "cjs" | "mts" | "cts" => find_up(from, root, &["package.json"])
            .map(|d| (if package_json_has(&d, "vitest") { Framework::Vitest } else { Framework::Jest }, d)),
        "java" | "kt" | "kts" | "scala" | "groovy" => {
            by(&["pom.xml"], Framework::Maven).or_else(|| by(&["build.gradle", "build.gradle.kts"], Framework::Gradle))
        }
        "cs" | "fs" | "vb" => by(&["*.csproj", "*.fsproj", "*.sln"], Framework::Dotnet),
        _ => None,
    };
    if let Some(h) = hit {
        return Ok(h);
    }
    if file.is_some() && !ext.is_empty() && !matches!(ext, "toml" | "json" | "xml" | "mod" | "gradle") {
        return Err(format!("no test framework found for .{ext} files"));
    }
    let r = root;
    let fw = if r.join("Cargo.toml").exists() {
        Framework::Cargo
    } else if r.join("go.mod").exists() {
        Framework::Go
    } else if r.join("pom.xml").exists() {
        Framework::Maven
    } else if r.join("build.gradle").exists() || r.join("build.gradle.kts").exists() {
        Framework::Gradle
    } else if r.join("package.json").exists() {
        if package_json_has(r, "vitest") { Framework::Vitest } else { Framework::Jest }
    } else if find_up(r, r, &["*.csproj", "*.sln", "*.fsproj"]).is_some() {
        Framework::Dotnet
    } else if r.join("CMakeLists.txt").exists() {
        Framework::Ctest
    } else if ["pyproject.toml", "setup.py", "requirements.txt", "pytest.ini"].iter().any(|f| r.join(f).exists()) {
        python_framework(r)
    } else {
        return Err("no test framework detected in this project".into());
    };
    Ok((fw, r.to_path_buf()))
}

fn python() -> &'static str {
    if crate::which::which("python").is_ok() || crate::which::which("python3").is_err() { "python" } else { "python3" }
}

static PYTHON: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

pub fn set_python(p: &str) {
    *PYTHON.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = p.to_string();
}

pub fn venv_python(dir: &Path) -> Option<String> {
    let chosen = PYTHON.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
    if !chosen.is_empty() && Path::new(&chosen).is_file() {
        return Some(chosen);
    }
    for v in [".venv", "venv", "env"] {
        let p = if cfg!(windows) {
            dir.join(v).join("Scripts").join("python.exe")
        } else {
            dir.join(v).join("bin").join("python")
        };
        if p.is_file() {
            return Some(p.to_string_lossy().into_owned());
        }
    }
    None
}

fn rel_slash(p: &Path, base: &Path) -> String {
    p.strip_prefix(base).unwrap_or(p).to_string_lossy().replace('\\', "/")
}

fn rust_module(file: &Path, crate_dir: &Path) -> (Option<String>, String) {
    let rel = rel_slash(file, crate_dir);
    if let Some(t) = rel.strip_prefix("tests/") {
        let stem = t.split('/').next().unwrap_or(t).trim_end_matches(".rs").to_string();
        return (Some(stem), String::new());
    }
    let inner = rel.strip_prefix("src/").unwrap_or(&rel).trim_end_matches(".rs");
    let parts: Vec<&str> = inner.split('/').filter(|p| !matches!(*p, "lib" | "main" | "mod")).collect();
    let parts = if parts.first() == Some(&"bin") { &parts[parts.len().min(2)..] } else { &parts[..] };
    (None, parts.join("::"))
}

fn regex_escape(s: &str) -> String {
    let mut o = String::new();
    for c in s.chars() {
        if "\\.+*?()|[]{}^$".contains(c) {
            o.push('\\');
        }
        o.push(c);
    }
    o
}

fn report_path(ext: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "cascade-ide-tests-{}-{}.{ext}",
        std::process::id(),
        SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0)
    ))
}

pub fn plan(root: &Path, target: &Target) -> Result<Plan, String> {
    let file = target.file.as_deref().map(Path::new);
    let (fw, cwd) = detect(root, file)?;
    let names: Vec<String> =
        if !target.names.is_empty() { target.names.clone() } else { target.name.iter().cloned().collect() };
    let mut report = None;
    let rel_file = file.map(|f| rel_slash(f, &cwd));
    let label_scope = match (&target.name, &rel_file) {
        (Some(n), _) if names.len() <= 1 => n.clone(),
        (_, _) if names.len() > 1 => format!("{} tests", names.len()),
        (None, Some(f)) => f.clone(),
        _ => "all tests".into(),
    };
    let command = match fw {
        Framework::Cargo => {
            let (test_bin, module) = file.map(|f| rust_module(f, &cwd)).unwrap_or((None, String::new()));
            let mut cmd = String::from("cargo test --no-fail-fast");
            if let Some(b) = &test_bin {
                cmd.push_str(&format!(" --test {}", quote(b)));
            }
            let join = |n: &str| if module.is_empty() { n.to_string() } else { format!("{module}::{n}") };
            match names.as_slice() {
                [] if !module.is_empty() => cmd.push_str(&format!(" -- {}::", quote(&module))),
                [] => {}
                [one] if !target.suite => cmd.push_str(&format!(" -- {} --exact", quote(&join(one)))),
                [one] => cmd.push_str(&format!(" -- {}::", quote(&join(one)))),
                many => {
                    cmd.push_str(" --");
                    for n in many {
                        cmd.push_str(&format!(" {}", quote(&join(n))));
                    }
                    cmd.push_str(" --exact");
                }
            }
            cmd
        }
        Framework::Pytest => {
            let runner = match venv_python(&cwd) {
                Some(py) => format!("{} -m pytest", quote(&py)),
                None if crate::which::which("pytest").is_ok() => "pytest".to_string(),
                None => format!("{} -m pytest", python()),
            };
            let mut cmd = format!("{runner} -v -rA --tb=short -p no:cacheprovider --color=no");
            match (&rel_file, names.as_slice()) {
                (Some(f), []) => cmd.push_str(&format!(" {}", quote(f))),
                (Some(f), many) => {
                    for n in many {
                        cmd.push_str(&format!(" {}", quote(&format!("{f}::{n}"))));
                    }
                }
                (None, many) => {
                    for n in many {
                        cmd.push_str(&format!(" {}", quote(n)));
                    }
                }
            }
            cmd
        }
        Framework::Unittest => {
            let module = rel_file.as_deref().map(|f| f.trim_end_matches(".py").replace('/', "."));
            let mut cmd = format!(
                "{} -m unittest -v",
                venv_python(&cwd).map(|p| quote(&p)).unwrap_or_else(|| python().to_string())
            );
            match (&module, names.as_slice()) {
                (Some(m), []) => cmd.push_str(&format!(" {}", quote(m))),
                (Some(m), many) => {
                    for n in many {
                        cmd.push_str(&format!(" {}", quote(&format!("{m}.{}", n.replace("::", ".")))));
                    }
                }
                (None, _) => cmd.push_str(" discover"),
            }
            cmd
        }
        Framework::Go => {
            let pkg = file
                .and_then(|f| f.parent())
                .map(|d| rel_slash(d, &cwd))
                .map(|d| if d.is_empty() { ".".to_string() } else { format!("./{d}") })
                .unwrap_or_else(|| "./...".into());
            let mut cmd = format!("go test -json {}", quote(&pkg));
            if !names.is_empty() {
                let pat = format!("^({})$", names.iter().map(|n| regex_escape(n)).collect::<Vec<_>>().join("|"));
                cmd.push_str(&format!(" -run {}", quote(&pat)));
            }
            cmd
        }
        Framework::Jest | Framework::Vitest => {
            let out = report_path("json");
            let mut cmd = if fw == Framework::Vitest {
                format!(
                    "npx vitest run --reporter=default --reporter=json --outputFile={}",
                    quote(&out.to_string_lossy())
                )
            } else {
                format!("npx jest --json --outputFile={}", quote(&out.to_string_lossy()))
            };
            report = Some(out);
            if let Some(f) = &rel_file {
                cmd.push_str(&format!(" {}", quote(f)));
            }
            if !names.is_empty() {
                let pat = format!(
                    "^({}){}",
                    names.iter().map(|n| regex_escape(n)).collect::<Vec<_>>().join("|"),
                    if target.suite { "" } else { "$" }
                );
                cmd.push_str(&format!(" -t {}", quote(&pat)));
            }
            cmd
        }
        Framework::Maven | Framework::Gradle => {
            let class = file.map(|f| f.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default());
            let filters: Vec<String> = if names.is_empty() {
                class.iter().cloned().collect()
            } else {
                names
                    .iter()
                    .map(|n| {
                        if target.suite {
                            n.clone()
                        } else {
                            match n.rsplit_once('.') {
                                Some((c, m)) if fw == Framework::Maven => format!("{c}#{m}"),
                                _ => n.clone(),
                            }
                        }
                    })
                    .collect()
            };
            if fw == Framework::Maven {
                let mut cmd = String::from("mvn -B test -DfailIfNoTests=false -Dsurefire.failIfNoSpecifiedTests=false");
                if !filters.is_empty() {
                    cmd.push_str(&format!(" -Dtest={}", quote(&filters.join(","))));
                }
                cmd
            } else {
                let gradle = if cwd.join(if cfg!(windows) { "gradlew.bat" } else { "gradlew" }).exists() {
                    if cfg!(windows) { "gradlew.bat".to_string() } else { "./gradlew".to_string() }
                } else {
                    "gradle".to_string()
                };
                let mut cmd = format!("{gradle} test --console=plain");
                for f in &filters {
                    cmd.push_str(&format!(" --tests {}", quote(f)));
                }
                cmd
            }
        }
        Framework::Dotnet => {
            let out = report_path("trx");
            let mut cmd =
                format!("dotnet test --logger {}", quote(&format!("trx;LogFileName={}", out.to_string_lossy())));
            report = Some(out);
            let filters: Vec<String> = if names.is_empty() {
                file.and_then(|f| f.file_stem())
                    .map(|s| format!("FullyQualifiedName~{}", s.to_string_lossy()))
                    .into_iter()
                    .collect()
            } else {
                names.iter().map(|n| format!("FullyQualifiedName~{n}")).collect()
            };
            if !filters.is_empty() {
                cmd.push_str(&format!(" --filter {}", quote(&filters.join("|"))));
            }
            cmd
        }
        Framework::Ctest => {
            let mut cmd = String::from("ctest --test-dir build --output-on-failure");
            if !names.is_empty() {
                cmd.push_str(&format!(
                    " -R {}",
                    quote(&format!("^({})$", names.iter().map(|n| regex_escape(n)).collect::<Vec<_>>().join("|")))
                ));
            }
            cmd
        }
    };
    let mut command = command;
    let mut coverage = None;
    if target.coverage {
        let lcov = report_path("lcov");
        let out = lcov.to_string_lossy().into_owned();
        command = match fw {
            Framework::Cargo => format!(
                "{} --lcov --output-path {}",
                command.replacen("cargo test", "cargo llvm-cov test", 1),
                quote(&out)
            ),
            Framework::Pytest => format!("{command} --cov --cov-report=lcov:{}", quote(&out)),
            Framework::Unittest => format!(
                "{0} -m coverage run -m {1} && {0} -m coverage lcov -o {2}",
                python(),
                command.split_once(" -m ").map(|x| x.1).unwrap_or("unittest"),
                quote(&out)
            ),
            Framework::Go => format!("{command} -coverprofile={}", quote(&out)),
            Framework::Jest => format!(
                "{command} --coverage --coverageReporters=lcov --coverageDirectory={}",
                quote(&format!("{out}.d"))
            ),
            Framework::Vitest => format!(
                "{command} --coverage.enabled --coverage.reporter=lcov --coverage.reportsDirectory={}",
                quote(&format!("{out}.d"))
            ),
            Framework::Dotnet => format!(
                "{command} --collect:\"XPlat Code Coverage\" --results-directory {}",
                quote(&format!("{out}.d"))
            ),
            Framework::Maven => format!("{command} jacoco:report"),
            Framework::Gradle => format!("{command} jacocoTestReport"),
            Framework::Ctest => command,
        };
        coverage = Some(lcov);
    }
    Ok(Plan {
        framework: fw,
        command,
        cwd,
        report,
        started: SystemTime::now(),
        label: format!("{} · {label_scope}", if target.coverage { "Coverage" } else { "Test" }),
        coverage,
    })
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Passed,
    Failed,
    Skipped,
}

#[derive(Debug, Clone, Serialize)]
pub struct Outcome {
    pub name: String,
    pub suite: String,
    pub status: Status,
    pub millis: Option<f64>,
    pub message: String,
    pub file: Option<String>,
    pub line: Option<usize>,
}

fn outcome(name: &str, suite: &str, status: Status) -> Outcome {
    Outcome {
        name: name.to_string(),
        suite: suite.to_string(),
        status,
        millis: None,
        message: String::new(),
        file: None,
        line: None,
    }
}

fn location_in(msg: &str) -> Option<(String, usize)> {
    let re =
        regex::Regex::new(r"(?m)((?:[A-Za-z]:)?[\w./\\-]+\.(?:rs|py|go|js|jsx|ts|tsx|mjs|java|kt|cs)):(\d+)").ok()?;
    let c = re.captures(msg)?;
    Some((c[1].to_string(), c[2].parse().ok()?))
}

pub fn parse_cargo(out: &str) -> Vec<Outcome> {
    let mut res: Vec<Outcome> = Vec::new();
    let mut current_bin = String::new();
    for l in out.lines() {
        if let Some(r) = l.trim().strip_prefix("Running ") {
            current_bin = r.split_whitespace().next().unwrap_or("").to_string();
            continue;
        }
        let Some(rest) = l.strip_prefix("test ") else { continue };
        let Some((name, status)) = rest.rsplit_once(" ... ") else { continue };
        let status = match status.trim() {
            "ok" => Status::Passed,
            s if s.starts_with("FAILED") => Status::Failed,
            s if s.starts_with("ignored") => Status::Skipped,
            _ => continue,
        };
        let (suite, leaf) = name.rsplit_once("::").unwrap_or(("", name));
        let mut o = outcome(leaf, suite, status);
        if suite.is_empty() && !current_bin.is_empty() {
            o.suite = Path::new(&current_bin)
                .file_name()
                .map(|f| f.to_string_lossy().split('-').next().unwrap_or("").to_string())
                .unwrap_or_default();
        }
        res.push(o);
    }
    let mut i = 0;
    let lines: Vec<&str> = out.lines().collect();
    while i < lines.len() {
        if let Some(name) = lines[i].strip_prefix("---- ").and_then(|s| s.strip_suffix(" stdout ----")) {
            let mut msg = Vec::new();
            i += 1;
            while i < lines.len() && !lines[i].starts_with("---- ") && lines[i].trim() != "failures:" {
                msg.push(lines[i]);
                i += 1;
            }
            let text = msg.join("\n").trim().to_string();
            let (suite, leaf) = name.rsplit_once("::").unwrap_or(("", name));
            if let Some(o) = res.iter_mut().find(|o| o.name == leaf && (o.suite == suite || suite.is_empty())) {
                if let Some((f, l)) = location_in(&text) {
                    o.file = Some(f);
                    o.line = Some(l);
                }
                o.message = text;
            }
            continue;
        }
        i += 1;
    }
    res
}

pub fn parse_pytest(out: &str) -> Vec<Outcome> {
    let re = regex::Regex::new(r"^(\S+?::\S+)\s+(PASSED|FAILED|SKIPPED|ERROR|XFAIL|XPASS)").unwrap();
    let mut res: Vec<Outcome> = Vec::new();
    for l in out.lines() {
        if let Some(c) = re.captures(l) {
            let id = &c[1];
            if res.iter().any(|o| format!("{}::{}", o.suite, o.name) == id) {
                continue;
            }
            let status = match &c[2] {
                "PASSED" | "XFAIL" => Status::Passed,
                "SKIPPED" => Status::Skipped,
                _ => Status::Failed,
            };
            let (suite, name) = id.rsplit_once("::").unwrap();
            let mut o = outcome(name, suite, status);
            o.file = Some(suite.split("::").next().unwrap_or("").to_string());
            res.push(o);
        }
    }
    let summary = regex::Regex::new(r"^(FAILED|ERROR) (\S+?::\S+?)(?: - (.*))?$").unwrap();
    for l in out.lines() {
        if let Some(c) = summary.captures(l) {
            let id = &c[2];
            let msg = c.get(3).map(|m| m.as_str()).unwrap_or("").to_string();
            match res.iter_mut().find(|o| format!("{}::{}", o.suite, o.name) == id) {
                Some(o) => o.message = msg,
                None => {
                    let (suite, name) = id.rsplit_once("::").unwrap_or(("", id));
                    let mut o = outcome(name, suite, Status::Failed);
                    o.message = msg;
                    res.push(o);
                }
            }
        }
    }
    let lines: Vec<&str> = out.lines().collect();
    let header = regex::Regex::new(r"^_{3,} (\S.*?) _{3,}$").unwrap();
    let mut i = 0;
    while i < lines.len() {
        if let Some(c) = header.captures(lines[i]) {
            let title = c[1].replace('.', "::");
            let mut body = Vec::new();
            i += 1;
            while i < lines.len() && !header.is_match(lines[i]) && !lines[i].starts_with("====") {
                body.push(lines[i]);
                i += 1;
            }
            let text = body.join("\n");
            if let Some(o) = res
                .iter_mut()
                .filter(|o| o.status == Status::Failed)
                .find(|o| title.ends_with(&o.name) && (title == o.name || title.ends_with(&format!("::{}", o.name))))
            {
                let short = if o.message.is_empty() { String::new() } else { format!("{}\n\n", o.message) };
                o.message = format!("{short}{}", text.trim());
                let file = o.file.clone().unwrap_or_default();
                let loc = body.iter().rev().find_map(|l| {
                    l.strip_prefix(&format!("{file}:")).and_then(|r| r.split(':').next()).and_then(|n| n.parse().ok())
                });
                o.line = loc;
            }
            continue;
        }
        i += 1;
    }
    res
}

pub fn parse_unittest(out: &str) -> Vec<Outcome> {
    let re = regex::Regex::new(
        r"^(\w+) \(([\w.]+?)\)(?:\n.*?)? \.\.\. (ok|FAIL|ERROR|skipped.*|expected failure|unexpected success)$",
    )
    .unwrap();
    let mut res: Vec<Outcome> = Vec::new();
    for l in out.lines() {
        if let Some(c) = re.captures(l) {
            let status = match &c[3] {
                "ok" | "expected failure" => Status::Passed,
                s if s.starts_with("skipped") => Status::Skipped,
                _ => Status::Failed,
            };
            let suite = c[2].strip_suffix(&format!(".{}", &c[1])).unwrap_or(&c[2]).to_string();
            res.push(outcome(&c[1], &suite, status));
        }
    }
    let lines: Vec<&str> = out.lines().collect();
    let head = regex::Regex::new(r"^(?:FAIL|ERROR): (\w+) \(([\w.]+)\)").unwrap();
    let loc = regex::Regex::new(r#"File "([^"]+)", line (\d+)"#).unwrap();
    let mut i = 0;
    while i < lines.len() {
        if let Some(c) = head.captures(lines[i]) {
            let name = c[1].to_string();
            let mut body = Vec::new();
            i += 1;
            while i < lines.len() && !lines[i].starts_with("======") && !lines[i].starts_with("Ran ") {
                body.push(lines[i]);
                i += 1;
            }
            if let Some(o) = res.iter_mut().find(|o| o.name == name && o.status == Status::Failed) {
                let text = body.join("\n").trim_matches(|c| c == '-' || c == '\n').trim().to_string();
                if let Some(c) = loc.captures_iter(&text).last() {
                    o.file = Some(c[1].to_string());
                    o.line = c[2].parse().ok();
                }
                o.message = text;
            }
            continue;
        }
        i += 1;
    }
    res
}

pub fn parse_go(out: &str) -> Vec<Outcome> {
    let mut res: Vec<Outcome> = Vec::new();
    let mut output: std::collections::HashMap<(String, String), String> = std::collections::HashMap::new();
    for l in out.lines() {
        let Ok(v) = serde_json::from_str::<Value>(l) else { continue };
        let (Some(action), Some(test)) = (v["Action"].as_str(), v["Test"].as_str()) else { continue };
        let pkg = v["Package"].as_str().unwrap_or("").to_string();
        match action {
            "output" => output.entry((pkg, test.to_string())).or_default().push_str(v["Output"].as_str().unwrap_or("")),
            "pass" | "fail" | "skip" => {
                let status = match action {
                    "pass" => Status::Passed,
                    "fail" => Status::Failed,
                    _ => Status::Skipped,
                };
                let mut o = outcome(test, &pkg, status);
                o.millis = v["Elapsed"].as_f64().map(|s| s * 1000.0);
                let text: String = output
                    .remove(&(pkg, test.to_string()))
                    .unwrap_or_default()
                    .lines()
                    .filter(|l| !l.starts_with("=== ") && !l.trim_start().starts_with("--- "))
                    .collect::<Vec<_>>()
                    .join("\n");
                if status == Status::Failed
                    && let Some((f, l)) = location_in(&text)
                {
                    o.file = Some(f);
                    o.line = Some(l);
                }
                o.message = text.trim().to_string();
                res.push(o);
            }
            _ => {}
        }
    }
    res
}

pub fn parse_jest(report: &str) -> Vec<Outcome> {
    let Ok(v) = serde_json::from_str::<Value>(report) else { return Vec::new() };
    let mut res = Vec::new();
    for file in v["testResults"].as_array().into_iter().flatten() {
        let path = file["name"].as_str().or_else(|| file["testFilePath"].as_str()).unwrap_or("").to_string();
        let results = file["assertionResults"].as_array().or_else(|| file["testResults"].as_array());
        for a in results.into_iter().flatten() {
            let status = match a["status"].as_str().unwrap_or("") {
                "passed" => Status::Passed,
                "failed" => Status::Failed,
                _ => Status::Skipped,
            };
            let ancestors: Vec<&str> =
                a["ancestorTitles"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
            let name = a["title"].as_str().unwrap_or("").to_string();
            let mut o = outcome(&name, &ancestors.join(" "), status);
            o.millis = a["duration"].as_f64();
            o.message = a["failureMessages"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join("\n");
            o.file = Some(path.clone());
            o.line = a["location"]["line"].as_u64().map(|l| l as usize);
            if o.line.is_none() && status == Status::Failed {
                let base = Path::new(&path).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
                o.line = regex::Regex::new(&format!(r"{}:(\d+)", regex::escape(&base)))
                    .ok()
                    .and_then(|r| r.captures(&o.message))
                    .and_then(|c| c[1].parse().ok());
            }
            if a["failureMessages"].is_null()
                && file["message"].as_str().is_some_and(|m| !m.is_empty())
                && status == Status::Failed
            {
                o.message = file["message"].as_str().unwrap_or("").to_string();
            }
            res.push(o);
        }
        if results.is_none_or(|r| r.is_empty()) && file["status"].as_str() == Some("failed") {
            let mut o = outcome(
                Path::new(&path).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default().as_str(),
                "",
                Status::Failed,
            );
            o.message = file["message"].as_str().unwrap_or("test file failed to run").to_string();
            o.file = Some(path.clone());
            res.push(o);
        }
    }
    res
}

fn xml_attr(tag: &str, name: &str) -> Option<String> {
    let re = regex::Regex::new(&format!(r#"\b{name}\s*=\s*"([^"]*)""#)).ok()?;
    re.captures(tag).map(|c| xml_unescape(&c[1]))
}

fn xml_unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&#10;", "\n")
        .replace("&#13;", "")
        .replace("&amp;", "&")
}

pub fn parse_junit(xml: &str) -> Vec<Outcome> {
    let mut res = Vec::new();
    let re = regex::Regex::new(r"(?s)<testcase\b([^>]*?)(/>|>(.*?)</testcase>)").unwrap();
    let f = regex::Regex::new(r"(?s)<(?:failure|error)\b([^>]*?)(?:/>|>(.*?)</(?:failure|error)>)").unwrap();
    for c in re.captures_iter(xml) {
        let attrs = &c[1];
        let body = c.get(3).map(|m| m.as_str()).unwrap_or("");
        let name = xml_attr(attrs, "name").unwrap_or_default();
        let class = xml_attr(attrs, "classname").unwrap_or_default();
        let status = if body.contains("<failure") || body.contains("<error") {
            Status::Failed
        } else if body.contains("<skipped") {
            Status::Skipped
        } else {
            Status::Passed
        };
        let mut o = outcome(&name, &class, status);
        o.millis = xml_attr(attrs, "time").and_then(|t| t.parse::<f64>().ok()).map(|s| s * 1000.0);
        if status == Status::Failed
            && let Some(m) = f.captures(body)
        {
            let msg = xml_attr(&m[1], "message").unwrap_or_default();
            let detail = m
                .get(2)
                .map(|d| xml_unescape(d.as_str().trim().trim_start_matches("<![CDATA[").trim_end_matches("]]>")))
                .unwrap_or_default();
            o.message = if detail.contains(&msg) { detail } else { format!("{msg}\n{detail}").trim().to_string() };
            let simple = class.rsplit('.').next().unwrap_or(&class);
            o.line = regex::Regex::new(&format!(r"\({}\.\w+:(\d+)\)", regex::escape(simple)))
                .ok()
                .and_then(|r| r.captures(&o.message))
                .and_then(|c| c[1].parse().ok());
        }
        res.push(o);
    }
    res
}

pub fn parse_trx(xml: &str) -> Vec<Outcome> {
    let mut res = Vec::new();
    let line_re = regex::Regex::new(r"in (.+?):line (\d+)").unwrap();
    let re = regex::Regex::new(r"(?s)<UnitTestResult\b([^>]*?)(/>|>(.*?)</UnitTestResult>)").unwrap();
    for c in re.captures_iter(xml) {
        let attrs = &c[1];
        let body = c.get(3).map(|m| m.as_str()).unwrap_or("");
        let full = xml_attr(attrs, "testName").unwrap_or_default();
        let (suite, name) =
            full.rsplit_once('.').map(|(a, b)| (a.to_string(), b.to_string())).unwrap_or((String::new(), full.clone()));
        let status = match xml_attr(attrs, "outcome").as_deref() {
            Some("Passed") => Status::Passed,
            Some("Failed") | Some("Error") | Some("Timeout") | Some("Aborted") => Status::Failed,
            _ => Status::Skipped,
        };
        let mut o = outcome(&name, &suite, status);
        o.millis = xml_attr(attrs, "duration").and_then(|d| {
            let p: Vec<f64> = d.split(':').filter_map(|x| x.parse().ok()).collect();
            (p.len() == 3).then(|| (p[0] * 3600.0 + p[1] * 60.0 + p[2]) * 1000.0)
        });
        let grab = |tag: &str| {
            regex::Regex::new(&format!(r"(?s)<{tag}>(.*?)</{tag}>"))
                .ok()
                .and_then(|r| r.captures(body))
                .map(|c| xml_unescape(c[1].trim()))
        };
        o.message = [grab("Message"), grab("StackTrace")].into_iter().flatten().collect::<Vec<_>>().join("\n");
        if let Some(c) = line_re.captures(&o.message) {
            o.file = Some(c[1].to_string());
            o.line = c[2].parse().ok();
        }
        res.push(o);
    }
    res
}

pub fn parse_ctest(out: &str) -> Vec<Outcome> {
    let re = regex::Regex::new(
        r"Test\s+#\d+: (\S+) \.*\s*(\*\*\*)?(Passed|Failed|Not Run|Skipped|Exception|Timeout)?.*?([\d.]+) sec",
    )
    .unwrap();
    re.captures_iter(out)
        .map(|c| {
            let status = match c.get(3).map(|m| m.as_str()) {
                Some("Passed") => Status::Passed,
                Some("Skipped") | Some("Not Run") => Status::Skipped,
                _ => Status::Failed,
            };
            let mut o = outcome(&c[1], "", status);
            o.millis = c[4].parse::<f64>().ok().map(|s| s * 1000.0);
            o
        })
        .collect()
}

#[derive(Debug, Clone, Serialize)]
pub struct FileCoverage {
    pub path: String,
    pub covered: Vec<u32>,
    pub uncovered: Vec<u32>,
    pub percent: f32,
}

pub fn parse_lcov(text: &str, base: &Path) -> Vec<FileCoverage> {
    let mut out = Vec::new();
    let mut cur: Option<FileCoverage> = None;
    for l in text.lines() {
        if let Some(p) = l.strip_prefix("SF:") {
            let pb = Path::new(p);
            cur = Some(FileCoverage {
                path: if pb.is_absolute() { p.to_string() } else { base.join(pb).to_string_lossy().into_owned() },
                covered: Vec::new(),
                uncovered: Vec::new(),
                percent: 0.0,
            });
        } else if let Some(d) = l.strip_prefix("DA:") {
            let mut it = d.split(',');
            if let (Some(line), Some(hits), Some(c)) = (
                it.next().and_then(|x| x.parse::<u32>().ok()),
                it.next().and_then(|x| x.trim().parse::<f64>().ok()),
                cur.as_mut(),
            ) {
                if hits > 0.0 { c.covered.push(line) } else { c.uncovered.push(line) }
            }
        } else if l.trim() == "end_of_record"
            && let Some(mut c) = cur.take()
        {
            c.covered.sort_unstable();
            c.covered.dedup();
            c.uncovered.retain(|l| c.covered.binary_search(l).is_err());
            let total = c.covered.len() + c.uncovered.len();
            c.percent = if total == 0 { 100.0 } else { c.covered.len() as f32 * 100.0 / total as f32 };
            out.push(c);
        }
    }
    out
}

pub fn parse_go_cover(text: &str, root: &Path) -> Vec<FileCoverage> {
    let module = std::fs::read_to_string(root.join("go.mod"))
        .ok()
        .and_then(|t| t.lines().find_map(|l| l.strip_prefix("module ").map(|m| m.trim().to_string())))
        .unwrap_or_default();
    let mut files: std::collections::BTreeMap<
        String,
        (std::collections::BTreeSet<u32>, std::collections::BTreeSet<u32>),
    > = Default::default();
    for l in text.lines().skip(1) {
        let Some((loc, rest)) =
            l.rsplit_once(' ').and_then(|(a, count)| a.rsplit_once(' ').map(|(loc, _)| (loc, count)))
        else {
            continue;
        };
        let Some((file, range)) = loc.split_once(':') else { continue };
        let hits: u64 = rest.parse().unwrap_or(0);
        let Some((a, b)) = range.split_once(',') else { continue };
        let (Some(s), Some(e)) = (
            a.split('.').next().and_then(|x| x.parse::<u32>().ok()),
            b.split('.').next().and_then(|x| x.parse::<u32>().ok()),
        ) else {
            continue;
        };
        let path = root
            .join(file.strip_prefix(&module).unwrap_or(file).trim_start_matches('/'))
            .to_string_lossy()
            .into_owned();
        let entry = files.entry(path).or_default();
        for line in s..=e {
            if hits > 0 {
                entry.0.insert(line);
            } else {
                entry.1.insert(line);
            }
        }
    }
    files
        .into_iter()
        .map(|(path, (cov, unc))| {
            let uncovered: Vec<u32> = unc.difference(&cov).copied().collect();
            let covered: Vec<u32> = cov.into_iter().collect();
            let total = covered.len() + uncovered.len();
            FileCoverage {
                path,
                percent: if total == 0 { 100.0 } else { covered.len() as f32 * 100.0 / total as f32 },
                covered,
                uncovered,
            }
        })
        .collect()
}

pub fn coverage(plan: &Plan) -> Vec<FileCoverage> {
    let Some(p) = &plan.coverage else { return Vec::new() };
    let mut text = std::fs::read_to_string(p).unwrap_or_default();
    let dir = PathBuf::from(format!("{}.d", p.to_string_lossy()));
    if text.is_empty() {
        for e in crate::walkdir::WalkDir::new(&dir).max_depth(4).into_iter().flatten() {
            if e.file_name() == "lcov.info" {
                text = std::fs::read_to_string(e.path()).unwrap_or_default();
                break;
            }
            if e.file_name() == "coverage.cobertura.xml" {
                let x = std::fs::read_to_string(e.path()).unwrap_or_default();
                let _ = std::fs::remove_dir_all(&dir);
                return parse_cobertura(&x, &plan.cwd);
            }
        }
    }
    if text.is_empty() && matches!(plan.framework, Framework::Maven | Framework::Gradle) {
        for c in [
            plan.cwd.join("target/site/jacoco/jacoco.xml"),
            plan.cwd.join("build/reports/jacoco/test/jacocoTestReport.xml"),
        ] {
            if let Ok(x) = std::fs::read_to_string(&c) {
                return parse_jacoco(&x, &plan.cwd);
            }
        }
    }
    let _ = std::fs::remove_file(p);
    let _ = std::fs::remove_dir_all(&dir);
    if plan.framework == Framework::Go { parse_go_cover(&text, &plan.cwd) } else { parse_lcov(&text, &plan.cwd) }
}

fn parse_cobertura(xml: &str, root: &Path) -> Vec<FileCoverage> {
    let class_re = regex::Regex::new(r#"(?s)<class [^>]*filename="([^"]*)"[^>]*>(.*?)</class>"#).unwrap();
    let line_re = regex::Regex::new(r#"<line number="(\d+)" hits="(\d+)""#).unwrap();
    let mut files: std::collections::BTreeMap<
        String,
        (std::collections::BTreeSet<u32>, std::collections::BTreeSet<u32>),
    > = Default::default();
    for c in class_re.captures_iter(xml) {
        let p = Path::new(&c[1]);
        let path = if p.is_absolute() { c[1].to_string() } else { root.join(p).to_string_lossy().into_owned() };
        let e = files.entry(path).or_default();
        for l in line_re.captures_iter(&c[2]) {
            let n: u32 = l[1].parse().unwrap_or(0);
            if l[2].parse::<u64>().unwrap_or(0) > 0 {
                e.0.insert(n);
            } else {
                e.1.insert(n);
            }
        }
    }
    files
        .into_iter()
        .map(|(path, (cov, unc))| {
            let uncovered: Vec<u32> = unc.difference(&cov).copied().collect();
            let covered: Vec<u32> = cov.into_iter().collect();
            let total = covered.len() + uncovered.len();
            FileCoverage {
                path,
                percent: if total == 0 { 100.0 } else { covered.len() as f32 * 100.0 / total as f32 },
                covered,
                uncovered,
            }
        })
        .collect()
}

fn parse_jacoco(xml: &str, root: &Path) -> Vec<FileCoverage> {
    let pkg_re = regex::Regex::new(r#"(?s)<package name="([^"]*)">(.*?)</package>"#).unwrap();
    let file_re = regex::Regex::new(r#"(?s)<sourcefile name="([^"]*)">(.*?)</sourcefile>"#).unwrap();
    let line_re = regex::Regex::new(r#"<line nr="(\d+)" mi="(\d+)" ci="(\d+)""#).unwrap();
    let mut out = Vec::new();
    for p in pkg_re.captures_iter(xml) {
        for f in file_re.captures_iter(&p[2]) {
            let mut c = FileCoverage { path: String::new(), covered: Vec::new(), uncovered: Vec::new(), percent: 0.0 };
            for l in line_re.captures_iter(&f[2]) {
                let n: u32 = l[1].parse().unwrap_or(0);
                if l[3].parse::<u32>().unwrap_or(0) > 0 { c.covered.push(n) } else { c.uncovered.push(n) }
            }
            let rel = format!("{}/{}", &p[1], &f[1]);
            c.path = ["src/main/java", "src/main/kotlin", "src"]
                .iter()
                .map(|d| root.join(d).join(&rel))
                .find(|x| x.exists())
                .unwrap_or_else(|| root.join(&rel))
                .to_string_lossy()
                .into_owned();
            let total = c.covered.len() + c.uncovered.len();
            c.percent = if total == 0 { 100.0 } else { c.covered.len() as f32 * 100.0 / total as f32 };
            out.push(c);
        }
    }
    out
}

fn junit_reports(plan: &Plan) -> String {
    let dirs = match plan.framework {
        Framework::Maven => vec![plan.cwd.join("target/surefire-reports"), plan.cwd.join("target/failsafe-reports")],
        _ => vec![plan.cwd.join("build/test-results")],
    };
    let mut xml = String::new();
    for d in dirs {
        for e in crate::walkdir::WalkDir::new(d).max_depth(3).into_iter().flatten() {
            let p = e.path();
            if p.extension().is_some_and(|x| x == "xml")
                && e.metadata().ok().and_then(|m| m.modified().ok()).is_some_and(|m| m >= plan.started)
            {
                xml.push_str(&std::fs::read_to_string(p).unwrap_or_default());
            }
        }
    }
    xml
}

pub fn results(plan: &Plan, output: &str) -> Vec<Outcome> {
    let report = plan.report.as_ref().and_then(|p| std::fs::read_to_string(p).ok());
    if let Some(p) = &plan.report {
        let _ = std::fs::remove_file(p);
    }
    let mut res = match plan.framework {
        Framework::Cargo => parse_cargo(output),
        Framework::Pytest => parse_pytest(output),
        Framework::Unittest => parse_unittest(output),
        Framework::Go => parse_go(output),
        Framework::Jest | Framework::Vitest => report.map(|r| parse_jest(&r)).unwrap_or_default(),
        Framework::Maven | Framework::Gradle => parse_junit(&junit_reports(plan)),
        Framework::Dotnet => report.map(|r| parse_trx(&r)).unwrap_or_default(),
        Framework::Ctest => parse_ctest(output),
    };
    for o in &mut res {
        if let Some(f) = &o.file {
            let p = Path::new(f);
            if !p.is_absolute() {
                o.file = Some(plan.cwd.join(p).to_string_lossy().into_owned());
            }
        }
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lang::by_id;

    fn names(lang: &str, path: &str, src: &str) -> Vec<(String, usize, bool)> {
        discover(by_id(lang).unwrap(), path, src).into_iter().map(|t| (t.qualified, t.line, t.suite)).collect()
    }

    #[test]
    fn discovers_tests() {
        let rust = "fn a() {}\n#[cfg(test)]\nmod tests {\n    use super::*;\n    #[test]\n    fn one() { let x = \"}\"; }\n    #[tokio::test]\n    async fn two() {}\n    fn helper() {}\n}\n";
        assert_eq!(
            names("rust", "src/a.rs", rust),
            vec![("tests".into(), 3, true), ("tests::one".into(), 6, false), ("tests::two".into(), 8, false)]
        );
        let py = "import x\n\ndef test_a():\n    pass\n\nclass TestB:\n    def test_c(self):\n        pass\n    def helper(self):\n        pass\n\nclass Other:\n    def test_no(self): pass\n";
        assert_eq!(
            names("python", "tests/test_x.py", py),
            vec![("test_a".into(), 3, false), ("TestB".into(), 6, true), ("TestB::test_c".into(), 7, false)]
        );
        let go = "package x\n\nfunc TestAdd(t *testing.T) {}\nfunc Testhelper() {}\nfunc BenchmarkX(b *testing.B) {}\nfunc helper() {}\n";
        assert_eq!(names("go", "a_test.go", go), vec![("TestAdd".into(), 3, false), ("BenchmarkX".into(), 5, false)]);
        let js = "describe('math', () => {\n  it('adds', () => { expect(1).toBe(1); });\n  describe.skip(\"nested\", () => {\n    test(`deep`, async () => {});\n  });\n});\ntest('top', () => {});\nfoo.it('no', () => {});\n";
        assert_eq!(
            names("typescript", "a.test.ts", js),
            vec![
                ("math".into(), 1, true),
                ("math adds".into(), 2, false),
                ("math nested".into(), 3, true),
                ("math nested deep".into(), 4, false),
                ("top".into(), 7, false)
            ]
        );
        let java = "package com.acme;\n\nimport org.junit.jupiter.api.Test;\n\nclass CalcTest {\n    @Test\n    void adds() {}\n    @ParameterizedTest\n    @ValueSource(ints = {1})\n    public void many(int x) {}\n    void helper() {}\n}\n";
        assert_eq!(
            names("java", "CalcTest.java", java),
            vec![
                ("com.acme.CalcTest".into(), 5, true),
                ("com.acme.CalcTest.adds".into(), 7, false),
                ("com.acme.CalcTest.many".into(), 10, false)
            ]
        );
        let cs = "namespace Acme.Tests;\npublic class CalcTests {\n    [Fact]\n    public void Adds() {}\n    [Theory]\n    [InlineData(1)]\n    public async Task Many(int x) {}\n}\n";
        assert_eq!(
            names("csharp", "CalcTests.cs", cs),
            vec![
                ("Acme.Tests.CalcTests".into(), 2, true),
                ("Acme.Tests.CalcTests.Adds".into(), 4, false),
                ("Acme.Tests.CalcTests.Many".into(), 7, false)
            ]
        );
    }

    #[test]
    fn builds_commands() {
        let dir = std::env::temp_dir().join(format!("cascade-ide-testplan-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src/features")).unwrap();
        std::fs::create_dir_all(dir.join("tests")).unwrap();
        std::fs::write(dir.join("Cargo.toml"), "[package]").unwrap();
        let p = |file: &str, name: Option<&str>, suite: bool| {
            plan(
                &dir,
                &Target {
                    file: Some(dir.join(file).to_string_lossy().into_owned()),
                    name: name.map(str::to_string),
                    suite,
                    names: vec![],
                    coverage: false,
                },
            )
            .unwrap()
            .command
        };
        assert_eq!(
            p("src/features/http.rs", Some("tests::parses"), false),
            "cargo test --no-fail-fast -- features::http::tests::parses --exact"
        );
        assert_eq!(
            p("src/features/http.rs", Some("tests"), true),
            "cargo test --no-fail-fast -- features::http::tests::"
        );
        assert_eq!(p("src/features/http.rs", None, false), "cargo test --no-fail-fast -- features::http::");
        assert_eq!(p("tests/api.rs", Some("works"), false), "cargo test --no-fail-fast --test api -- works --exact");
        assert_eq!(p("src/main.rs", Some("tests::x"), false), "cargo test --no-fail-fast -- tests::x --exact");
        std::fs::remove_file(dir.join("Cargo.toml")).unwrap();
        std::fs::write(dir.join("go.mod"), "module x").unwrap();
        std::fs::create_dir_all(dir.join("pkg/calc")).unwrap();
        // The shell quotes with " on Windows and ' elsewhere.
        assert_eq!(
            p("pkg/calc/calc_test.go", Some("TestAdd"), false).replace('"', "'"),
            "go test -json ./pkg/calc -run '^(TestAdd)$'"
        );
        std::fs::write(dir.join("package.json"), "{\"devDependencies\":{\"vitest\":\"1\"}}").unwrap();
        let v = plan(
            &dir,
            &Target {
                file: Some(dir.join("src/a.test.ts").to_string_lossy().into_owned()),
                name: Some("math adds".into()),
                suite: false,
                names: vec![],
                coverage: false,
            },
        )
        .unwrap();
        assert_eq!(v.framework, Framework::Vitest);
        assert!(v.command.replace('"', "'").ends_with(" src/a.test.ts -t '^(math adds)$'"), "{}", v.command);
        std::fs::write(dir.join("pyproject.toml"), "[tool.pytest.ini_options]").unwrap();
        assert_eq!(
            p("tests/test_a.py", Some("TestB::test_c"), false),
            format!(
                "{} -v -rA --tb=short -p no:cacheprovider --color=no tests/test_a.py::TestB::test_c",
                if crate::which::which("pytest").is_ok() {
                    "pytest".to_string()
                } else {
                    format!("{} -m pytest", python())
                }
            )
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn parses_cargo_and_pytest() {
        let cargo = "     Running unittests src/main.rs (target/debug/deps/cascade-ide-abc)\n\nrunning 3 tests\ntest features::http::tests::a ... ok\ntest features::http::tests::b ... FAILED\ntest x::y ... ignored, slow\n\nfailures:\n\n---- features::http::tests::b stdout ----\n\nthread 'features::http::tests::b' panicked at src/features/http.rs:42:9:\nassertion `left == right` failed\n  left: 1\n right: 2\n\nfailures:\n    features::http::tests::b\n";
        let r = parse_cargo(cargo);
        assert_eq!(r.len(), 3);
        assert_eq!(
            (r[1].name.as_str(), r[1].suite.as_str(), r[1].status),
            ("b", "features::http::tests", Status::Failed)
        );
        assert_eq!((r[1].file.as_deref(), r[1].line), (Some("src/features/http.rs"), Some(42)));
        assert!(r[1].message.contains("left: 1"));
        assert_eq!(r[2].status, Status::Skipped);
        let py = "tests/test_a.py::test_ok PASSED                                          [ 33%]\ntests/test_a.py::TestB::test_bad FAILED                                  [ 66%]\ntests/test_a.py::test_skip SKIPPED (why)                                 [100%]\n\n=================================== FAILURES ===================================\n_______________________________ TestB.test_bad ________________________________\ntests/test_a.py:12: in test_bad\n    assert 1 == 2\nE   assert 1 == 2\n=========================== short test summary info ============================\nPASSED tests/test_a.py::test_ok\nFAILED tests/test_a.py::TestB::test_bad - assert 1 == 2\n";
        let r = parse_pytest(py);
        assert_eq!(r.len(), 3);
        assert_eq!(
            (r[1].suite.as_str(), r[1].name.as_str(), r[1].status),
            ("tests/test_a.py::TestB", "test_bad", Status::Failed)
        );
        assert_eq!(r[1].line, Some(12));
        assert!(r[1].message.starts_with("assert 1 == 2\n\ntests/test_a.py:12"), "{}", r[1].message);
        assert_eq!(r[2].status, Status::Skipped);
        let ut = "test_a (tests.test_m.T.test_a) ... ok\ntest_b (tests.test_m.T.test_b) ... FAIL\n\n======================================================================\nFAIL: test_b (tests.test_m.T.test_b)\n----------------------------------------------------------------------\nTraceback (most recent call last):\n  File \"/p/tests/test_m.py\", line 7, in test_b\n    self.assertEqual(1, 2)\nAssertionError: 1 != 2\n\n----------------------------------------------------------------------\nRan 2 tests in 0.001s\n";
        let r = parse_unittest(ut);
        assert_eq!((r[0].suite.as_str(), r[1].status, r[1].line), ("tests.test_m.T", Status::Failed, Some(7)));
        assert!(r[1].message.ends_with("AssertionError: 1 != 2"), "{}", r[1].message);
    }

    #[test]
    fn parses_coverage() {
        let lcov = "SF:src/a.rs\nDA:1,1\nDA:2,0\nDA:3,4\nend_of_record\n";
        let c = parse_lcov(lcov, Path::new("/p"));
        assert_eq!(
            (c[0].path.replace('\\', "/").as_str(), c[0].covered.clone(), c[0].uncovered.clone()),
            ("/p/src/a.rs", vec![1, 3], vec![2])
        );
        assert!((c[0].percent - 66.66).abs() < 0.1);
        let go = "mode: set\nx/calc/calc.go:3.20,5.2 1 1\nx/calc/calc.go:7.20,8.2 1 0\n";
        let root = std::env::temp_dir().join(format!("cascade-ide-cov-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("go.mod"), "module x\n").unwrap();
        let g = parse_go_cover(go, &root);
        assert_eq!((g[0].covered.clone(), g[0].uncovered.clone()), (vec![3, 4, 5], vec![7, 8]));
        assert!(g[0].path.ends_with("calc/calc.go"));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn parses_go_jest_junit_trx() {
        let go = r#"{"Action":"run","Package":"x/calc","Test":"TestAdd"}
{"Action":"output","Package":"x/calc","Test":"TestAdd","Output":"=== RUN   TestAdd\n"}
{"Action":"output","Package":"x/calc","Test":"TestAdd","Output":"    calc_test.go:9: got 3 want 4\n"}
{"Action":"output","Package":"x/calc","Test":"TestAdd","Output":"--- FAIL: TestAdd (0.00s)\n"}
{"Action":"fail","Package":"x/calc","Test":"TestAdd","Elapsed":0.01}
{"Action":"pass","Package":"x/calc","Test":"TestSub","Elapsed":0}
{"Action":"fail","Package":"x/calc","Elapsed":0.02}"#;
        let r = parse_go(go);
        assert_eq!(r.len(), 2);
        assert_eq!(
            (r[0].status, r[0].message.as_str(), r[0].line),
            (Status::Failed, "calc_test.go:9: got 3 want 4", Some(9))
        );
        let jest = r#"{"testResults":[{"name":"/p/a.test.ts","status":"failed","message":"","assertionResults":[{"ancestorTitles":["math"],"title":"adds","status":"passed","duration":3},{"ancestorTitles":["math"],"title":"subs","status":"failed","failureMessages":["Error: expected 1\n    at Object.<anonymous> (/p/a.test.ts:8:13)"],"location":null}]}]}"#;
        let r = parse_jest(jest);
        assert_eq!(
            (r[1].suite.as_str(), r[1].name.as_str(), r[1].status, r[1].line),
            ("math", "subs", Status::Failed, Some(8))
        );
        let xml = r#"<testsuite><testcase name="adds" classname="com.acme.CalcTest" time="0.012"/><testcase name="subs" classname="com.acme.CalcTest" time="0.001"><failure message="expected: &lt;1&gt; but was: &lt;2&gt;" type="AssertionFailedError">org.opentest4j.AssertionFailedError: expected: &lt;1&gt; but was: &lt;2&gt;
	at com.acme.CalcTest.subs(CalcTest.java:14)</failure></testcase><testcase name="skip" classname="com.acme.CalcTest"><skipped/></testcase></testsuite>"#;
        let r = parse_junit(xml);
        assert_eq!(
            r.iter().map(|o| o.status).collect::<Vec<_>>(),
            vec![Status::Passed, Status::Failed, Status::Skipped]
        );
        assert_eq!(r[1].line, Some(14));
        assert!(r[1].message.contains("expected: <1> but was: <2>"));
        let trx = r#"<Results><UnitTestResult testName="Acme.CalcTests.Adds" outcome="Passed" duration="00:00:00.0100000" /><UnitTestResult testName="Acme.CalcTests.Subs" outcome="Failed" duration="00:00:00.002"><Output><ErrorInfo><Message>Assert.Equal() Failure</Message><StackTrace>at Acme.CalcTests.Subs() in /p/CalcTests.cs:line 12</StackTrace></ErrorInfo></Output></UnitTestResult></Results>"#;
        let r = parse_trx(trx);
        assert_eq!((r[0].millis, r[1].status, r[1].line), (Some(10.0), Status::Failed, Some(12)));
        let ct = "1/2 Test #1: unit_a ...........................   Passed    0.01 sec\n2/2 Test #2: unit_b ...........................***Failed    0.02 sec\n";
        let r = parse_ctest(ct);
        assert_eq!(
            r.iter().map(|o| (o.name.as_str(), o.status)).collect::<Vec<_>>(),
            vec![("unit_a", Status::Passed), ("unit_b", Status::Failed)]
        );
    }
}
