//! C and C++ helpers: templates and their instantiations, and the include graph with the include folders it searches.

use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

const CPP_EXT: &[&str] =
    &["c", "cc", "cpp", "cxx", "c++", "h", "hh", "hpp", "hxx", "h++", "ipp", "tpp", "inl", "cu", "cuh", "m", "mm"];

fn sources(root: &Path) -> Vec<PathBuf> {
    crate::walkdir::WalkDir::new(root)
        .max_depth(20)
        .into_iter()
        .filter_entry(|e| {
            !matches!(e.file_name().to_str(), Some(".git" | "node_modules" | "target" | ".cache" | "third_party_cache"))
        })
        .flatten()
        .filter(|e| {
            e.file_type().is_file()
                && e.path()
                    .extension()
                    .and_then(|x| x.to_str())
                    .is_some_and(|x| CPP_EXT.contains(&x.to_ascii_lowercase().as_str()))
        })
        .map(|e| e.into_path())
        .take(20_000)
        .collect()
}

#[derive(Serialize, Debug, PartialEq)]
pub struct Template {
    pub name: String,
    pub params: String,
    pub kind: String,
    pub path: PathBuf,
    pub line: usize,
}

#[derive(Serialize, Debug)]
pub struct Instantiation {
    pub args: String,
    pub count: usize,
    pub sites: Vec<(PathBuf, usize, String)>,
}

