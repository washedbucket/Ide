//! The project index: symbols of every file, built in parallel in the background, with references and renames.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use super::analyze::{Symbol, analyze};
use super::fuzzy::{Match, Scorer};
use super::lexer::{Tok, lex};
use super::{Language, for_path};

pub const SKIP_DIRS: &[&str] = &[
    ".git",
    "target",
    "node_modules",
    "build",
    "dist",
    "out",
    ".gradle",
    ".idea",
    ".vscode",
    "__pycache__",
    ".venv",
    "venv",
    "bin",
    "obj",
    ".next",
    ".cache",
    "vendor",
    "Pods",
    ".dart_tool",
    "coverage",
];
const MAX_FILES: usize = 30_000;
const MAX_FILE_BYTES: u64 = 1024 * 1024;

pub struct FileEntry {
    pub symbols: Vec<Symbol>,
    pub members: Vec<String>,
}

enum Msg {
    File(PathBuf, FileEntry),
    Done(usize, Duration),
}

pub struct Index {
    files: HashMap<PathBuf, FileEntry>,
    rx: Option<Receiver<Msg>>,
    pub indexing: bool,
    pub last_build: Option<(usize, Duration)>,
}

pub fn project_files(root: &Path) -> Vec<(PathBuf, &'static Language)> {
    let mut out = Vec::new();
    let walker = crate::walkdir::WalkDir::new(root).into_iter().filter_entry(|e| {
        let name = e.file_name().to_string_lossy();
        !(e.file_type().is_dir() && e.depth() > 0 && (SKIP_DIRS.contains(&name.as_ref()) || name.starts_with('.')))
    });
    for entry in walker.flatten() {
        if out.len() >= MAX_FILES {
            break;
        }
        if !entry.file_type().is_file() || entry.metadata().map_or(true, |m| m.len() > MAX_FILE_BYTES) {
            continue;
        }
        if let Some(lang) = for_path(entry.path()) {
            out.push((entry.path().to_path_buf(), lang));
        }
    }
    out
}

fn parallel<T: Send + 'static>(
    items: Vec<(PathBuf, &'static Language)>,
    work: impl Fn(&Path, &'static Language) -> Option<T> + Send + Sync + 'static,
) -> Receiver<(PathBuf, T)> {
    let (tx, rx) = channel();
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).clamp(1, 16);
    let work = std::sync::Arc::new(work);
    let chunk = items.len().div_ceil(threads).max(1);
    let mut items = items;
    while !items.is_empty() {
        let part: Vec<_> = items.drain(..chunk.min(items.len())).collect();
        let tx = tx.clone();
        let work = work.clone();
        std::thread::spawn(move || {
            for (path, lang) in part {
                if let Some(v) = work(&path, lang)
                    && tx.send((path, v)).is_err()
                {
                    return;
                }
            }
        });
    }
    rx
}

impl Default for Index {
    fn default() -> Self {
        Self::empty()
    }
}

impl Index {
    pub fn empty() -> Self {
        Self { files: HashMap::new(), rx: None, indexing: false, last_build: None }
    }

    pub fn build(root: &Path) -> Self {
        let mut index = Self::empty();
        index.rebuild(root);
        index
    }

    pub fn rebuild(&mut self, root: &Path) {
        self.files.clear();
        self.indexing = true;
        let (tx, rx) = channel();
        let root = root.to_path_buf();
        std::thread::spawn(move || {
            let started = Instant::now();
            let files = project_files(&root);
            let count = files.len();
            let results = parallel(files, |path, lang| {
                let text = std::fs::read_to_string(path).ok()?;
                let a = analyze(lang, &text);
                Some(FileEntry { symbols: a.symbols, members: a.members })
            });
            for (path, entry) in results {
                if tx.send(Msg::File(path, entry)).is_err() {
                    return;
                }
            }
            let _ = tx.send(Msg::Done(count, started.elapsed()));
        });
        self.rx = Some(rx);
    }

    pub fn pump(&mut self) -> bool {
        let Some(rx) = &self.rx else { return false };
        let mut changed = false;
        for msg in rx.try_iter() {
            changed = true;
            match msg {
                Msg::File(p, e) => {
                    self.files.entry(p).or_insert(e);
                }
                Msg::Done(n, d) => {
                    self.indexing = false;
                    self.last_build = Some((n, d));
                }
            }
        }
        if !self.indexing {
            self.rx = None;
        }
        changed
    }

    pub fn update(&mut self, path: &Path, symbols: Vec<Symbol>, members: Vec<String>) {
        self.files.insert(path.to_path_buf(), FileEntry { symbols, members });
    }

    pub fn file_count(&self) -> usize {
        self.files.len()
    }

    pub fn symbol_count(&self) -> usize {
        self.files.values().map(|f| f.symbols.len()).sum()
    }

    pub fn symbols(&self) -> impl Iterator<Item = (&Path, &Symbol)> {
        self.files.iter().flat_map(|(p, f)| f.symbols.iter().map(move |s| (p.as_path(), s)))
    }

    pub fn members(&self) -> impl Iterator<Item = &str> {
        self.files.values().flat_map(|f| f.members.iter().map(String::as_str))
    }

