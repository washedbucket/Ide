//! Usage counts shown above definitions (code lenses), from a word index of the project.

use crate::lang::analyze::Symbol;
use crate::lang::lexer::{Tok, lex};
use crate::lang::{self, SymKind};
use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

type Counts = HashMap<String, u32>;

#[derive(Default)]
pub struct UsageIndex {
    root: Option<PathBuf>,
    files: HashMap<PathBuf, (SystemTime, u64, Counts)>,
}

pub fn count_words(language: &lang::Language, text: &str) -> Counts {
    let mut c = Counts::new();
    for t in lex(language, text).tokens {
        if matches!(t.kind, Tok::Ident | Tok::Type) {
            *c.entry(t.text(text).to_string()).or_default() += 1;
        }
    }
    c
}

impl UsageIndex {
    pub fn refresh(&mut self, root: &Path) {
        if self.root.as_deref() != Some(root) {
            self.files.clear();
            self.root = Some(root.to_path_buf());
        }
        let files = super::search::text_files(root, &[], &[]);
        let mut stale = Vec::new();
        let mut keep = std::collections::HashSet::new();
        for p in files {
            let Ok(m) = std::fs::metadata(&p) else { continue };
            if m.len() > 2 * 1024 * 1024 || lang::for_path(&p).is_none() {
                continue;
            }
            let mt = m.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            keep.insert(p.clone());
            if self.files.get(&p).is_none_or(|(t, len, _)| *t != mt || *len != m.len()) {
                stale.push((p, mt, m.len()));
            }
        }
        self.files.retain(|p, _| keep.contains(p));
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).clamp(1, 16);
        let chunk = stale.len().div_ceil(threads).max(1);
        let results: Vec<_> = std::thread::scope(|s| {
            let handles: Vec<_> = stale
                .chunks(chunk)
                .map(|part| {
                    s.spawn(move || {
                        part.iter()
                            .filter_map(|(p, mt, len)| {
                                let l = lang::for_path(p)?;
                                let text = std::fs::read_to_string(p).ok()?;
                                Some((p.clone(), (*mt, *len, count_words(l, &text))))
                            })
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            handles.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect()
        });
        self.files.extend(results);
    }

    pub fn total(&self, name: &str, overrides: &HashMap<PathBuf, Counts>) -> u32 {
        let mut n: u32 = overrides.values().map(|c| c.get(name).copied().unwrap_or(0)).sum();
        for (p, (_, _, c)) in &self.files {
            if !overrides.contains_key(p) {
                n += c.get(name).copied().unwrap_or(0);
            }
        }
        n
    }
}

#[derive(Debug, Serialize, PartialEq)]
pub struct Lens {
    pub name: String,
    pub line: u32,
    pub usages: u32,
    pub implementations: Option<u32>,
}

pub fn wants_lens(s: &Symbol) -> bool {
    matches!(
        s.kind,
        SymKind::Function
            | SymKind::Method
            | SymKind::Class
            | SymKind::Struct
            | SymKind::Enum
            | SymKind::Interface
            | SymKind::Trait
            | SymKind::Type
            | SymKind::Constant
            | SymKind::Macro
    ) && s.name.len() > 1
        && !matches!(
            s.name.as_str(),
            "main"
                | "new"
                | "init"
                | "__init__"
                | "constructor"
                | "toString"
                | "equals"
                | "hashCode"
                | "fmt"
                | "default"
                | "clone"
                | "drop"
        )
}

pub fn lenses(
    symbols: &[Symbol],
    total: impl Fn(&str) -> u32,
    definitions: impl Fn(&str) -> u32,
    implementations: impl Fn(&str) -> u32,
) -> Vec<Lens> {
    let mut seen = std::collections::HashSet::new();
    symbols
        .iter()
        .filter(|s| wants_lens(s) && seen.insert((s.name.clone(), s.line)))
        .map(|s| {
            let defs = definitions(&s.name).max(1);
            let usages = total(&s.name).saturating_sub(defs);
            let implementations =
                matches!(s.kind, SymKind::Interface | SymKind::Trait).then(|| implementations(&s.name));
            Lens { name: s.name.clone(), line: s.line, usages, implementations }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_usages_across_files() {
        let dir = std::env::temp_dir().join(format!("cascade-ide-usages-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let a = "pub fn helper(x: i32) -> i32 { x }\npub struct Point;\nfn main() { helper(1); }\n";
        std::fs::write(dir.join("a.rs"), a).unwrap();
        std::fs::write(
            dir.join("b.rs"),
            "fn f() { let p: Point = Point; helper(2); /* helper */ let s = \"helper\"; }\n",
        )
        .unwrap();
        let mut idx = UsageIndex::default();
        idx.refresh(&dir);
        assert_eq!(idx.total("helper", &HashMap::new()), 3);
        let l = lang::for_path(Path::new("a.rs")).unwrap();
        let mut over = HashMap::new();
        over.insert(dir.join("b.rs"), count_words(l, "fn f() {}"));
        assert_eq!(idx.total("helper", &over), 2);
        std::fs::write(dir.join("b.rs"), "fn g() {}\n").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        let f = std::fs::File::options().append(true).open(dir.join("b.rs")).unwrap();
        f.set_modified(SystemTime::now() + std::time::Duration::from_secs(5)).unwrap();
        idx.refresh(&dir);
        assert_eq!(idx.total("helper", &HashMap::new()), 2);
        let an = crate::lang::analyze::analyze(l, a);
        let ls = lenses(&an.symbols, |n| idx.total(n, &HashMap::new()), |_| 1, |_| 0);
        assert!(ls.contains(&Lens { name: "helper".into(), line: 1, usages: 1, implementations: None }), "{ls:?}");
        assert!(ls.iter().any(|x| x.name == "Point" && x.usages == 0));
        assert!(!ls.iter().any(|x| x.name == "main"));
        std::fs::remove_dir_all(&dir).ok();
    }
}
