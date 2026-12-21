//! The project structure: modules, dependencies and SDKs read from Cargo, npm, Python, Go and Maven files.

use serde::Serialize;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Serialize, Clone)]
pub struct Module {
    pub name: String,
    pub kind: String,
    pub path: String,
    pub dependencies: Vec<Dependency>,
    pub source_roots: Vec<String>,
    pub test_roots: Vec<String>,
    pub resource_roots: Vec<String>,
    pub generated: Vec<String>,
}

#[derive(Debug, Serialize, Clone, PartialEq)]
pub struct Dependency {
    pub name: String,
    pub version: String,
    pub scope: String,
}

#[derive(Debug, Serialize)]
pub struct Sdk {
    pub name: String,
    pub version: String,
    pub path: String,
}

fn read(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap_or_default()
}

fn exists_rel(dir: &Path, rels: &[&str]) -> Vec<String> {
    rels.iter().filter(|r| dir.join(r).is_dir()).map(|r| r.to_string()).collect()
}

fn toml_deps(text: &str) -> Vec<Dependency> {
    let Ok(v) = text.parse::<toml_lite::Doc>() else { return Vec::new() };
    let mut out = Vec::new();
    for (section, scope) in [("dependencies", "compile"), ("dev-dependencies", "dev"), ("build-dependencies", "build")]
    {
        for (k, val) in v.table(section) {
            out.push(Dependency { name: k, version: val, scope: scope.into() });
        }
    }
    out
}

mod toml_lite {
    pub struct Doc {
        tables: Vec<(String, Vec<(String, String)>)>,
    }

    impl std::str::FromStr for Doc {
        type Err = ();
        fn from_str(s: &str) -> Result<Self, ()> {
            let mut tables: Vec<(String, Vec<(String, String)>)> = vec![(String::new(), Vec::new())];
            for line in s.lines() {
                let l = line.split(" #").next().unwrap_or(line).trim();
                if l.is_empty() || l.starts_with('#') {
                    continue;
                }
                if l.starts_with('[') && l.ends_with(']') {
                    tables.push((l.trim_matches(['[', ']']).trim().to_string(), Vec::new()));
                    continue;
                }
                if let Some((k, v)) = l.split_once('=') {
                    let v = v.trim();
                    let ver = if v.starts_with('"') {
                        v.trim_matches('"').to_string()
                    } else if let Some(i) = v.find("version") {
                        v[i..].split('"').nth(1).unwrap_or("").to_string()
                    } else if v.contains("path") {
                        "path".into()
                    } else if v.contains("git") {
                        "git".into()
                    } else if v.contains("workspace") {
                        "workspace".into()
                    } else {
                        v.to_string()
                    };
                    if let Some(t) = tables.last_mut() {
                        t.1.push((k.trim().trim_matches('"').to_string(), ver));
                    }
                }
            }
            Ok(Doc { tables })
        }
    }

    impl Doc {
        pub fn table(&self, name: &str) -> Vec<(String, String)> {
            self.tables
                .iter()
                .filter(|(n, _)| n == name || n.ends_with(&format!(".{name}")))
                .flat_map(|(_, v)| v.clone())
                .collect()
        }
        pub fn get(&self, table: &str, key: &str) -> Option<String> {
            self.tables
                .iter()
                .find(|(n, _)| n == table)
                .and_then(|(_, v)| v.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone()))
        }
        pub fn array(src: &str, key: &str) -> Vec<String> {
            let Some(i) = src.find(&format!("{key} = [")).or_else(|| src.find(&format!("{key}=["))) else {
                return Vec::new();
            };
            let rest = &src[i..];
            let end = rest.find(']').unwrap_or(rest.len());
            rest[..end].split('"').skip(1).step_by(2).map(String::from).collect()
        }
    }
}