fn strip_comments(text: &str) -> String {
    let re = regex::Regex::new(r#"(?s)//[^\n]*|/\*.*?\*/|"(?:\\.|[^"\\])*""#).unwrap();
    re.replace_all(text, |c: &regex::Captures| {
        let m = &c[0];
        if m.starts_with('"') {
            "\"\"".to_string()
        } else {
            m.chars().map(|ch| if ch == '\n' { '\n' } else { ' ' }).collect()
        }
    })
    .into_owned()
}

fn balanced_angle(s: &str, open: usize) -> Option<usize> {
    let mut depth = 0i32;
    let mut paren = 0i32;
    for (i, c) in s[open..].char_indices() {
        match c {
            '(' => paren += 1,
            ')' => paren -= 1,
            '<' if paren == 0 => depth += 1,
            '>' if paren == 0 => {
                depth -= 1;
                if depth == 0 {
                    return Some(open + i);
                }
            }
            ';' | '{' if depth > 0 && paren == 0 => return None,
            _ => {}
        }
    }
    None
}

pub fn templates_in(path: &Path, text: &str) -> Vec<Template> {
    let clean = strip_comments(text);
    let mut out = Vec::new();
    let head = regex::Regex::new(r"\btemplate\s*<").unwrap();
    let after = regex::Regex::new(r"^\s*(?:(class|struct|union)\s+(?:alignas\([^)]*\)\s*)?(\w+)|(?:[\w:<>,*&\s]+?\s+)?(\w+)\s*\(|using\s+(\w+)\s*=|concept\s+(\w+))").unwrap();
    for m in head.find_iter(&clean) {
        let open = m.end() - 1;
        let Some(close) = balanced_angle(&clean, open) else { continue };
        let params = clean[open + 1..close].split_whitespace().collect::<Vec<_>>().join(" ");
        let rest = &clean[close + 1..clean.len().min(close + 400)];
        if let Some(c) = after.captures(rest) {
            let (kind, name) = if let Some(n) = c.get(2) {
                (c.get(1).map_or("class", |k| k.as_str()), n.as_str())
            } else if let Some(n) = c.get(4) {
                ("alias", n.as_str())
            } else if let Some(n) = c.get(5) {
                ("concept", n.as_str())
            } else if let Some(n) = c.get(3) {
                ("function", n.as_str())
            } else {
                continue;
            };
            if matches!(name, "operator" | "if" | "while" | "for" | "return") {
                continue;
            }
            let line = clean[..m.start()].matches('\n').count() + 1;
            out.push(Template {
                name: name.to_string(),
                params,
                kind: kind.to_string(),
                path: path.to_path_buf(),
                line,
            });
        }
    }
    out
}

pub fn templates(root: &Path) -> Vec<Template> {
    let mut out = Vec::new();
    for p in sources(root) {
        if let Ok(t) = std::fs::read_to_string(&p)
            && t.contains("template")
        {
            out.extend(templates_in(&p, &t));
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name).then(a.path.cmp(&b.path)));
    out
}

pub fn instantiations(root: &Path, name: &str) -> Vec<Instantiation> {
    let mut map: BTreeMap<String, Instantiation> = BTreeMap::new();
    let re = regex::Regex::new(&format!(r"\b{}\s*<", regex::escape(name))).unwrap();
    for p in sources(root) {
        let Ok(raw) = std::fs::read_to_string(&p) else { continue };
        if !raw.contains(name) {
            continue;
        }
        let clean = strip_comments(&raw);
        for m in re.find_iter(&clean) {
            let before = clean[..m.start()].trim_end();
            if before.ends_with("template") {
                continue;
            }
            let open = m.end() - 1;
            let Some(close) = balanced_angle(&clean, open) else { continue };
            let args = clean[open + 1..close].split_whitespace().collect::<Vec<_>>().join(" ");
            if args.is_empty()
                || args.len() > 300
                || args.contains("typename ")
                    && args.split(',').all(|a| a.trim().starts_with("typename") || a.trim().starts_with("class"))
            {
                continue;
            }
            let line = clean[..m.start()].matches('\n').count() + 1;
            let text = raw.lines().nth(line - 1).unwrap_or("").trim().to_string();
            let e = map.entry(args.clone()).or_insert_with(|| Instantiation { args, count: 0, sites: Vec::new() });
            e.count += 1;
            if e.sites.len() < 20 {
                e.sites.push((p.clone(), line, text));
            }
        }
    }
    let mut v: Vec<Instantiation> = map.into_values().collect();
    v.sort_by_key(|a| std::cmp::Reverse(a.count));
    v
}

fn include_dirs(root: &Path) -> Vec<PathBuf> {
    let mut dirs: BTreeSet<PathBuf> =
        ["", "include", "src", "inc", "lib"].iter().map(|d| root.join(d)).filter(|p| p.is_dir()).collect();
    for cc in [root.join("compile_commands.json"), root.join("build/compile_commands.json")] {
        if let Ok(t) = std::fs::read_to_string(&cc)
            && let Ok(v) = serde_json::from_str::<serde_json::Value>(&t)
        {
            for e in v.as_array().into_iter().flatten().take(2000) {
                let dir = PathBuf::from(e["directory"].as_str().unwrap_or("."));
                let cmd = e["command"]
                    .as_str()
                    .map(|c| c.split_whitespace().map(str::to_string).collect::<Vec<_>>())
                    .or_else(|| {
                        e["arguments"]
                            .as_array()
                            .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
                    })
                    .unwrap_or_default();
                let mut it = cmd.iter().peekable();
                while let Some(a) = it.next() {
                    let inc = if let Some(rest) = a.strip_prefix("-I").filter(|r| !r.is_empty()) {
                        Some(rest.to_string())
                    } else if a == "-I" || a == "-isystem" {
                        it.next().cloned()
                    } else {
                        None
                    };
                    if let Some(i) = inc {
                        let p = if Path::new(&i).is_absolute() { PathBuf::from(i) } else { dir.join(i) };
                        if p.is_dir() {
                            dirs.insert(p);
                        }
                    }
                }
            }
        }
    }
    dirs.into_iter().collect()
}

pub fn includes_of(text: &str) -> Vec<(String, bool, usize)> {
    let re = regex::Regex::new(r#"(?m)^\s*#\s*include\s*([<"])([^>"]+)[>"]"#).unwrap();
    re.captures_iter(text)
        .map(|c| (c[2].to_string(), &c[1] == "<", text[..c.get(0).unwrap().start()].matches('\n').count() + 1))
        .collect()
}

fn resolve(from: &Path, inc: &str, system: bool, dirs: &[PathBuf]) -> Option<PathBuf> {
    if !system && let Some(p) = from.parent().map(|d| d.join(inc)).filter(|p| p.is_file()) {
        return p.canonicalize().ok();
    }
    dirs.iter().map(|d| d.join(inc)).find(|p| p.is_file()).and_then(|p| p.canonicalize().ok())
}

#[derive(Serialize, Debug)]
pub struct IncludeNode {
    pub include: String,
    pub path: Option<PathBuf>,
    pub line: usize,
    pub children: Vec<IncludeNode>,
    pub repeated: bool,
}

fn tree(path: &Path, dirs: &[PathBuf], seen: &mut BTreeSet<PathBuf>, depth: usize) -> Vec<IncludeNode> {
    let Ok(text) = std::fs::read_to_string(path) else { return Vec::new() };
    includes_of(&text)
        .into_iter()
        .map(|(inc, system, line)| {
            let p = resolve(path, &inc, system, dirs);
            let repeated = p.as_ref().is_some_and(|x| seen.contains(x));
            let children = match &p {
                Some(x) if !repeated && depth < 12 => {
                    seen.insert(x.clone());
                    tree(x, dirs, seen, depth + 1)
                }
                _ => Vec::new(),
            };
            IncludeNode { include: inc, path: p, line, children, repeated }
        })
        .collect()
}

#[derive(Serialize, Debug)]
pub struct IncludeReport {
    pub tree: Vec<IncludeNode>,
    pub included_by: Vec<(PathBuf, usize)>,
    pub total: usize,
    pub unresolved: Vec<String>,
    pub cycles: Vec<Vec<PathBuf>>,
}

pub fn include_report(root: &Path, file: &Path) -> IncludeReport {
    let dirs = include_dirs(root);
    let file = file.canonicalize().unwrap_or_else(|_| file.to_path_buf());
    let mut seen = BTreeSet::from([file.clone()]);
    let t = tree(&file, &dirs, &mut seen, 0);
    let mut unresolved = Vec::new();
    fn walk(n: &[IncludeNode], u: &mut Vec<String>) {
        for x in n {
            if x.path.is_none() && !u.contains(&x.include) {
                u.push(x.include.clone());
            }
            walk(&x.children, u);
        }
    }
    walk(&t, &mut unresolved);
    let mut graph: HashMap<PathBuf, Vec<PathBuf>> = HashMap::new();
    let mut included_by = Vec::new();
    for p in sources(root) {
        let Ok(text) = std::fs::read_to_string(&p) else { continue };
        let cp = p.canonicalize().unwrap_or(p.clone());
        for (inc, system, line) in includes_of(&text) {
            if let Some(target) = resolve(&cp, &inc, system, &dirs) {
                if target == file {
                    included_by.push((cp.clone(), line));
                }
                graph.entry(cp.clone()).or_default().push(target);
            }
        }
    }
    let mut cycles = Vec::new();
    let mut stack: Vec<PathBuf> = Vec::new();
    fn dfs(
        n: &PathBuf,
        g: &HashMap<PathBuf, Vec<PathBuf>>,
        stack: &mut Vec<PathBuf>,
        done: &mut BTreeSet<PathBuf>,
        cycles: &mut Vec<Vec<PathBuf>>,
    ) {
        if cycles.len() >= 20 {
            return;
        }
        if let Some(i) = stack.iter().position(|x| x == n) {
            cycles.push(stack[i..].to_vec());
            return;
        }
        if !done.insert(n.clone()) {
            return;
        }
        stack.push(n.clone());
        for m in g.get(n).into_iter().flatten() {
            dfs(m, g, stack, done, cycles);
        }
        stack.pop();
    }
    let mut done = BTreeSet::new();
    dfs(&file, &graph, &mut stack, &mut done, &mut cycles);
    IncludeReport { total: seen.len() - 1, tree: t, included_by, unresolved, cycles }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_templates_and_instantiations() {
        let dir = std::env::temp_dir().join(format!("cascade-ide-cpp-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("include")).unwrap();
        std::fs::write(dir.join("include/box.hpp"), "#pragma once\n// template <class X> class Fake {};\ntemplate <typename T, int N = 4>\nclass Box { T v[N]; };\ntemplate <class T> T twice(T x) { return x + x; }\ntemplate <typename T> using Vec = std::vector<T>;\n").unwrap();
        std::fs::write(dir.join("main.cpp"), "#include \"box.hpp\"\n#include <vector>\nint main() {\n  Box<int> a;\n  Box<int> b;\n  Box<std::pair<int, float>, 8> c;\n  return twice<int>(2);\n}\n").unwrap();
        let t = templates(&dir);
        let names: Vec<(&str, &str)> = t.iter().map(|x| (x.name.as_str(), x.kind.as_str())).collect();
        assert_eq!(names, vec![("Box", "class"), ("Vec", "alias"), ("twice", "function")]);
        assert_eq!(t[0].params, "typename T, int N = 4");
        let inst = instantiations(&dir, "Box");
        assert_eq!(inst[0].args, "int");
        assert_eq!(inst[0].count, 2);
        assert!(inst.iter().any(|i| i.args == "std::pair<int, float>, 8"));
        let r = include_report(&dir, &dir.join("main.cpp"));
        assert_eq!(r.tree[0].path.as_ref().map(|p| p.ends_with("include/box.hpp")), Some(true));
        assert_eq!(r.unresolved, vec!["vector"]);
        let r2 = include_report(&dir, &dir.join("include/box.hpp"));
        assert_eq!(r2.included_by.len(), 1);
        std::fs::remove_dir_all(&dir).ok();
    }
}
