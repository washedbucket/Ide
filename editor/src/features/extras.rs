//! Project extras: Cargo features and optional dependencies, sanitizer runs, unused dependencies, and SSH keys for
//! remote work.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn valid_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() < 128
        && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_/.:".contains(c))
        && !s.starts_with('-')
}

pub fn cargo_features(dir: &Path) -> Vec<String> {
    let text = std::fs::read_to_string(dir.join("Cargo.toml")).unwrap_or_default();
    let mut out = Vec::new();
    let mut inside = false;
    for l in text.lines().map(str::trim) {
        if l.starts_with('[') {
            inside = l == "[features]";
            continue;
        }
        if inside && let Some((k, _)) = l.split_once('=') {
            let k = k.trim().trim_matches('"');
            if !k.is_empty() && !k.starts_with('#') {
                out.push(k.to_string());
            }
        }
    }
    let mut seen = BTreeSet::new();
    for dep in optional_deps(&text) {
        if !out.contains(&dep) && seen.insert(dep.clone()) {
            out.push(dep);
        }
    }
    out
}

fn optional_deps(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut inside = false;
    for l in text.lines().map(str::trim) {
        if l.starts_with('[') {
            inside = l.ends_with("dependencies]");
            continue;
        }
        if inside
            && l.contains("optional")
            && l.contains("true")
            && let Some((k, _)) = l.split_once('=')
        {
            out.push(k.trim().trim_matches('"').to_string());
        }
    }
    out
}

pub fn rust_command(
    action: &str,
    features: &[String],
    all: bool,
    no_default: bool,
    item: Option<&str>,
) -> Result<String, String> {
    let base = match action {
        "build" => "cargo build",
        "check" => "cargo check",
        "test" => "cargo test",
        "run" => "cargo run",
        "clippy" => "cargo clippy --all-targets",
        "doc" => "cargo doc --no-deps --open",
        "expand" => "cargo expand",
        "tree" => "cargo tree",
        "udeps" => "cargo +nightly udeps --all-targets",
        "outdated" => "cargo outdated",
        "audit" => "cargo audit",
        "bench" => "cargo bench",
        "fmt" => "cargo fmt",
        _ => return Err(format!("unknown cargo action {action}")),
    };
    let mut cmd = base.to_string();
    if action != "fmt" && action != "audit" && action != "outdated" {
        if all {
            cmd.push_str(" --all-features");
        } else if !features.is_empty() {
            if let Some(bad) = features.iter().find(|f| !valid_name(f)) {
                return Err(format!("invalid feature name {bad}"));
            }
            cmd.push_str(&format!(" --features {}", features.join(",")));
        }
        if no_default {
            cmd.push_str(" --no-default-features");
        }
    }
    if action == "expand"
        && let Some(it) = item.filter(|s| !s.is_empty())
    {
        if !it.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == ':') {
            return Err(format!("invalid item path {it}"));
        }
        cmd.push(' ');
        cmd.push_str(it);
    }
    Ok(cmd)
}

pub fn host_target() -> String {
    Command::new("rustc")
        .arg("-vV")
        .output()
        .ok()
        .and_then(|o| {
            String::from_utf8_lossy(&o.stdout).lines().find_map(|l| l.strip_prefix("host: ").map(str::to_string))
        })
        .unwrap_or_else(|| "x86_64-unknown-linux-gnu".into())
}