fn cargo_module(dir: &Path) -> Option<Module> {
    let text = read(&dir.join("Cargo.toml"));
    if text.is_empty() {
        return None;
    }
    let doc: toml_lite::Doc = text.parse().ok()?;
    let name = doc
        .get("package", "name")
        .unwrap_or_else(|| dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
    Some(Module {
        name,
        kind: "Cargo".into(),
        path: dir.to_string_lossy().into_owned(),
        dependencies: toml_deps(&text),
        source_roots: exists_rel(dir, &["src"]),
        test_roots: exists_rel(dir, &["tests", "benches"]),
        resource_roots: exists_rel(dir, &["assets", "resources"]),
        generated: exists_rel(dir, &["target"]),
    })
}

fn npm_module(dir: &Path) -> Option<Module> {
    let v: serde_json::Value = serde_json::from_str(&read(&dir.join("package.json"))).ok()?;
    let mut deps = Vec::new();
    for (k, scope) in [
        ("dependencies", "compile"),
        ("devDependencies", "dev"),
        ("peerDependencies", "peer"),
        ("optionalDependencies", "optional"),
    ] {
        for (n, ver) in v[k].as_object().into_iter().flatten() {
            deps.push(Dependency { name: n.clone(), version: ver.as_str().unwrap_or("").into(), scope: scope.into() });
        }
    }
    Some(Module {
        name: v["name"].as_str().unwrap_or("package").into(),
        kind: "npm".into(),
        path: dir.to_string_lossy().into_owned(),
        dependencies: deps,
        source_roots: exists_rel(dir, &["src", "lib", "app", "pages", "components"]),
        test_roots: exists_rel(dir, &["test", "tests", "__tests__", "spec", "e2e"]),
        resource_roots: exists_rel(dir, &["public", "static", "assets"]),
        generated: exists_rel(dir, &["dist", "build", ".next", "out", "coverage"]),
    })
}

fn python_module(dir: &Path) -> Option<Module> {
    let py = read(&dir.join("pyproject.toml"));
    let req = read(&dir.join("requirements.txt"));
    let setup = dir.join("setup.py").exists();
    if py.is_empty() && req.is_empty() && !setup {
        return None;
    }
    let mut deps: Vec<Dependency> = req
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#') && !l.starts_with('-'))
        .map(|l| {
            let i = l.find(['=', '<', '>', '~', '!', ';', '[']).unwrap_or(l.len());
            Dependency {
                name: l[..i].trim().into(),
                version: l[i..].split(';').next().unwrap_or("").trim().into(),
                scope: "compile".into(),
            }
        })
        .collect();
    for d in toml_lite::Doc::array(&py, "dependencies") {
        let i = d.find(['=', '<', '>', '~', '!', ';', '[', ' ']).unwrap_or(d.len());
        deps.push(Dependency { name: d[..i].into(), version: d[i..].trim().into(), scope: "compile".into() });
    }
    let dev = read(&dir.join("requirements-dev.txt"));
    deps.extend(
        dev.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#') && !l.starts_with('-')).map(|l| {
            Dependency {
                name: l.split(['=', '<', '>', '~']).next().unwrap_or(l).trim().into(),
                version: String::new(),
                scope: "dev".into(),
            }
        }),
    );
    let name = toml_lite::Doc::array(&py, "name")
        .first()
        .cloned()
        .or_else(|| py.lines().find_map(|l| l.trim().strip_prefix("name = ").map(|v| v.trim_matches('"').to_string())))
        .unwrap_or_else(|| dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
    Some(Module {
        name,
        kind: "Python".into(),
        path: dir.to_string_lossy().into_owned(),
        dependencies: deps,
        source_roots: exists_rel(dir, &["src", "app", "lib"]),
        test_roots: exists_rel(dir, &["tests", "test"]),
        resource_roots: exists_rel(dir, &["static", "templates", "data"]),
        generated: exists_rel(dir, &["build", "dist", ".venv", "venv", "__pycache__", ".pytest_cache"]),
    })
}

