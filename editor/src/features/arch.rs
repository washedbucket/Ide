//! Architecture rules: the import graph of a project, its cycles (Tarjan's algorithm) and the rules about which
//! folders may depend on which.

use crate::lang::analyze::analyze;
use crate::lang::{Language, SymKind};
use regex::Regex;
use serde::Serialize;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

type Source = (PathBuf, &'static Language, String);

fn re(p: &'static str) -> Regex {
    Regex::new(p).expect("valid regex")
}

struct Patterns {
    py_import: Regex,
    py_from: Regex,
    js: Regex,
    rust_mod: Regex,
    rust_use: Regex,
    go_single: Regex,
    go_block: Regex,
    go_line: Regex,
    java: Regex,
    java_pkg: Regex,
    c_include: Regex,
    csharp_using: Regex,
    csharp_ns: Regex,
    php: Regex,
    ruby: Regex,
}

fn pats() -> &'static Patterns {
    static P: OnceLock<Patterns> = OnceLock::new();
    P.get_or_init(|| Patterns {
        py_import: re(r"(?m)^\s*import\s+([\w.]+(?:\s*,\s*[\w.]+)*)"),
        py_from: re(r"(?m)^\s*from\s+(\.*[\w.]*)\s+import\s+([\w*,\s()]+)"),
        js: re(r#"(?:import\s[^'"]*?from\s*|import\s*\(\s*|import\s+|require\s*\(\s*|export\s[^'"]*?from\s*)['"]([^'"]+)['"]"#),
        rust_mod: re(r"(?m)^\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+(\w+)\s*;"),
        rust_use: re(r"(?m)^\s*(?:pub(?:\([^)]*\))?\s+)?use\s+((?:crate|super|self)(?:::\w+)+)"),
        go_single: re(r#"(?m)^\s*import\s+(?:\w+\s+)?"([^"]+)""#),
        go_block: re(r"(?s)import\s*\((.*?)\)"),
        go_line: re(r#""([^"]+)""#),
        java: re(r"(?m)^\s*import\s+(?:static\s+)?([\w.]+)(?:\.\*)?\s*;?"),
        java_pkg: re(r"(?m)^\s*package\s+([\w.]+)"),
        c_include: re(r#"(?m)^\s*#\s*include\s*"([^"]+)""#),
        csharp_using: re(r"(?m)^\s*using\s+(?:static\s+)?([\w.]+)\s*;"),
        csharp_ns: re(r"(?m)^\s*namespace\s+([\w.]+)"),
        php: re(r#"(?m)(?:require|include)(?:_once)?\s*\(?\s*(?:__DIR__\s*\.\s*)?['"]([^'"]+)['"]|^\s*use\s+([\w\\]+)"#),
        ruby: re(r#"(?m)^\s*require_relative\s+['"]([^'"]+)['"]"#),
    })
}

struct Resolver<'a> {
    root: &'a Path,
    files: HashSet<PathBuf>,
    by_name: HashMap<String, Vec<PathBuf>>,
    java: HashMap<String, PathBuf>,
    csharp: HashMap<String, Vec<PathBuf>>,
    go_module: Option<(String, PathBuf)>,
    py_roots: Vec<PathBuf>,
}

impl<'a> Resolver<'a> {
    fn new(root: &'a Path, sources: &[Source]) -> Resolver<'a> {
        let p = pats();
        let mut by_name: HashMap<String, Vec<PathBuf>> = HashMap::new();
        let mut java = HashMap::new();
        let mut csharp: HashMap<String, Vec<PathBuf>> = HashMap::new();
        for (path, l, text) in sources {
            if let Some(n) = path.file_name() {
                by_name.entry(n.to_string_lossy().into_owned()).or_default().push(path.clone());
            }
            match l.id.as_str() {
                "java" | "kotlin" | "scala" | "groovy" => {
                    if let (Some(pkg), Some(stem)) = (p.java_pkg.captures(text), path.file_stem()) {
                        java.insert(format!("{}.{}", &pkg[1], stem.to_string_lossy()), path.clone());
                    }
                }
                "csharp" => {
                    for c in p.csharp_ns.captures_iter(text) {
                        csharp.entry(c[1].to_string()).or_default().push(path.clone());
                    }
                }
                _ => {}
            }
        }
        let go_module = std::fs::read_to_string(root.join("go.mod")).ok().and_then(|t| {
            t.lines().find_map(|l| l.strip_prefix("module ").map(|m| (m.trim().to_string(), root.to_path_buf())))
        });
        let py_roots = std::iter::once(root.to_path_buf())
            .chain([root.join("src"), root.join("lib"), root.join("app")].into_iter().filter(|p| p.is_dir()))
            .collect();
        Resolver {
            root,
            files: sources.iter().map(|s| s.0.clone()).collect(),
            by_name,
            java,
            csharp,
            go_module,
            py_roots,
        }
    }

    fn file(&self, p: PathBuf) -> Option<PathBuf> {
        let p = normalize(&p);
        self.files.contains(&p).then_some(p)
    }

    fn first(&self, candidates: impl IntoIterator<Item = PathBuf>) -> Option<PathBuf> {
        candidates.into_iter().find_map(|c| self.file(c))
    }

    fn imports(&self, path: &Path, lang: &Language, text: &str) -> Vec<PathBuf> {
        let p = pats();
        let dir = path.parent().unwrap_or(self.root);
        let mut out = Vec::new();
        match lang.id.as_str() {
            "python" => {
                let module = |m: &str, base: &Path| -> Vec<PathBuf> {
                    let rel = m.replace('.', "/");
                    vec![base.join(format!("{rel}.py")), base.join(&rel).join("__init__.py")]
                };
                for c in p.py_import.captures_iter(text) {
                    for m in c[1].split(',') {
                        let m = m.split_whitespace().next().unwrap_or("");
                        out.extend(self.py_roots.iter().find_map(|r| self.first(module(m, r))));
                    }
                }
                for c in p.py_from.captures_iter(text) {
                    let m = &c[1];
                    let dots = m.chars().take_while(|c| *c == '.').count();
                    let rest = &m[dots..];
                    let bases: Vec<PathBuf> = if dots > 0 {
                        let mut b = dir.to_path_buf();
                        for _ in 1..dots {
                            b = b.parent().map(Path::to_path_buf).unwrap_or(b);
                        }
                        vec![b]
                    } else {
                        self.py_roots.clone()
                    };
                    for b in &bases {
                        let found = if rest.is_empty() { None } else { self.first(module(rest, b)) };
                        match found {
                            Some(f) => {
                                out.push(f);
                                break;
                            }
                            None => {
                                let pkg = if rest.is_empty() { b.clone() } else { b.join(rest.replace('.', "/")) };
                                for name in c[2]
                                    .split(',')
                                    .map(|n| n.trim().trim_matches(['(', ')']).split_whitespace().next().unwrap_or(""))
                                {
                                    if let Some(f) = self.first(module(name, &pkg)) {
                                        out.push(f);
                                    }
                                }
                            }
                        }
                    }
                }
            }
            id if id.starts_with("javascript") || id.starts_with("typescript") || matches!(id, "vue" | "svelte") => {
                for c in p.js.captures_iter(text) {
                    let spec = &c[1];
                    let base = if spec.starts_with('.') {
                        dir.join(spec)
                    } else if let Some(r) = spec.strip_prefix("@/").or_else(|| spec.strip_prefix("~/")) {
                        self.root.join("src").join(r)
                    } else {
                        continue;
                    };
                    let exts = ["", ".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs", ".vue", ".svelte", ".d.ts"];
                    let mut cands: Vec<PathBuf> =
                        exts.iter().map(|e| PathBuf::from(format!("{}{e}", base.display()))).collect();
                    let stripped = base.to_string_lossy().trim_end_matches(".js").to_string();
                    cands.extend([".ts", ".tsx"].iter().map(|e| PathBuf::from(format!("{stripped}{e}"))));
                    cands.extend(
                        ["index.ts", "index.tsx", "index.js", "index.jsx", "index.mjs"].iter().map(|i| base.join(i)),
                    );
                    out.extend(self.first(cands));
                }
            }
            "rust" => {
                let own_dir = match path.file_name().and_then(|f| f.to_str()) {
                    Some("mod.rs" | "lib.rs" | "main.rs") => dir.to_path_buf(),
                    _ => dir.join(path.file_stem().unwrap_or_default()),
                };
                for c in p.rust_mod.captures_iter(text) {
                    out.extend(self.first([own_dir.join(format!("{}.rs", &c[1])), own_dir.join(&c[1]).join("mod.rs")]));
                }
                let crate_root = find_up(path, self.root, "Cargo.toml").map(|d| d.join("src"));
                for c in p.rust_use.captures_iter(text) {
                    let segs: Vec<&str> = c[1].split("::").collect();
                    let mut base = match segs[0] {
                        "crate" => match &crate_root {
                            Some(r) => r.clone(),
                            None => continue,
                        },
                        "super" => own_dir.parent().map(Path::to_path_buf).unwrap_or_default(),
                        _ => own_dir.clone(),
                    };
                    let mut hit = None;
                    for s in &segs[1..] {
                        if let Some(f) = self.first([base.join(format!("{s}.rs")), base.join(s).join("mod.rs")]) {
                            hit = Some(f);
                            base = base.join(s);
                        } else {
                            break;
                        }
                    }
                    out.extend(hit);
                }
            }
            "go" => {
                let mut specs: Vec<String> = p.go_single.captures_iter(text).map(|c| c[1].to_string()).collect();
                for b in p.go_block.captures_iter(text) {
                    specs.extend(p.go_line.captures_iter(&b[1]).map(|c| c[1].to_string()));
                }
                if let Some((module, mroot)) = &self.go_module {
                    for s in specs {
                        if let Some(rest) = s.strip_prefix(module.as_str()) {
                            let d = mroot.join(rest.trim_start_matches('/'));
                            if let Some(f) = self
                                .files
                                .iter()
                                .filter(|f| {
                                    f.parent() == Some(d.as_path()) && !f.to_string_lossy().ends_with("_test.go")
                                })
                                .min()
                            {
                                out.push(f.clone());
                            }
                        }
                    }
                }
            }
            "java" | "kotlin" | "scala" | "groovy" => {
                for c in p.java.captures_iter(text) {
                    if let Some(f) = self.java.get(&c[1]) {
                        out.push(f.clone());
                    }
                }
            }
            "csharp" => {
                for c in p.csharp_using.captures_iter(text) {
                    if let Some(fs) = self.csharp.get(&c[1]) {
                        out.extend(fs.iter().take(20).cloned());
                    }
                }
            }
            "c" | "cpp" | "objective-c" | "objective-cpp" => {
                for c in p.c_include.captures_iter(text) {
                    let inc = &c[1];
                    let local = self.first([
                        dir.join(inc),
                        self.root.join(inc),
                        self.root.join("include").join(inc),
                        self.root.join("src").join(inc),
                    ]);
                    out.extend(local.or_else(|| {
                        let name = Path::new(inc).file_name()?.to_string_lossy().into_owned();
                        self.by_name.get(&name).filter(|v| v.len() == 1).map(|v| v[0].clone())
                    }));
                }
            }
            "php" => {
                for c in p.php.captures_iter(text) {
                    if let Some(m) = c.get(1) {
                        out.extend(self.first([dir.join(m.as_str()), self.root.join(m.as_str())]));
                    } else if let Some(m) = c.get(2) {
                        let name = format!("{}.php", m.as_str().rsplit('\\').next().unwrap_or(""));
                        if let Some(v) = self.by_name.get(&name).filter(|v| v.len() == 1) {
                            out.push(v[0].clone());
                        }
                    }
                }
            }
            "ruby" => {
                for c in p.ruby.captures_iter(text) {
                    let f = &c[1];
                    out.extend(self.first([dir.join(format!("{f}.rb")), dir.join(f)]));
                }
            }
            _ => {}
        }
        out.retain(|f| f != path);
        out.sort();
        out.dedup();
        out
    }
}

fn find_up(from: &Path, root: &Path, marker: &str) -> Option<PathBuf> {
    let mut d = from.parent();
    while let Some(dir) = d {
        if dir.join(marker).exists() {
            return Some(dir.to_path_buf());
        }
        if dir == root {
            break;
        }
        d = dir.parent();
    }
    None
}

fn normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

#[derive(Debug, Serialize, Clone)]
pub struct Node {
    pub id: String,
    pub label: String,
    pub path: String,
    pub group: String,
    pub size: usize,
    pub fan_in: usize,
    pub fan_out: usize,
    pub instability: f32,
}

#[derive(Debug, Serialize, Clone, PartialEq)]
pub struct EdgeOut {
    pub from: String,
    pub to: String,
    pub weight: usize,
    pub cyclic: bool,
}

#[derive(Debug, Serialize)]
pub struct Graph {
    pub nodes: Vec<Node>,
    pub edges: Vec<EdgeOut>,
    pub cycles: Vec<Vec<String>>,
    pub violations: Vec<String>,
}

fn tarjan(n: usize, adj: &[Vec<usize>]) -> Vec<Vec<usize>> {
    struct S<'a> {
        adj: &'a [Vec<usize>],
        index: Vec<Option<usize>>,
        low: Vec<usize>,
        on: Vec<bool>,
        stack: Vec<usize>,
        next: usize,
        out: Vec<Vec<usize>>,
    }
    fn visit(s: &mut S, v: usize) {
        let mut work: Vec<(usize, usize)> = vec![(v, 0)];
        s.index[v] = Some(s.next);
        s.low[v] = s.next;
        s.next += 1;
        s.stack.push(v);
        s.on[v] = true;
        while let Some(&mut (u, ref mut i)) = work.last_mut() {
            if *i < s.adj[u].len() {
                let w = s.adj[u][*i];
                *i += 1;
                match s.index[w] {
                    None => {
                        s.index[w] = Some(s.next);
                        s.low[w] = s.next;
                        s.next += 1;
                        s.stack.push(w);
                        s.on[w] = true;
                        work.push((w, 0));
                    }
                    Some(iw) if s.on[w] => s.low[u] = s.low[u].min(iw),
                    _ => {}
                }
            } else {
                work.pop();
                if let Some(&(p, _)) = work.last() {
                    s.low[p] = s.low[p].min(s.low[u]);
                }
                if Some(s.low[u]) == s.index[u] {
                    let mut comp = Vec::new();
                    while let Some(w) = s.stack.pop() {
                        s.on[w] = false;
                        comp.push(w);
                        if w == u {
                            break;
                        }
                    }
                    if comp.len() > 1 || s.adj[u].contains(&u) {
                        s.out.push(comp);
                    }
                }
            }
        }
    }
    let mut s = S {
        adj,
        index: vec![None; n],
        low: vec![0; n],
        on: vec![false; n],
        stack: Vec::new(),
        next: 0,
        out: Vec::new(),
    };
    for v in 0..n {
        if s.index[v].is_none() {
            visit(&mut s, v);
        }
    }
    s.out
}

pub fn file_edges(root: &Path, sources: &[Source]) -> Vec<(PathBuf, PathBuf)> {
    let r = Resolver::new(root, sources);
    sources.iter().flat_map(|(p, l, t)| r.imports(p, l, t).into_iter().map(move |to| (p.clone(), to))).collect()
}

#[derive(serde::Deserialize, Clone, Debug)]
pub struct Rule {
    pub from: String,
    pub deny: String,
}

pub fn graph(root: &Path, sources: &[Source], level: &str, rules: &[Rule]) -> Graph {
    let edges = file_edges(root, sources);
    let key = |p: &Path| -> String {
        let rel = p.strip_prefix(root).unwrap_or(p).to_string_lossy().replace('\\', "/");
        match level {
            "folder" => rel.rsplit_once('/').map_or(".".to_string(), |(d, _)| d.to_string()),
            "top" => rel.split('/').next().filter(|_| rel.contains('/')).unwrap_or(".").to_string(),
            _ => rel,
        }
    };
    let mut ids: BTreeMap<String, (usize, String)> = BTreeMap::new();
    for (p, _, t) in sources {
        let k = key(p);
        let e = ids.entry(k).or_insert((0, p.to_string_lossy().into_owned()));
        e.0 += t.lines().count();
    }
    let names: Vec<String> = ids.keys().cloned().collect();
    let index: HashMap<&str, usize> = names.iter().enumerate().map(|(i, n)| (n.as_str(), i)).collect();
    let mut w: BTreeMap<(usize, usize), usize> = BTreeMap::new();
    for (a, b) in &edges {
        let (ka, kb) = (key(a), key(b));
        if ka == kb {
            continue;
        }
        if let (Some(&x), Some(&y)) = (index.get(ka.as_str()), index.get(kb.as_str())) {
            *w.entry((x, y)).or_default() += 1;
        }
    }
    let mut adj = vec![Vec::new(); names.len()];
    for &(x, y) in w.keys() {
        adj[x].push(y);
    }
    let sccs = tarjan(names.len(), &adj);
    let comp_of: HashMap<usize, usize> =
        sccs.iter().enumerate().flat_map(|(ci, c)| c.iter().map(move |&v| (v, ci))).collect();
    let mut fan_in = vec![0; names.len()];
    let mut fan_out = vec![0; names.len()];
    for &(x, y) in w.keys() {
        fan_out[x] += 1;
        fan_in[y] += 1;
    }
    let nodes = names
        .iter()
        .enumerate()
        .map(|(i, n)| {
            let (size, path) = &ids[n];
            let group = n.rsplit_once('/').map_or(".".to_string(), |(d, _)| d.to_string());
            let total = fan_in[i] + fan_out[i];
            Node {
                id: n.clone(),
                label: n.rsplit('/').next().unwrap_or(n).to_string(),
                path: path.clone(),
                group,
                size: *size,
                fan_in: fan_in[i],
                fan_out: fan_out[i],
                instability: if total == 0 { 0.0 } else { fan_out[i] as f32 / total as f32 },
            }
        })
        .collect();
    let edges_out: Vec<EdgeOut> = w
        .iter()
        .map(|(&(x, y), &n)| EdgeOut {
            from: names[x].clone(),
            to: names[y].clone(),
            weight: n,
            cyclic: comp_of.get(&x).is_some_and(|c| comp_of.get(&y) == Some(c)),
        })
        .collect();
    let cycles = sccs.iter().map(|c| c.iter().map(|&i| names[i].clone()).collect()).collect();
    let mut violations = Vec::new();
    for rule in rules {
        let (Ok(f), Ok(d)) = (glob_re(&rule.from), glob_re(&rule.deny)) else { continue };
        for e in &edges_out {
            if f.is_match(&e.from) && d.is_match(&e.to) {
                violations
                    .push(format!("{} depends on {} (rule: {} must not use {})", e.from, e.to, rule.from, rule.deny));
            }
        }
    }
    Graph { nodes, edges: edges_out, cycles, violations }
}

fn glob_re(g: &str) -> Result<Regex, regex::Error> {
    let mut s = String::from("^");
    for c in g.chars() {
        match c {
            '*' => s.push_str(".*"),
            '?' => s.push('.'),
            c => s.push_str(&regex::escape(&c.to_string())),
        }
    }
    s.push('$');
    Regex::new(&s)
}

#[derive(Debug, Serialize)]
pub struct ClassBox {
    pub name: String,
    pub kind: String,
    pub path: String,
    pub line: u32,
    pub members: Vec<String>,
    pub supers: Vec<String>,
}

pub fn classes(sources: &[Source], limit: usize) -> Vec<ClassBox> {
    let mut out = Vec::new();
    for (p, l, t) in sources {
        let a = analyze(l, t);
        for (si, s) in a.symbols.iter().enumerate().filter(|(_, s)| {
            matches!(s.kind, SymKind::Class | SymKind::Struct | SymKind::Interface | SymKind::Trait | SymKind::Enum)
        }) {
            let members: Vec<String> = a
                .symbols
                .iter()
                .filter(|m| {
                    m.container == Some(si)
                        && matches!(
                            m.kind,
                            SymKind::Method
                                | SymKind::Function
                                | SymKind::Field
                                | SymKind::Constant
                                | SymKind::EnumMember
                        )
                })
                .take(30)
                .map(|m| match m.kind {
                    SymKind::Method | SymKind::Function => format!("{}()", m.name),
                    _ => m.name.clone(),
                })
                .collect();
            let supers = super::hierarchy::supertypes_in(l, t, &s.name);
            out.push(ClassBox {
                name: s.name.clone(),
                kind: format!("{:?}", s.kind).to_lowercase(),
                path: p.to_string_lossy().into_owned(),
                line: s.line,
                members,
                supers,
            });
            if out.len() >= limit {
                return out;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lang::for_path;

    #[test]
    fn builds_graph_with_cycles() {
        let root = std::env::temp_dir().join(format!("cascade-ide-arch-{}", std::process::id()));
        let src = |p: &str, t: &str| (root.join(p), for_path(Path::new(p)).unwrap(), t.to_string());
        let sources = vec![
            src("web/a.ts", "import { b } from './b';\nimport x from 'react';\n"),
            src("web/b.ts", "export * from '../core/c';\n"),
            src("core/c.ts", "const a = require('../web/a');\n"),
            src("pkg/mod.py", "from .util import helper\nimport pkg.other\n"),
            src("pkg/util.py", ""),
            src("pkg/other.py", "from pkg import mod\n"),
        ];
        let g = graph(&root, &sources, "file", &[Rule { from: "core/*".into(), deny: "web/*".into() }]);
        let has = |a: &str, b: &str| g.edges.iter().any(|e| e.from == a && e.to == b);
        assert!(has("web/a.ts", "web/b.ts") && has("web/b.ts", "core/c.ts") && has("core/c.ts", "web/a.ts"));
        assert!(
            has("pkg/mod.py", "pkg/util.py") && has("pkg/mod.py", "pkg/other.py") && has("pkg/other.py", "pkg/mod.py")
        );
        assert_eq!(g.cycles.len(), 2);
        assert!(g.edges.iter().filter(|e| e.cyclic).count() >= 5);
        assert_eq!(g.violations.len(), 1);
        let f = graph(&root, &sources, "folder", &[]);
        assert!(f.edges.iter().any(|e| e.from == "web" && e.to == "core" && e.cyclic));
    }
}