pub fn sanitizer_command(root: &Path, kind: &str, action: &str) -> Result<(String, Vec<(String, String)>), String> {
    let flag = match kind {
        "address" | "thread" | "memory" | "leak" | "undefined" => kind,
        _ => return Err(format!("unknown sanitizer {kind}")),
    };
    let test = action == "test";
    if root.join("Cargo.toml").exists() {
        if flag == "undefined" {
            return Err("Rust has no UndefinedBehaviorSanitizer; use Miri (cargo +nightly miri test)".into());
        }
        let target = host_target();
        let cmd = format!("cargo +nightly {} -Zbuild-std --target {target}", if test { "test" } else { "run" });
        return Ok((
            cmd,
            vec![
                ("RUSTFLAGS".into(), format!("-Zsanitizer={flag}")),
                ("RUSTDOCFLAGS".into(), format!("-Zsanitizer={flag}")),
            ],
        ));
    }
    if root.join("go.mod").exists() {
        return match flag {
            "thread" => Ok((if test { "go test -race ./..." } else { "go run -race ." }.into(), Vec::new())),
            "address" => Ok((if test { "go test -asan ./..." } else { "go run -asan ." }.into(), Vec::new())),
            "memory" => Ok((if test { "go test -msan ./..." } else { "go run -msan ." }.into(), Vec::new())),
            _ => Err(format!("Go does not support the {flag} sanitizer")),
        };
    }
    let fs = format!("-fsanitize={flag} -fno-omit-frame-pointer -g");
    if root.join("CMakeLists.txt").exists() {
        let dir = format!("build-{flag}san");
        let mut cmd = format!(
            "cmake -S . -B {dir} -DCMAKE_BUILD_TYPE=Debug \"-DCMAKE_C_FLAGS={fs}\" \"-DCMAKE_CXX_FLAGS={fs}\" \"-DCMAKE_EXE_LINKER_FLAGS=-fsanitize={flag}\" && cmake --build {dir}"
        );
        if test {
            cmd.push_str(&format!(" && ctest --test-dir {dir} --output-on-failure"));
        }
        return Ok((cmd, Vec::new()));
    }
    if root.join("meson.build").exists() {
        let dir = format!("build-{flag}san");
        let b = if flag == "undefined" { "undefined" } else { flag };
        return Ok((
            format!(
                "meson setup {dir} -Db_sanitize={b} --reconfigure && meson compile -C {dir}{}",
                if test { format!(" && meson test -C {dir}") } else { String::new() }
            ),
            Vec::new(),
        ));
    }
    if root.join("Makefile").exists() {
        return Ok((
            format!(
                "make {}CFLAGS=\"{fs}\" CXXFLAGS=\"{fs}\" LDFLAGS=\"-fsanitize={flag}\"",
                if test { "check " } else { "" }
            ),
            Vec::new(),
        ));
    }
    Err("no Cargo, Go, CMake, Meson or Make project found".into())
}

#[derive(Serialize, Debug, PartialEq)]
pub struct UnusedDep {
    pub module: String,
    pub manifest: String,
    pub name: String,
    pub kind: String,
}

fn source_texts(dir: &Path, exts: &[&str]) -> String {
    let mut all = String::new();
    for e in crate::walkdir::WalkDir::new(dir)
        .max_depth(12)
        .into_iter()
        .filter_entry(|e| {
            !matches!(
                e.file_name().to_str(),
                Some(
                    "node_modules" | ".git" | "target" | ".venv" | "venv" | "dist" | "build" | "__pycache__" | ".next"
                )
            )
        })
        .flatten()
    {
        if e.file_type().is_file()
            && e.path().extension().and_then(|x| x.to_str()).is_some_and(|x| exts.contains(&x))
            && e.metadata().map(|m| m.len() < 2_000_000).unwrap_or(false)
        {
            all.push_str(&std::fs::read_to_string(e.path()).unwrap_or_default());
            all.push('\n');
        }
    }
    all
}

fn python_import_name(pkg: &str) -> Vec<String> {
    let l = pkg.to_lowercase();
    let alias: &[(&str, &str)] = &[
        ("beautifulsoup4", "bs4"),
        ("pillow", "PIL"),
        ("pyyaml", "yaml"),
        ("scikit-learn", "sklearn"),
        ("opencv-python", "cv2"),
        ("opencv-python-headless", "cv2"),
        ("python-dateutil", "dateutil"),
        ("python-dotenv", "dotenv"),
        ("pyjwt", "jwt"),
        ("protobuf", "google.protobuf"),
        ("psycopg2-binary", "psycopg2"),
        ("pymysql", "pymysql"),
        ("attrs", "attr"),
        ("typing-extensions", "typing_extensions"),
        ("djangorestframework", "rest_framework"),
        ("msgpack-python", "msgpack"),
        ("pyzmq", "zmq"),
        ("pycryptodome", "Crypto"),
    ];
    let mut out: Vec<String> = alias.iter().filter(|(k, _)| *k == l).map(|(_, v)| v.to_string()).collect();
    out.push(l.replace('-', "_"));
    out.push(pkg.replace('-', "_"));
    if let Some(s) = l.strip_prefix("python-") {
        out.push(s.replace('-', "_"));
    }
    out
}