fn go_module(dir: &Path) -> Option<Module> {
    let text = read(&dir.join("go.mod"));
    if text.is_empty() {
        return None;
    }
    let name = text.lines().find_map(|l| l.strip_prefix("module ")).unwrap_or("").trim().to_string();
    let mut deps = Vec::new();
    let mut in_block = false;
    for l in text.lines().map(str::trim) {
        if l.starts_with("require (") {
            in_block = true;
            continue;
        }
        if in_block && l == ")" {
            in_block = false;
            continue;
        }
        let body = if in_block { Some(l) } else { l.strip_prefix("require ") };
        if let Some(b) = body {
            let mut p = b.split_whitespace();
            if let (Some(n), Some(v)) = (p.next(), p.next()) {
                deps.push(Dependency {
                    name: n.into(),
                    version: v.into(),
                    scope: if b.contains("// indirect") { "indirect".into() } else { "compile".into() },
                });
            }
        }
    }
    Some(Module {
        name,
        kind: "Go".into(),
        path: dir.to_string_lossy().into_owned(),
        dependencies: deps,
        source_roots: vec![".".into()],
        test_roots: Vec::new(),
        resource_roots: Vec::new(),
        generated: exists_rel(dir, &["vendor", "bin"]),
    })
}

fn maven_module(dir: &Path) -> Option<Module> {
    let text = read(&dir.join("pom.xml"));
    if text.is_empty() {
        return None;
    }
    let tag = |s: &str, t: &str| -> Option<String> {
        let a = s.find(&format!("<{t}>"))? + t.len() + 2;
        let b = s[a..].find(&format!("</{t}>"))?;
        Some(s[a..a + b].trim().to_string())
    };
    let body = text.split("<dependencies>").nth(1).unwrap_or("").split("</dependencies>").next().unwrap_or("");
    let deps = body
        .split("<dependency>")
        .skip(1)
        .map(|d| Dependency {
            name: format!("{}:{}", tag(d, "groupId").unwrap_or_default(), tag(d, "artifactId").unwrap_or_default()),
            version: tag(d, "version").unwrap_or_default(),
            scope: tag(d, "scope").unwrap_or_else(|| "compile".into()),
        })
        .collect();
    let head = text.split("<dependencies>").next().unwrap_or(&text);
    Some(Module {
        name: tag(
            head.split("<parent>").last().unwrap_or(head).split("</parent>").last().unwrap_or(head),
            "artifactId",
        )
        .unwrap_or_default(),
        kind: "Maven".into(),
        path: dir.to_string_lossy().into_owned(),
        dependencies: deps,
        source_roots: exists_rel(dir, &["src/main/java", "src/main/kotlin"]),
        test_roots: exists_rel(dir, &["src/test/java", "src/test/kotlin"]),
        resource_roots: exists_rel(dir, &["src/main/resources", "src/test/resources"]),
        generated: exists_rel(dir, &["target", "target/generated-sources"]),
    })
}