    pub fn definitions(&self, name: &str) -> Vec<(PathBuf, Symbol)> {
        let mut v: Vec<(PathBuf, Symbol)> =
            self.symbols().filter(|(_, s)| s.name == name).map(|(p, s)| (p.to_path_buf(), s.clone())).collect();
        v.sort_by_key(|(p, s)| (!s.kind.is_type_like(), s.depth, p.clone(), s.line));
        v
    }

    pub fn search(&self, query: &str, limit: usize) -> Vec<(PathBuf, Symbol, Match)> {
        let mut scorer = Scorer::default();
        let mut out: Vec<(PathBuf, Symbol, Match)> = self
            .symbols()
            .filter(|(_, s)| s.kind != super::SymKind::Variable || s.depth == 0)
            .filter_map(|(p, s)| {
                let m = if query.is_empty() {
                    Match { score: 0, positions: vec![] }
                } else {
                    scorer.score(query, &s.name)?
                };
                Some((p.to_path_buf(), s.clone(), m))
            })
            .collect();
        out.sort_by(|a, b| b.2.score.cmp(&a.2.score).then(a.1.name.len().cmp(&b.1.name.len())));
        out.truncate(limit);
        out
    }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Reference {
    pub path: PathBuf,
    pub line: u32,
    pub col: u32,
    pub start: usize,
    pub end: usize,
    pub line_text: String,
}

pub fn references_in(lang: &Language, text: &str, name: &str, path: &Path) -> Vec<Reference> {
    if !text.contains(name) {
        return Vec::new();
    }
    let lines: Vec<&str> = text.split('\n').collect();
    lex(lang, text)
        .tokens
        .iter()
        .filter(|t| matches!(t.kind, Tok::Ident | Tok::Type) && t.text(text) == name)
        .map(|t| Reference {
            path: path.to_path_buf(),
            line: t.line,
            col: t.col,
            start: t.start,
            end: t.end,
            line_text: lines.get(t.line as usize - 1).map(|l| l.trim().chars().take(200).collect()).unwrap_or_default(),
        })
        .collect()
}

pub fn find_references(root: &Path, name: &str, open_buffers: HashMap<PathBuf, String>) -> Receiver<Vec<Reference>> {
    let (tx, rx) = channel();
    let root = root.to_path_buf();
    let name = name.to_string();
    std::thread::spawn(move || {
        let files = project_files(&root);
        let buffers = std::sync::Arc::new(open_buffers);
        let b = buffers.clone();
        let n = name.clone();
        let results = parallel(files, move |path, lang| {
            let text = match b.get(path) {
                Some(t) => t.clone(),
                None => std::fs::read_to_string(path).ok()?,
            };
            let refs = references_in(lang, &text, &n, path);
            (!refs.is_empty()).then_some(refs)
        });
        let mut all: Vec<Reference> = results.into_iter().flat_map(|(_, r)| r).collect();
        all.sort_by(|a, b| a.path.cmp(&b.path).then(a.start.cmp(&b.start)));
        let _ = tx.send(all);
    });
    rx
}

pub fn is_valid_identifier(lang: &Language, name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| lang.is_ident_start(c))
        && chars.all(|c| lang.is_ident_char(c))
        && !lang.is_keyword(name)
}

pub fn apply_rename(text: &str, refs: &[Reference], new_name: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for r in refs {
        if r.start < last || r.end > text.len() {
            continue;
        }
        out.push_str(&text[last..r.start]);
        out.push_str(new_name);
        last = r.end;
    }
    out.push_str(&text[last..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lang::by_id;

    #[test]
    fn references_skip_strings_and_comments() {
        let rust = by_id("rust").unwrap();
        let src = "fn total() {}\n// total\nfn main() { let s = \"total\"; total(); }\n";
        let refs = references_in(rust, src, "total", Path::new("a.rs"));
        assert_eq!(refs.len(), 2);
        assert_eq!(apply_rename(src, &refs, "sum"), "fn sum() {}\n// total\nfn main() { let s = \"total\"; sum(); }\n");
        assert!(
            is_valid_identifier(rust, "new_name")
                && !is_valid_identifier(rust, "fn")
                && !is_valid_identifier(rust, "1x")
        );
    }

    #[test]
    fn builds_project_index_in_background() {
        let dir = std::env::temp_dir().join(format!("cascade-ide-index-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::create_dir_all(dir.join("node_modules")).unwrap();
        std::fs::write(dir.join("src/a.rs"), "pub fn helper() {}\nstruct Config { port: u16 }\n").unwrap();
        std::fs::write(dir.join("node_modules/x.js"), "function ignored() {}").unwrap();
        let mut index = Index::build(&dir);
        let deadline = Instant::now() + Duration::from_secs(10);
        while index.indexing && Instant::now() < deadline {
            index.pump();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(index.definitions("helper").len(), 1);
        assert!(index.definitions("ignored").is_empty());
        assert_eq!(index.search("cfg", 5)[0].1.name, "Config");
        std::fs::remove_dir_all(&dir).ok();
    }
}