const NPM_TOOLING: &[&str] = &[
    "typescript",
    "eslint",
    "prettier",
    "vite",
    "webpack",
    "rollup",
    "esbuild",
    "jest",
    "vitest",
    "mocha",
    "nodemon",
    "ts-node",
    "tsx",
    "husky",
    "lint-staged",
    "concurrently",
    "cross-env",
    "rimraf",
    "tailwindcss",
    "postcss",
    "autoprefixer",
    "babel-jest",
    "turbo",
    "nx",
    "parcel",
    "npm-run-all",
    "playwright",
    "cypress",
    "sass",
    "less",
    "tslib",
];
const PY_TOOLING: &[&str] = &[
    "pytest",
    "black",
    "ruff",
    "flake8",
    "mypy",
    "pylint",
    "isort",
    "coverage",
    "pytest-cov",
    "tox",
    "pre-commit",
    "setuptools",
    "wheel",
    "pip",
    "twine",
    "gunicorn",
    "uvicorn",
    "pytest-mock",
    "pytest-asyncio",
    "bandit",
    "sphinx",
    "build",
    "hatchling",
    "poetry-core",
];

pub fn unused_dependencies(root: &Path) -> Vec<UnusedDep> {
    let mut out = Vec::new();
    let import_re = regex::Regex::new(r"(?m)^\s*(?:from\s+([\w.]+)\s+import|import\s+([\w., ]+))").ok();
    for m in super::project::modules(root) {
        let dir = PathBuf::from(&m.path);
        match m.kind.as_str() {
            "Cargo" => {
                let src = source_texts(&dir, &["rs"]);
                let cargo = std::fs::read_to_string(dir.join("Cargo.toml")).unwrap_or_default();
                for d in m.dependencies.iter().filter(|d| d.scope != "build") {
                    let ident = d.name.replace('-', "_");
                    let package_alias = d.version.contains("package");
                    let used = src.contains(&format!("{ident}::"))
                        || src.contains(&format!("extern crate {ident}"))
                        || src.contains(&format!("use {ident}"))
                        || src.contains(&format!("#[{ident}"))
                        || src.contains(&format!("{ident}!"));
                    let feature_gated =
                        cargo.contains(&format!("\"dep:{}\"", d.name)) || cargo.contains(&format!("\"{}/", d.name));
                    if !used && !package_alias && !feature_gated {
                        out.push(UnusedDep {
                            module: m.name.clone(),
                            manifest: dir.join("Cargo.toml").to_string_lossy().into_owned(),
                            name: d.name.clone(),
                            kind: d.scope.clone(),
                        });
                    }
                }
            }
            "npm" => {
                let src = source_texts(&dir, &["js", "jsx", "ts", "tsx", "mjs", "cjs", "vue", "svelte", "astro"]);
                let pkg = std::fs::read_to_string(dir.join("package.json")).unwrap_or_default();
                let scripts: String = serde_json::from_str::<Value>(&pkg)
                    .ok()
                    .and_then(|v| {
                        v["scripts"]
                            .as_object()
                            .map(|o| o.values().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(" "))
                    })
                    .unwrap_or_default();
                let configs = [
                    "vite.config.ts",
                    "vite.config.js",
                    "webpack.config.js",
                    "babel.config.js",
                    ".babelrc",
                    "tsconfig.json",
                    "postcss.config.js",
                    "tailwind.config.js",
                    "jest.config.js",
                    ".eslintrc.json",
                    "eslint.config.js",
                    "next.config.js",
                ]
                .iter()
                .map(|f| std::fs::read_to_string(dir.join(f)).unwrap_or_default())
                .collect::<String>();
                for d in &m.dependencies {
                    let n = &d.name;
                    if n.starts_with("@types/")
                        || NPM_TOOLING.contains(&n.as_str())
                        || n.starts_with("eslint-")
                        || n.starts_with("@eslint/")
                        || n.starts_with("@babel/")
                        || n.contains("plugin")
                        || n.contains("preset")
                        || n.contains("loader")
                    {
                        continue;
                    }
                    let used = ["'", "\"", "`"]
                        .iter()
                        .any(|q| src.contains(&format!("{q}{n}{q}")) || src.contains(&format!("{q}{n}/")))
                        || scripts.split_whitespace().any(|w| w == n)
                        || configs.contains(n.as_str());
                    if !used {
                        out.push(UnusedDep {
                            module: m.name.clone(),
                            manifest: dir.join("package.json").to_string_lossy().into_owned(),
                            name: n.clone(),
                            kind: d.scope.clone(),
                        });
                    }
                }
            }
            "Python" => {
                let src = source_texts(&dir, &["py", "pyi", "ipynb"]);
                let imports: BTreeSet<String> = import_re
                    .as_ref()
                    .map(|re| {
                        re.captures_iter(&src)
                            .flat_map(|c| {
                                let s = c.get(1).or(c.get(2)).map(|m| m.as_str()).unwrap_or("");
                                s.split(',')
                                    .map(|p| p.split_whitespace().next().unwrap_or("").to_string())
                                    .collect::<Vec<_>>()
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let manifest = if dir.join("pyproject.toml").exists() { "pyproject.toml" } else { "requirements.txt" };
                for d in &m.dependencies {
                    if d.name.is_empty()
                        || PY_TOOLING.contains(&d.name.to_lowercase().as_str())
                        || d.name.starts_with("types-")
                        || d.name.starts_with("pytest-")
                        || d.name.starts_with("flake8-")
                    {
                        continue;
                    }
                    let names = python_import_name(&d.name);
                    let used = imports.iter().any(|i| names.iter().any(|n| i == n || i.starts_with(&format!("{n}."))));
                    if !used {
                        out.push(UnusedDep {
                            module: m.name.clone(),
                            manifest: dir.join(manifest).to_string_lossy().into_owned(),
                            name: d.name.clone(),
                            kind: d.scope.clone(),
                        });
                    }
                }
            }
            "Go" => {
                let src = source_texts(&dir, &["go"]);
                for d in m.dependencies.iter().filter(|d| !d.version.contains("indirect")) {
                    if !src.contains(&format!("\"{}", d.name)) {
                        out.push(UnusedDep {
                            module: m.name.clone(),
                            manifest: dir.join("go.mod").to_string_lossy().into_owned(),
                            name: d.name.clone(),
                            kind: d.scope.clone(),
                        });
                    }
                }
            }
            _ => {}
        }
    }
    out
}

pub fn remove_dependency_command(manifest: &Path, name: &str) -> Result<String, String> {
    if !valid_name(name) && !name.starts_with('@') {
        return Err(format!("invalid package name {name}"));
    }
    if name.starts_with('@') && !name[1..].chars().all(|c| c.is_ascii_alphanumeric() || "-_/.".contains(c)) {
        return Err(format!("invalid package name {name}"));
    }
    let q = super::toolsets::quote(name);
    match manifest.file_name().and_then(|f| f.to_str()) {
        Some("Cargo.toml") => Ok(format!("cargo remove {q}")),
        Some("package.json") => Ok(if manifest.with_file_name("pnpm-lock.yaml").exists() {
            format!("pnpm remove {q}")
        } else if manifest.with_file_name("yarn.lock").exists() {
            format!("yarn remove {q}")
        } else if manifest.with_file_name("bun.lockb").exists() || manifest.with_file_name("bun.lock").exists() {
            format!("bun remove {q}")
        } else {
            format!("npm uninstall {q}")
        }),
        Some("go.mod") => Ok("go mod tidy".into()),
        Some("pyproject.toml") => Ok(if manifest.with_file_name("poetry.lock").exists() {
            format!("poetry remove {q}")
        } else if manifest.with_file_name("uv.lock").exists() {
            format!("uv remove {q}")
        } else {
            format!("pdm remove {q}")
        }),
        _ => Err("remove it from requirements.txt by hand".into()),
    }
}

#[derive(Serialize)]
pub struct SshKey {
    pub name: String,
    pub path: String,
    pub kind: String,
    pub fingerprint: String,
    pub comment: String,
    pub has_private: bool,
}

pub fn ssh_dir() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(|h| PathBuf::from(h).join(".ssh"))
}

fn ssh_fingerprint(public_key: &str) -> String {
    use extras::sha2::{Digest, Sha256};
    let Some(blob) = public_key.split_whitespace().nth(1).and_then(|b| extras::encoding::base64_decode(b).ok()) else {
        return String::new();
    };
    let sum = Sha256::digest(&blob);
    format!("SHA256:{}", extras::encoding::base64(sum.as_ref()).trim_end_matches('='))
}

pub fn ssh_keys() -> Vec<SshKey> {
    let Some(dir) = ssh_dir() else { return Vec::new() };
    let mut out = Vec::new();
    for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.extension().and_then(|x| x.to_str()) != Some("pub") {
            continue;
        }
        let text = std::fs::read_to_string(&p).unwrap_or_default();
        let mut parts = text.split_whitespace();
        let kind = parts.next().unwrap_or("").to_string();
        let _ = parts.next();
        let comment = parts.collect::<Vec<_>>().join(" ");
        let fingerprint = ssh_fingerprint(&text);
        out.push(SshKey {
            name: p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(),
            path: p.to_string_lossy().into_owned(),
            kind,
            fingerprint,
            comment,
            has_private: p.with_extension("").exists(),
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

pub fn ssh_public_key(name: &str) -> Result<String, String> {
    if !name.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c)) || name.starts_with('.') {
        return Err(format!("invalid key name {name}"));
    }
    let p = ssh_dir().ok_or("no home directory")?.join(format!("{name}.pub"));
    std::fs::read_to_string(&p).map(|s| s.trim().to_string()).map_err(|e| format!("{}: {e}", p.display()))
}

pub fn ssh_keygen_command(name: &str, kind: &str, comment: &str) -> Result<String, String> {
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c)) || name.starts_with('.')
    {
        return Err(format!("invalid key name {name}"));
    }
    let dir = ssh_dir().ok_or("no home directory")?;
    let path = dir.join(name);
    if path.exists() {
        return Err(format!("{} already exists", path.display()));
    }
    let t = match kind {
        "ed25519" => "-t ed25519",
        "rsa" => "-t rsa -b 4096",
        "ecdsa" => "-t ecdsa -b 521",
        _ => return Err(format!("unknown key type {kind}")),
    };
    let q = super::toolsets::quote;
    Ok(format!("ssh-keygen {t} -f {} -C {}", q(&path.to_string_lossy()), q(comment)))
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Cell {
    pub kind: String,
    pub source: String,
    #[serde(default)]
    pub outputs: Vec<Output>,
    #[serde(default)]
    pub count: Option<u64>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Output {
    pub kind: String,
    pub text: String,
}

fn joined(v: &Value) -> String {
    match v {
        Value::Array(a) => a.iter().filter_map(|x| x.as_str()).collect(),
        Value::String(s) => s.clone(),
        _ => String::new(),
    }
}

fn strip_ansi(s: &str) -> String {
    regex::Regex::new(r"\x1b\[[0-9;]*[A-Za-z]")
        .map(|re| re.replace_all(s, "").into_owned())
        .unwrap_or_else(|_| s.to_string())
}

pub fn notebook_read(text: &str) -> Result<(Vec<Cell>, String), String> {
    let v: Value = serde_json::from_str(text).map_err(|e| format!("not a notebook: {e}"))?;
    let lang = v["metadata"]["kernelspec"]["language"]
        .as_str()
        .or(v["metadata"]["language_info"]["name"].as_str())
        .unwrap_or("python")
        .to_string();
    let cells = v["cells"]
        .as_array()
        .ok_or("the notebook has no cells array")?
        .iter()
        .map(|c| {
            let outputs = c["outputs"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|o| match o["output_type"].as_str() {
                    Some("stream") => Some(Output {
                        kind: if o["name"] == "stderr" { "stderr".into() } else { "stdout".into() },
                        text: joined(&o["text"]),
                    }),
                    Some("execute_result" | "display_data") => {
                        let d = &o["data"];
                        if let Some(png) = d["image/png"]
                            .as_str()
                            .map(str::to_string)
                            .or_else(|| d["image/png"].as_array().map(|_| joined(&d["image/png"])))
                        {
                            Some(Output { kind: "image/png".into(), text: png.replace('\n', "") })
                        } else if !d["text/html"].is_null() {
                            Some(Output { kind: "text/html".into(), text: joined(&d["text/html"]) })
                        } else {
                            Some(Output { kind: "result".into(), text: joined(&d["text/plain"]) })
                        }
                    }
                    Some("error") => Some(Output {
                        kind: "error".into(),
                        text: strip_ansi(
                            &o["traceback"]
                                .as_array()
                                .map(|t| t.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join("\n"))
                                .unwrap_or_else(|| {
                                    format!(
                                        "{}: {}",
                                        o["ename"].as_str().unwrap_or(""),
                                        o["evalue"].as_str().unwrap_or("")
                                    )
                                }),
                        ),
                    }),
                    _ => None,
                })
                .collect();
            Cell {
                kind: c["cell_type"].as_str().unwrap_or("code").into(),
                source: joined(&c["source"]),
                outputs,
                count: c["execution_count"].as_u64(),
            }
        })
        .collect();
    Ok((cells, lang))
}

fn lines_of(s: &str) -> Value {
    let mut v: Vec<Value> = s.split_inclusive('\n').map(|l| json!(l)).collect();
    if v.is_empty() {
        v.push(json!(""));
    }
    json!(v)
}

pub fn notebook_write(original: &str, cells: &[Cell]) -> Result<String, String> {
    let mut v: Value = if original.trim().is_empty() {
        json!({"cells": [], "metadata": {"kernelspec": {"display_name": "Python 3", "language": "python", "name": "python3"}, "language_info": {"name": "python"}}, "nbformat": 4, "nbformat_minor": 5})
    } else {
        serde_json::from_str(original).map_err(|e| e.to_string())?
    };
    let old = v["cells"].as_array().cloned().unwrap_or_default();
    let out: Vec<Value> = cells.iter().enumerate().map(|(i, c)| {
        let mut base = old.get(i).cloned().filter(|o| o["cell_type"] == c.kind.as_str()).unwrap_or_else(|| json!({"metadata": {}}));
        base["cell_type"] = json!(c.kind);
        base["source"] = lines_of(&c.source);
        if c.kind == "code" {
            base["execution_count"] = json!(c.count);
            base["outputs"] = json!(c.outputs.iter().map(|o| match o.kind.as_str() {
                "stdout" | "stderr" => json!({"output_type": "stream", "name": o.kind, "text": lines_of(&o.text)}),
                "error" => json!({"output_type": "error", "ename": "Error", "evalue": o.text.lines().last().unwrap_or(""), "traceback": o.text.lines().collect::<Vec<_>>()}),
                "image/png" => json!({"output_type": "display_data", "metadata": {}, "data": {"image/png": o.text}}),
                "text/html" => json!({"output_type": "display_data", "metadata": {}, "data": {"text/html": lines_of(&o.text)}}),
                _ => json!({"output_type": "execute_result", "metadata": {}, "execution_count": c.count, "data": {"text/plain": lines_of(&o.text)}}),
            }).collect::<Vec<_>>());
        } else if let Some(o) = base.as_object_mut() {
            o.remove("outputs");
            o.remove("execution_count");
        }
        base
    }).collect();
    v["cells"] = json!(out);
    serde_json::to_string_pretty(&v).map(|s| s + "\n").map_err(|e| e.to_string())
}

const RUNNER: &str = r#"
import sys, json, io, ast, traceback, contextlib, base64, subprocess
cells = json.load(sys.stdin)
g = {'__name__': '__main__'}
res = []
def prep(src):
    out = []
    for line in src.split('\n'):
        s = line.lstrip()
        ind = line[:len(line) - len(s)]
        if s.startswith('!'):
            out.append(ind + 'subprocess.run(' + repr(s[1:]) + ', shell=True)')
        elif s.startswith('%'):
            out.append(ind + 'pass')
        else:
            out.append(line)
    return '\n'.join(out)
g['subprocess'] = subprocess
try:
    import matplotlib
    matplotlib.use('Agg')
except Exception:
    pass
for i, src in enumerate(cells):
    out, err = io.StringIO(), io.StringIO()
    r = {'outputs': [], 'ok': True}
    try:
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            tree = ast.parse(prep(src))
            last = None
            if tree.body and isinstance(tree.body[-1], ast.Expr):
                last = ast.Expression(tree.body.pop().value)
            exec(compile(tree, '<cell %d>' % (i + 1), 'exec'), g)
            val = eval(compile(last, '<cell %d>' % (i + 1), 'eval'), g) if last is not None else None
            if val is not None:
                html = getattr(val, '_repr_html_', None)
                r['value'] = {'kind': 'text/html', 'text': html()} if callable(html) else {'kind': 'result', 'text': repr(val)}
            if 'matplotlib.pyplot' in sys.modules:
                plt = sys.modules['matplotlib.pyplot']
                for n in plt.get_fignums():
                    b = io.BytesIO()
                    plt.figure(n).savefig(b, format='png', bbox_inches='tight')
                    r['outputs'].append({'kind': 'image/png', 'text': base64.b64encode(b.getvalue()).decode()})
                plt.close('all')
    except BaseException:
        r['ok'] = False
        err.write(traceback.format_exc())
    pre = []
    if out.getvalue():
        pre.append({'kind': 'stdout', 'text': out.getvalue()})
    if err.getvalue():
        pre.append({'kind': 'error' if not r['ok'] else 'stderr', 'text': err.getvalue()})
    r['outputs'] = pre + r['outputs']
    if 'value' in r:
        r['outputs'].append(r.pop('value'))
    res.append(r)
    if not r['ok']:
        break
sys.__stdout__.write('\x00CODEXA\x00' + json.dumps(res))
"#;

#[derive(Deserialize, Serialize, Debug)]
pub struct CellResult {
    pub outputs: Vec<Output>,
    pub ok: bool,
}

pub fn notebook_run(python: &str, cwd: &Path, sources: &[String]) -> Result<Vec<CellResult>, String> {
    let mut cmd = Command::new(python);
    cmd.arg("-c").arg(RUNNER).current_dir(cwd).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    for (k, _) in std::env::vars() {
        if crate::process::is_secret(&k) {
            cmd.env_remove(k);
        }
    }
    let mut child = cmd.spawn().map_err(|e| format!("{python}: {e}"))?;
    if let Some(mut w) = child.stdin.take() {
        w.write_all(serde_json::to_string(sources).map_err(|e| e.to_string())?.as_bytes())
            .map_err(|e| e.to_string())?;
    }
    let o = child.wait_with_output().map_err(|e| e.to_string())?;
    let stdout = String::from_utf8_lossy(&o.stdout);
    let Some(i) = stdout.rfind("\0CODEXA\0") else {
        return Err(format!("the notebook runner failed: {}", String::from_utf8_lossy(&o.stderr)));
    };
    serde_json::from_str(&stdout[i + 8..]).map_err(|e| e.to_string())
}

const GENERATED_DIRS: &[&str] = &[
    "target",
    "build",
    "dist",
    "out",
    "generated",
    "gen",
    "obj",
    "lib",
    ".dart_tool",
    "__generated__",
    "generated-sources",
    "generated-test-sources",
    "kapt",
    "ksp",
    "bin",
];
const SIDE_SUFFIXES: &[&str] = &[
    "_pb2.py",
    "_pb2_grpc.py",
    "_pb2.pyi",
    ".pb.go",
    "_grpc.pb.go",
    ".pb.cc",
    ".pb.h",
    "_pb.js",
    "_pb.d.ts",
    ".g.dart",
    ".freezed.dart",
    ".Designer.cs",
    ".designer.cs",
    ".g.cs",
    ".g.i.cs",
    ".generated.ts",
    ".generated.tsx",
    ".tab.c",
    ".tab.h",
];

pub fn generated_for(root: &Path, source: &Path) -> Vec<PathBuf> {
    let Some(stem) = source.file_stem().and_then(|s| s.to_str()) else { return Vec::new() };
    let stem_l = stem.to_lowercase();
    let cap =
        stem.chars().next().map(|c| c.to_uppercase().collect::<String>() + &stem[c.len_utf8()..]).unwrap_or_default();
    let prefixed = [
        format!("ui_{stem_l}."),
        format!("dagger{}", stem_l),
        format!("{}outerclass", stem_l),
        format!("{stem_l}_"),
        format!("{stem_l}impl."),
        format!("{stem_l}builder."),
    ];
    let mut out = Vec::new();
    for e in crate::walkdir::WalkDir::new(root)
        .max_depth(14)
        .into_iter()
        .filter_entry(|e| {
            !matches!(e.file_name().to_str(), Some("node_modules" | ".git" | ".venv" | "venv" | ".idea" | ".gradle"))
        })
        .flatten()
    {
        if !e.file_type().is_file() || e.path() == source {
            continue;
        }
        let name = e.file_name().to_string_lossy();
        let nl = name.to_lowercase();
        let in_gen = e
            .path()
            .strip_prefix(root)
            .map(|r| r.components().any(|c| GENERATED_DIRS.contains(&c.as_os_str().to_string_lossy().as_ref())))
            .unwrap_or(false);
        let same_stem = nl.starts_with(&format!("{stem_l}.")) || nl.starts_with(&format!("{stem_l}_"));
        let by_suffix = same_stem && !in_gen && SIDE_SUFFIXES.iter().any(|s| name.ends_with(s));
        let by_dir = in_gen
            && (same_stem
                || prefixed.iter().any(|p| nl.starts_with(p.as_str()))
                || name.starts_with(&format!("{cap}_")));
        if by_suffix || by_dir {
            out.push(e.into_path());
            if out.len() >= 40 {
                break;
            }
        }
    }
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cargo_feature_commands() {
        let dir = std::env::temp_dir().join(format!("cascade-ide-extras-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("Cargo.toml"), "[package]\nname = \"x\"\n[dependencies]\nserde = { version = \"1\", optional = true }\n[features]\ndefault = [\"fast\"]\nfast = []\n\"with-io\" = [\"dep:serde\"]\n").unwrap();
        assert_eq!(cargo_features(&dir), vec!["default", "fast", "with-io", "serde"]);
        assert_eq!(
            rust_command("build", &["fast".into(), "with-io".into()], false, true, None).unwrap(),
            "cargo build --features fast,with-io --no-default-features"
        );
        assert_eq!(rust_command("expand", &[], false, false, Some("foo::bar")).unwrap(), "cargo expand foo::bar");
        assert!(rust_command("build", &["a;rm".into()], false, false, None).is_err());
        assert!(rust_command("expand", &[], false, false, Some("x; y")).is_err());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn unused_deps_found() {
        let dir = std::env::temp_dir().join(format!("cascade-ide-unused-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(
            dir.join("Cargo.toml"),
            "[package]\nname = \"x\"\n[dependencies]\nserde = \"1\"\nregex = \"1\"\nserde_json = \"1\"\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("src/main.rs"),
            "use serde::Serialize;\nfn main() { let _ = serde_json::json!({}); }\n",
        )
        .unwrap();
        let u = unused_dependencies(&dir);
        assert_eq!(u.iter().map(|d| d.name.as_str()).collect::<Vec<_>>(), vec!["regex"]);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn notebook_roundtrip() {
        let nb = r##"{"cells":[{"cell_type":"markdown","metadata":{},"source":["# T\n"]},{"cell_type":"code","metadata":{"x":1},"execution_count":1,"source":["print(1)\n","2"],"outputs":[{"output_type":"stream","name":"stdout","text":["1\n"]},{"output_type":"execute_result","execution_count":1,"metadata":{},"data":{"text/plain":["2"]}}]}],"metadata":{"kernelspec":{"language":"python"}},"nbformat":4,"nbformat_minor":5}"##;
        let (cells, lang) = notebook_read(nb).unwrap();
        assert_eq!(lang, "python");
        assert_eq!(cells[1].source, "print(1)\n2");
        assert_eq!(cells[1].outputs.len(), 2);
        let out = notebook_write(nb, &cells).unwrap();
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["cells"][1]["metadata"]["x"], 1);
        assert_eq!(v["cells"][1]["outputs"][0]["text"][0], "1\n");
    }

    #[test]
    fn keygen_validates() {
        assert!(ssh_keygen_command("../x", "ed25519", "").is_err());
        assert!(ssh_keygen_command("k", "dsa", "").is_err());
    }

    #[test]
    fn finds_generated_files() {
        let dir = std::env::temp_dir().join(format!("cascade-ide-gen-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("proto")).unwrap();
        std::fs::create_dir_all(dir.join("dist/src")).unwrap();
        std::fs::write(dir.join("proto/user.proto"), "").unwrap();
        std::fs::write(dir.join("proto/user_pb2.py"), "").unwrap();
        std::fs::write(dir.join("proto/user.md"), "").unwrap();
        std::fs::write(dir.join("dist/src/user.js"), "").unwrap();
        let g = generated_for(&dir, &dir.join("proto/user.proto"));
        let names: Vec<String> = g.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(names, vec!["user.js", "user_pb2.py"]);
        std::fs::remove_dir_all(&dir).ok();
    }
}