fn gradle_module(dir: &Path) -> Option<Module> {
    let f = ["build.gradle.kts", "build.gradle"].iter().map(|f| dir.join(f)).find(|p| p.exists())?;
    let text = read(&f);
    let re = regex::Regex::new(r#"(?m)^\s*(implementation|api|compileOnly|runtimeOnly|testImplementation|testRuntimeOnly|kapt|ksp|annotationProcessor)\s*\(?\s*["']([^"']+)["']"#).unwrap();
    let deps = re
        .captures_iter(&text)
        .map(|c| {
            let parts: Vec<&str> = c[2].split(':').collect();
            Dependency {
                name: parts.iter().take(2).copied().collect::<Vec<_>>().join(":"),
                version: parts.get(2).copied().unwrap_or("").into(),
                scope: c[1].into(),
            }
        })
        .collect();
    Some(Module {
        name: dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        kind: "Gradle".into(),
        path: dir.to_string_lossy().into_owned(),
        dependencies: deps,
        source_roots: exists_rel(dir, &["src/main/java", "src/main/kotlin"]),
        test_roots: exists_rel(dir, &["src/test/java", "src/test/kotlin"]),
        resource_roots: exists_rel(dir, &["src/main/resources"]),
        generated: exists_rel(dir, &["build", "build/generated"]),
    })
}

fn dotnet_modules(dir: &Path) -> Vec<Module> {
    let re = regex::Regex::new(r#"<PackageReference\s+Include="([^"]+)"\s+Version="([^"]+)""#).unwrap();
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "csproj" || x == "fsproj"))
        .map(|e| {
            let text = read(&e.path());
            Module {
                name: e.path().file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(),
                kind: ".NET".into(),
                path: dir.to_string_lossy().into_owned(),
                dependencies: re
                    .captures_iter(&text)
                    .map(|c| Dependency { name: c[1].into(), version: c[2].into(), scope: "compile".into() })
                    .collect(),
                source_roots: vec![".".into()],
                test_roots: Vec::new(),
                resource_roots: Vec::new(),
                generated: exists_rel(dir, &["bin", "obj"]),
            }
        })
        .collect()
}

pub fn modules(root: &Path) -> Vec<Module> {
    let mut dirs: Vec<PathBuf> = vec![root.to_path_buf()];
    for e in crate::walkdir::WalkDir::new(root)
        .max_depth(4)
        .into_iter()
        .filter_entry(|e| {
            !matches!(
                e.file_name().to_str(),
                Some("node_modules" | ".git" | "target" | ".venv" | "venv" | "build" | "dist" | "vendor")
            )
        })
        .flatten()
    {
        if e.file_type().is_file()
            && matches!(
                e.file_name().to_str(),
                Some(
                    "Cargo.toml"
                        | "package.json"
                        | "pyproject.toml"
                        | "go.mod"
                        | "pom.xml"
                        | "build.gradle"
                        | "build.gradle.kts"
                        | "setup.py"
                )
            )
            && let Some(p) = e.path().parent()
        {
            dirs.push(p.to_path_buf());
        }
    }
    dirs.sort();
    dirs.dedup();
    let mut out = Vec::new();
    for d in dirs {
        out.extend(cargo_module(&d));
        out.extend(npm_module(&d));
        out.extend(python_module(&d));
        out.extend(go_module(&d));
        out.extend(maven_module(&d));
        out.extend(gradle_module(&d));
        out.extend(dotnet_modules(&d));
    }
    out
}

fn version_of(bin: &str, args: &[&str]) -> Option<Sdk> {
    let path = crate::which::which(bin).ok()?;
    let out = Command::new(&path).args(args).output().ok()?;
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let first = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim().to_string();
    Some(Sdk { name: bin.into(), version: first, path: path.to_string_lossy().into_owned() })
}

pub fn sdks() -> Vec<Sdk> {
    [
        ("rustc", &["--version"][..]),
        ("cargo", &["--version"]),
        ("node", &["--version"]),
        ("npm", &["--version"]),
        ("pnpm", &["--version"]),
        ("yarn", &["--version"]),
        ("bun", &["--version"]),
        ("deno", &["--version"]),
        ("python3", &["--version"]),
        ("python", &["--version"]),
        ("uv", &["--version"]),
        ("poetry", &["--version"]),
        ("go", &["version"]),
        ("java", &["-version"]),
        ("javac", &["-version"]),
        ("kotlinc", &["-version"]),
        ("mvn", &["-v"]),
        ("gradle", &["-v"]),
        ("dotnet", &["--version"]),
        ("gcc", &["--version"]),
        ("clang", &["--version"]),
        ("cmake", &["--version"]),
        ("ninja", &["--version"]),
        ("zig", &["version"]),
        ("swift", &["--version"]),
        ("ruby", &["--version"]),
        ("php", &["--version"]),
        ("dart", &["--version"]),
        ("elixir", &["--version"]),
        ("docker", &["--version"]),
        ("git", &["--version"]),
    ]
    .iter()
    .filter_map(|(b, a)| version_of(b, a))
    .collect()
}

