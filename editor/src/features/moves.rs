//! Moving files and Rust modules with the imports and `mod` declarations that point at them.

use regex::Regex;
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};

type Source = (PathBuf, &'static crate::lang::Language, String);

fn norm(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            o => out.push(o),
        }
    }
    out
}

fn relative(from_dir: &Path, to: &Path) -> String {
    let a: Vec<_> = from_dir.components().collect();
    let b: Vec<_> = to.components().collect();
    let common = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let mut parts: Vec<String> = std::iter::repeat_n("..".to_string(), a.len() - common).collect();
    parts.extend(b[common..].iter().map(|c| c.as_os_str().to_string_lossy().into_owned()));
    let s = parts.join("/");
    if s.starts_with("..") { s } else { format!("./{s}") }
}

pub struct Mover<'a> {
    root: &'a Path,
    moves: Vec<(PathBuf, PathBuf)>,
    files: std::collections::HashSet<PathBuf>,
}

impl<'a> Mover<'a> {
    pub fn new(root: &'a Path, from: &Path, to: &Path, sources: &[Source]) -> Mover<'a> {
        let files: std::collections::HashSet<PathBuf> = sources.iter().map(|s| s.0.clone()).collect();
        let mut moves = Vec::new();
        for f in &files {
            if f == from {
                moves.push((f.clone(), to.to_path_buf()));
            } else if let Ok(rest) = f.strip_prefix(from) {
                moves.push((f.clone(), to.join(rest)));
            }
        }
        Mover { root, moves, files }
    }

    fn new_path(&self, p: &Path) -> PathBuf {
        self.moves.iter().find(|(o, _)| o == p).map(|(_, n)| n.clone()).unwrap_or_else(|| p.to_path_buf())
    }

    fn moved(&self, p: &Path) -> bool {
        self.moves.iter().any(|(o, _)| o == p)
    }

    fn resolve_js(&self, dir: &Path, spec: &str) -> Option<PathBuf> {
        if !spec.starts_with('.') {
            return None;
        }
        let base = norm(&dir.join(spec));
        let exts = ["", ".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs", ".vue", ".svelte", ".css", ".scss", ".json"];
        let mut cands: Vec<PathBuf> = exts.iter().map(|e| PathBuf::from(format!("{}{e}", base.display()))).collect();
        let stripped = base.to_string_lossy().trim_end_matches(".js").to_string();
        cands.extend([".ts", ".tsx"].iter().map(|e| PathBuf::from(format!("{stripped}{e}"))));
        cands.extend(["index.ts", "index.tsx", "index.js", "index.jsx"].iter().map(|i| base.join(i)));
        cands.into_iter().find(|c| self.files.contains(c))
    }

    fn js_spec(&self, spec: &str, target_old: &Path, from_new_dir: &Path) -> String {
        let target = self.new_path(target_old);
        let had_ext = Path::new(spec).extension().is_some_and(|e| {
            ["ts", "tsx", "js", "jsx", "mjs", "cjs", "vue", "svelte", "css", "scss", "json"]
                .contains(&e.to_string_lossy().as_ref())
        });
        let via_index = target.file_stem().is_some_and(|s| s == "index") && !spec.ends_with("index") && !had_ext;
        let t = if via_index {
            target.parent().map(Path::to_path_buf).unwrap_or(target.clone())
        } else if had_ext {
            let e = Path::new(spec).extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default();
            target.with_extension(e)
        } else {
            target.with_extension("")
        };
        relative(from_new_dir, &t)
    }

    fn py_module(&self, p: &Path) -> Option<String> {
        let roots = [self.root.to_path_buf(), self.root.join("src"), self.root.join("lib")];
        let r = roots.iter().filter(|r| p.starts_with(r)).max_by_key(|r| r.components().count())?;
        let rel = p.strip_prefix(r).ok()?.with_extension("");
        let mut parts: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
        if parts.last().is_some_and(|l| l == "__init__") {
            parts.pop();
        }
        (!parts.is_empty()).then(|| parts.join("."))
    }

    pub fn plan(&self, sources: &[Source]) -> HashMap<PathBuf, String> {
        let js = Regex::new(r#"((?:import\s[^'"]*?from\s*|import\s*\(\s*|import\s+|require\s*\(\s*|export\s[^'"]*?from\s*)['"])([^'"]+)(['"])"#).unwrap();
        let py_mods: Vec<(String, String)> = self
            .moves
            .iter()
            .filter(|(o, _)| o.extension().is_some_and(|e| e == "py"))
            .filter_map(|(o, n)| Some((self.py_module(o)?, self.py_module(n)?)))
            .filter(|(a, b)| a != b)
            .collect();
        let java_moves: Vec<(String, String)> = self
            .moves
            .iter()
            .filter(|(o, _)| o.extension().is_some_and(|e| e == "java" || e == "kt"))
            .filter_map(|(o, n)| Some((self.jvm_fqn(o, sources)?, self.jvm_fqn_new(o, n, sources)?)))
            .filter(|(a, b)| a != b)
            .collect();
        let go_moves: Vec<(String, String)> = self.go_moves();
        let rust = self.rust_moves();
        let py_res: Vec<(Regex, Regex, &String)> = py_mods
            .iter()
            .map(|(old, new)| {
                (
                    Regex::new(&format!(r"(?m)^(\s*(?:from|import)\s+){}(\b[\w.]*)", regex::escape(old))).unwrap(),
                    Regex::new(&format!(r"\b{}\.", regex::escape(old))).unwrap(),
                    new,
                )
            })
            .collect();
        let java_res: Vec<(Regex, &String)> = java_moves
            .iter()
            .map(|(old, new)| (Regex::new(&format!(r"\b{}\b", regex::escape(old))).unwrap(), new))
            .collect();
        let rust_res: Vec<(Regex, &String)> = rust
            .paths
            .iter()
            .map(|(old, new)| (Regex::new(&format!(r"\b{}\b", regex::escape(old))).unwrap(), new))
            .collect();
        let py_rel = Regex::new(r"(?m)^(\s*from\s+)(\.+)([\w.]*)(\s+import\b)").unwrap();
        let pkg_re = Regex::new(r"(?m)^(\s*package\s+)[\w.]+").unwrap();
        let go_pkg = Regex::new(r"(?m)^package\s+(\w+)").unwrap();
        let inc = Regex::new(r#"(?m)^(\s*#\s*include\s*")([^"]+)(")"#).unwrap();
        let mut out = HashMap::new();
        for (path, lang, text) in sources {
            let new_path = self.new_path(path);
            let old_dir = path.parent().unwrap_or(self.root).to_path_buf();
            let new_dir = new_path.parent().unwrap_or(self.root).to_path_buf();
            let mut t = text.clone();
            let id = lang.id.as_str();
            if id.starts_with("javascript") || id.starts_with("typescript") || matches!(id, "vue" | "svelte" | "astro")
            {
                t = js
                    .replace_all(&t, |c: &regex::Captures| {
                        let spec = &c[2];
                        match self.resolve_js(&old_dir, spec) {
                            Some(target) if self.moved(&target) || self.moved(path) => {
                                format!("{}{}{}", &c[1], self.js_spec(spec, &target, &new_dir), &c[3])
                            }
                            _ => c[0].to_string(),
                        }
                    })
                    .into_owned();
            }
            if id == "python" {
                for (re, dotted, new) in &py_res {
                    t = re.replace_all(&t, |c: &regex::Captures| format!("{}{new}{}", &c[1], &c[2])).into_owned();
                    t = dotted.replace_all(&t, format!("{new}.").as_str()).into_owned();
                }
                if self.moved(path) {
                    t = py_rel
                        .replace_all(&t, |c: &regex::Captures| {
                            let mut base = old_dir.clone();
                            for _ in 1..c[2].len() {
                                base.pop();
                            }
                            let target = if c[3].is_empty() {
                                base.join("__init__.py")
                            } else {
                                base.join(format!("{}.py", c[3].replace('.', "/")))
                            };
                            let target = if self.files.contains(&target) {
                                target
                            } else {
                                base.join(c[3].replace('.', "/")).join("__init__.py")
                            };
                            match self.py_module(&self.new_path(&target)) {
                                Some(m) if !self.moved(&target) => format!("{}{m}{}", &c[1], &c[4]),
                                _ => c[0].to_string(),
                            }
                        })
                        .into_owned();
                }
            }
            if matches!(id, "java" | "kotlin") {
                for (re, new) in &java_res {
                    t = re.replace_all(&t, new.as_str()).into_owned();
                }
                if self.moved(path)
                    && let Some(pkg) = self.package_for(&new_path)
                {
                    if pkg_re.is_match(&t) {
                        t = pkg_re.replace(&t, format!("${{1}}{pkg}").as_str()).into_owned();
                    } else if !pkg.is_empty() {
                        t = format!("package {pkg}{}\n\n{t}", if id == "java" { ";" } else { "" });
                    }
                }
            }
            if id == "go" {
                for (old, new) in &go_moves {
                    t = t.replace(&format!("\"{old}\""), &format!("\"{new}\""));
                }
                if self.moved(path) && new_dir != old_dir {
                    let pkg =
                        new_dir.file_name().map(|n| n.to_string_lossy().replace(['-', '.'], "_")).unwrap_or_default();
                    if let Some(c) = go_pkg.captures(&t)
                        && &c[1] != "main"
                        && !pkg.is_empty()
                    {
                        t = go_pkg.replace(&t, format!("package {pkg}").as_str()).into_owned();
                    }
                }
            }
            if id == "rust" {
                for (re, new) in &rust_res {
                    t = re.replace_all(&t, new.as_str()).into_owned();
                }
                if let Some(changes) = rust.decls.get(path) {
                    for (old, new) in changes {
                        let re = Regex::new(&format!(
                            r"(?m)^(\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+){}(\s*;)",
                            regex::escape(old)
                        ))
                        .unwrap();
                        t = match new {
                            Some(n) => re.replace_all(&t, format!("${{1}}{n}${{2}}").as_str()).into_owned(),
                            None => re.replace_all(&t, "").into_owned(),
                        };
                    }
                }
                if let Some(adds) = rust.adds.get(path) {
                    for a in adds {
                        t = format!("mod {a};\n{t}");
                    }
                }
            }
            if matches!(id, "c" | "cpp" | "objective-c" | "objective-cpp") {
                t = inc
                    .replace_all(&t, |c: &regex::Captures| {
                        let target = norm(&old_dir.join(&c[2]));
                        if self.files.contains(&target) && (self.moved(&target) || self.moved(path)) {
                            format!(
                                "{}{}{}",
                                &c[1],
                                relative(&new_dir, &self.new_path(&target)).trim_start_matches("./"),
                                &c[3]
                            )
                        } else {
                            c[0].to_string()
                        }
                    })
                    .into_owned();
            }
            if &t != text || new_path != *path {
                out.insert(new_path, t);
            }
        }
        out
    }

    fn package_for(&self, p: &Path) -> Option<String> {
        let rel = p.parent()?.strip_prefix(self.root).ok()?.to_string_lossy().replace('\\', "/");
        let pkg = ["src/main/java/", "src/main/kotlin/", "src/test/java/", "src/test/kotlin/", "src/"]
            .iter()
            .find_map(|pre| rel.strip_prefix(pre).map(String::from))
            .unwrap_or(rel);
        Some(pkg.replace('/', "."))
    }

    fn jvm_fqn(&self, p: &Path, sources: &[Source]) -> Option<String> {
        let text = &sources.iter().find(|s| s.0 == p)?.2;
        let pkg = Regex::new(r"(?m)^\s*package\s+([\w.]+)")
            .unwrap()
            .captures(text)
            .map(|c| c[1].to_string())
            .unwrap_or_default();
        let name = p.file_stem()?.to_string_lossy().into_owned();
        Some(if pkg.is_empty() { name } else { format!("{pkg}.{name}") })
    }

    fn jvm_fqn_new(&self, _old: &Path, new: &Path, _sources: &[Source]) -> Option<String> {
        let pkg = self.package_for(new)?;
        let name = new.file_stem()?.to_string_lossy().into_owned();
        Some(if pkg.is_empty() { name } else { format!("{pkg}.{name}") })
    }

    fn go_moves(&self) -> Vec<(String, String)> {
        let Some(module) = std::fs::read_to_string(self.root.join("go.mod"))
            .ok()
            .and_then(|t| t.lines().find_map(|l| l.strip_prefix("module ").map(|m| m.trim().to_string())))
        else {
            return Vec::new();
        };
        let mut out: Vec<(String, String)> = self
            .moves
            .iter()
            .filter(|(o, _)| o.extension().is_some_and(|e| e == "go"))
            .filter_map(|(o, n)| {
                let od = o.parent()?.strip_prefix(self.root).ok()?.to_string_lossy().replace('\\', "/");
                let nd = n.parent()?.strip_prefix(self.root).ok()?.to_string_lossy().replace('\\', "/");
                (od != nd).then(|| {
                    (
                        format!("{module}/{od}").trim_end_matches('/').to_string(),
                        format!("{module}/{nd}").trim_end_matches('/').to_string(),
                    )
                })
            })
            .collect();
        out.sort();
        out.dedup();
        out
    }

    fn rust_moves(&self) -> RustMoves {
        let mut r = RustMoves::default();
        for (o, n) in self.moves.iter().filter(|(o, _)| o.extension().is_some_and(|e| e == "rs")) {
            let (Some(om), Some(nm)) = (rust_mod_path(self.root, o), rust_mod_path(self.root, n)) else { continue };
            if om == nm {
                continue;
            }
            r.paths.push((format!("crate::{om}"), format!("crate::{nm}")));
            let (Some(op), Some(np)) = (rust_parent_file(o, &self.files), rust_parent_file_new(n)) else { continue };
            let oname = o.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            let nname = n.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            let np_old = self.moves.iter().find(|(_, x)| *x == np).map(|(a, _)| a.clone()).unwrap_or(np.clone());
            if op == np_old {
                r.decls.entry(op).or_default().push((oname, Some(nname)));
            } else {
                r.decls.entry(op).or_default().push((oname, None));
                r.adds.entry(np_old).or_default().push(nname);
            }
        }
        r
    }
}

#[derive(Default)]
struct RustMoves {
    paths: Vec<(String, String)>,
    decls: HashMap<PathBuf, Vec<(String, Option<String>)>>,
    adds: HashMap<PathBuf, Vec<String>>,
}

pub fn rust_mod_path(root: &Path, p: &Path) -> Option<String> {
    let mut d = p.parent();
    let mut src = None;
    while let Some(x) = d {
        if x.join("Cargo.toml").exists() || x == root {
            src = Some(x.join("src"));
            break;
        }
        d = x.parent();
    }
    let rel = p.strip_prefix(src?).ok()?.with_extension("");
    let parts: Vec<String> = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .filter(|c| !matches!(c.as_str(), "mod" | "lib" | "main"))
        .collect();
    (!parts.is_empty()).then(|| parts.join("::"))
}

fn rust_parent_file(p: &Path, files: &std::collections::HashSet<PathBuf>) -> Option<PathBuf> {
    let dir = p.parent()?;
    ["mod.rs", "lib.rs", "main.rs"].iter().map(|f| dir.join(f)).find(|f| files.contains(f) && f != p).or_else(|| {
        let parent_rs = PathBuf::from(format!("{}.rs", dir.display()));
        files.contains(&parent_rs).then_some(parent_rs)
    })
}

fn rust_parent_file_new(p: &Path) -> Option<PathBuf> {
    let dir = p.parent()?;
    ["mod.rs", "lib.rs", "main.rs"]
        .iter()
        .map(|f| dir.join(f))
        .find(|f| f.exists())
        .or_else(|| Some(PathBuf::from(format!("{}.rs", dir.display()))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lang::for_path;

    #[test]
    fn rewrites_imports_for_moves() {
        let root = std::env::temp_dir().join(format!("cascade-ide-move-{}", std::process::id()));
        let s = |p: &str, t: &str| (root.join(p), for_path(Path::new(p)).unwrap(), t.to_string());
        let sources = vec![
            s("src/app.ts", "import { a } from './util/a';\nimport b from \"./util/b.js\";\n"),
            s("src/util/a.ts", "import { c } from '../core/c';\nexport const a = 1;\n"),
            s("src/util/b.ts", ""),
            s("src/core/c.ts", "export const c = 2;\n"),
            s("pkg/tools.py", "from .helpers import go\n"),
            s("pkg/helpers.py", ""),
            s("main.py", "import pkg.tools\nfrom pkg.tools import x\npkg.tools.run()\n"),
        ];
        let from = root.join("src/util/a.ts");
        let to = root.join("src/shared/alpha.ts");
        let m = Mover::new(&root, &from, &to, &sources);
        let out = m.plan(&sources);
        assert_eq!(
            out[&root.join("src/app.ts")],
            "import { a } from './shared/alpha';\nimport b from \"./util/b.js\";\n"
        );
        assert_eq!(out[&to], "import { c } from '../core/c';\nexport const a = 1;\n");
        let m = Mover::new(&root, &root.join("src/util"), &root.join("src/lib/util"), &sources);
        let out = m.plan(&sources);
        assert_eq!(
            out[&root.join("src/app.ts")],
            "import { a } from './lib/util/a';\nimport b from \"./lib/util/b.js\";\n"
        );
        assert_eq!(out[&root.join("src/lib/util/a.ts")], "import { c } from '../../core/c';\nexport const a = 1;\n");
        let m = Mover::new(&root, &root.join("pkg/tools.py"), &root.join("pkg/cli/tools.py"), &sources);
        let out = m.plan(&sources);
        assert_eq!(
            out[&root.join("main.py")],
            "import pkg.cli.tools\nfrom pkg.cli.tools import x\npkg.cli.tools.run()\n"
        );
        assert_eq!(out[&root.join("pkg/cli/tools.py")], "from pkg.helpers import go\n");
    }
}