#[derive(Debug, Serialize, Clone)]
pub struct Interpreter {
    pub path: String,
    pub version: String,
    pub kind: String,
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from)
}

/// Conda environments: the ones conda lists in `~/.conda/environments.txt`, and the `envs` folders of the usual installs.
fn conda_environments() -> Vec<PathBuf> {
    let Some(home) = home_dir() else { return Vec::new() };
    let mut out: Vec<PathBuf> = std::fs::read_to_string(home.join(".conda/environments.txt"))
        .unwrap_or_default()
        .lines()
        .map(|l| PathBuf::from(l.trim()))
        .filter(|p| !p.as_os_str().is_empty())
        .collect();
    let mut roots = vec![home.join(".conda/envs")];
    for name in ["miniconda3", "anaconda3", "miniforge3", "mambaforge", "micromamba"] {
        roots.push(home.join(name).join("envs"));
        roots.push(home.join(name));
    }
    if cfg!(windows) {
        for name in ["miniconda3", "anaconda3"] {
            roots.push(PathBuf::from("C:/ProgramData").join(name).join("envs"));
        }
    } else {
        for name in ["miniconda3", "anaconda3", "miniforge3"] {
            roots.push(PathBuf::from("/opt").join(name).join("envs"));
        }
    }
    for root in roots {
        if root.ends_with("envs") {
            out.extend(std::fs::read_dir(&root).into_iter().flatten().flatten().map(|e| e.path()));
        } else {
            out.push(root);
        }
    }
    out
}

/// The virtual environments poetry keeps for this project: its cache folder holds `<name>-<hash>-py<version>`.
fn poetry_environments(root: &Path) -> Vec<PathBuf> {
    let Ok(toml) = std::fs::read_to_string(root.join("pyproject.toml")) else { return Vec::new() };
    if !toml.contains("[tool.poetry") {
        return Vec::new();
    }
    let name = toml
        .lines()
        .skip_while(|l| l.trim() != "[tool.poetry]")
        .skip(1)
        .take_while(|l| !l.trim_start().starts_with('['))
        .find_map(|l| l.trim().strip_prefix("name").and_then(|r| r.trim_start().strip_prefix('=')))
        .map(|v| v.trim().trim_matches('"').trim_matches('\'').to_string())
        .unwrap_or_default();
    let prefix = format!("{}-", name.to_ascii_lowercase().replace(['_', '.'], "-"));
    let Some(home) = home_dir() else { return Vec::new() };
    let cache = if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join("pypoetry/Cache/virtualenvs"))
    } else if cfg!(target_os = "macos") {
        Some(home.join("Library/Caches/pypoetry/virtualenvs"))
    } else {
        Some(
            std::env::var_os("XDG_CACHE_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".cache"))
                .join("pypoetry/virtualenvs"),
        )
    };
    let Some(cache) = cache else { return Vec::new() };
    if prefix == "-" {
        return Vec::new();
    }
    std::fs::read_dir(cache)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().to_ascii_lowercase().starts_with(&prefix))
        .map(|e| e.path())
        .collect()
}

pub fn python_interpreters(root: &Path) -> Vec<Interpreter> {
    let mut cands: Vec<(PathBuf, &str)> = Vec::new();
    let bin = if cfg!(windows) { "Scripts/python.exe" } else { "bin/python" };
    for v in [".venv", "venv", "env", ".env"] {
        cands.push((root.join(v).join(bin), "virtualenv"));
    }
    let py = if cfg!(windows) { "python.exe" } else { "bin/python" };
    for env in conda_environments() {
        cands.push((env.join(py), "conda"));
    }
    if let Some(home) = std::env::var_os("HOME") {
        for e in std::fs::read_dir(Path::new(&home).join(".pyenv/versions")).into_iter().flatten().flatten() {
            cands.push((e.path().join("bin/python"), "pyenv"));
        }
    }
    for env in poetry_environments(root) {
        cands.push((env.join(bin), "poetry"));
    }
    for b in ["python3", "python", "python3.13", "python3.12", "python3.11", "python3.10"] {
        if let Ok(p) = crate::which::which(b) {
            cands.push((p, "system"));
        }
    }
    let mut seen = std::collections::HashSet::new();
    cands
        .into_iter()
        .filter(|(p, _)| p.is_file())
        .filter(|(p, _)| seen.insert(p.canonicalize().unwrap_or(p.clone())))
        .map(|(p, kind)| {
            let v = Command::new(&p)
                .arg("--version")
                .output()
                .ok()
                .map(|o| {
                    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
                        .trim()
                        .to_string()
                })
                .unwrap_or_default();
            Interpreter { path: p.to_string_lossy().into_owned(), version: v, kind: kind.into() }
        })
        .collect()
}

pub fn package_command(manager: &str, action: &str, name: &str, dev: bool, python: &str) -> Result<String, String> {
    let q = super::toolsets::quote;
    if action != "list"
        && action != "outdated"
        && (name.is_empty()
            || name.starts_with('-')
            || name.chars().any(|c| c.is_whitespace() || matches!(c, ';' | '&' | '|' | '`' | '$')))
    {
        return Err(format!("invalid package name `{name}`"));
    }
    let n = q(name);
    let py = q(python);
    Ok(match (manager, action) {
        ("pip", "install") => format!("{py} -m pip install {n}"),
        ("pip", "upgrade") => format!("{py} -m pip install --upgrade {n}"),
        ("pip", "remove") => format!("{py} -m pip uninstall -y {n}"),
        ("pip", "list") => format!("{py} -m pip list"),
        ("pip", "outdated") => format!("{py} -m pip list --outdated"),
        ("uv", "install") => format!("uv add {}{n}", if dev { "--dev " } else { "" }),
        ("uv", "remove") => format!("uv remove {n}"),
        ("uv", "upgrade") => format!("uv lock --upgrade-package {n} && uv sync"),
        ("uv", "list") => "uv pip list".into(),
        ("poetry", "install") => format!("poetry add {}{n}", if dev { "--group dev " } else { "" }),
        ("poetry", "remove") => format!("poetry remove {n}"),
        ("poetry", "upgrade") => format!("poetry update {n}"),
        ("poetry", "list") => "poetry show".into(),
        ("poetry", "outdated") => "poetry show --outdated".into(),
        ("conda", "install") => format!("conda install -y {n}"),
        ("conda", "remove") => format!("conda remove -y {n}"),
        ("conda", "list") => "conda list".into(),
        ("npm" | "pnpm" | "yarn" | "bun", "install") => format!(
            "{manager} {} {}{n}",
            if manager == "npm" { "install" } else { "add" },
            if dev { if manager == "npm" { "--save-dev " } else { "-D " } } else { "" }
        ),
        ("npm" | "pnpm" | "yarn" | "bun", "remove") => {
            format!("{manager} {} {n}", if manager == "npm" { "uninstall" } else { "remove" })
        }
        ("npm" | "pnpm" | "bun", "upgrade") => format!("{manager} update {n}"),
        ("yarn", "upgrade") => format!("yarn upgrade {n}"),
        ("npm" | "pnpm" | "yarn" | "bun", "list") => format!("{manager} list --depth=0"),
        ("npm" | "pnpm" | "yarn", "outdated") => format!("{manager} outdated"),
        ("cargo", "install") => format!("cargo add {}{n}", if dev { "--dev " } else { "" }),
        ("cargo", "remove") => format!("cargo remove {n}"),
        ("cargo", "upgrade") => format!("cargo update -p {n}"),
        ("cargo", "list") => "cargo tree --depth 1".into(),
        ("go", "install") => format!("go get {n}"),
        ("go", "remove") => format!("go get {n}@none && go mod tidy"),
        ("go", "upgrade") => format!("go get -u {n}"),
        ("go", "list") => "go list -m all".into(),
        ("dotnet", "install") => format!("dotnet add package {n}"),
        ("dotnet", "remove") => format!("dotnet remove package {n}"),
        ("dotnet", "list") => "dotnet list package".into(),
        ("dotnet", "outdated") => "dotnet list package --outdated".into(),
        (m, a) => return Err(format!("`{a}` is not supported for {m}")),
    })
}

pub fn managers(root: &Path) -> Vec<&'static str> {
    let mut out = Vec::new();
    let has = |f: &str| root.join(f).exists();
    if has("Cargo.toml") {
        out.push("cargo");
    }
    if has("package.json") {
        out.push(if has("pnpm-lock.yaml") {
            "pnpm"
        } else if has("yarn.lock") {
            "yarn"
        } else if has("bun.lockb") || has("bun.lock") {
            "bun"
        } else {
            "npm"
        });
    }
    if has("uv.lock") {
        out.push("uv");
    } else if has("poetry.lock") {
        out.push("poetry");
    }
    if has("pyproject.toml") || has("requirements.txt") || has("setup.py") {
        out.push("pip");
    }
    if has("environment.yml") {
        out.push("conda");
    }
    if has("go.mod") {
        out.push("go");
    }
    if std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .any(|e| e.path().extension().is_some_and(|x| x == "csproj"))
    {
        out.push("dotnet");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_modules_and_builds_commands() {
        let root = std::env::temp_dir().join(format!("cascade-ide-proj-{}", std::process::id()));
        std::fs::create_dir_all(root.join("web/src")).unwrap();
        std::fs::write(root.join("Cargo.toml"), "[package]\nname = \"app\"\n\n[dependencies]\nserde = { version = \"1.0\", features = [\"derive\"] }\nregex = \"1\"\nlocal = { path = \"../x\" }\n\n[dev-dependencies]\ntempfile = \"3\"\n").unwrap();
        std::fs::write(
            root.join("web/package.json"),
            r#"{"name":"web","dependencies":{"react":"^18"},"devDependencies":{"vite":"5"}}"#,
        )
        .unwrap();
        std::fs::write(
            root.join("go.mod"),
            "module example.com/x\n\nrequire (\n\tgithub.com/a/b v1.2.3\n\tgolang.org/x/y v0.1.0 // indirect\n)\n",
        )
        .unwrap();
        let m = modules(&root);
        let cargo = m.iter().find(|x| x.kind == "Cargo").unwrap();
        assert_eq!(cargo.name, "app");
        assert_eq!(
            cargo
                .dependencies
                .iter()
                .map(|d| (d.name.as_str(), d.version.as_str(), d.scope.as_str()))
                .collect::<Vec<_>>(),
            vec![
                ("serde", "1.0", "compile"),
                ("regex", "1", "compile"),
                ("local", "path", "compile"),
                ("tempfile", "3", "dev")
            ]
        );
        let web = m.iter().find(|x| x.kind == "npm").unwrap();
        assert_eq!(web.source_roots, vec!["src"]);
        assert_eq!(web.dependencies.len(), 2);
        let go = m.iter().find(|x| x.kind == "Go").unwrap();
        assert_eq!(go.dependencies[1].scope, "indirect");
        assert_eq!(
            package_command("npm", "install", "left-pad", true, "python").unwrap(),
            "npm install --save-dev left-pad"
        );
        assert_eq!(
            package_command("pip", "install", "requests", false, "/v/bin/python").unwrap(),
            "/v/bin/python -m pip install requests"
        );
        assert!(package_command("npm", "install", "x; rm -rf /", false, "python").is_err());
        assert_eq!(managers(&root), vec!["cargo", "go"]);
        std::fs::remove_dir_all(&root).ok();
    }
}
