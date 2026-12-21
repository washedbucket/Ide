//! Duplicate code detection: normalized windows of code hashed and grouped across the project.

use crate::lang::Language;
use crate::lang::lexer::{Tok, lex};
use serde::Serialize;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;

#[derive(Clone)]
struct Norm {
    hash: u64,
    literal: bool,
    line: u32,
    start: usize,
    end: usize,
}

fn h(s: &str) -> u64 {
    let mut x = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut x);
    x.finish()
}

fn normalize(lang: &Language, text: &str, anonymize: bool) -> Vec<Norm> {
    let lexed = lex(lang, text);
    let id = h("\u{1}id");
    let num = h("\u{1}num");
    let st = h("\u{1}str");
    lexed
        .tokens
        .iter()
        .filter(|t| t.is_significant() && t.kind != Tok::Directive)
        .filter(|t| !(t.kind == Tok::Punct && matches!(t.text(text), ";" | ",")))
        .map(|t| {
            let hash = match t.kind {
                Tok::Ident | Tok::Type if anonymize => id,
                Tok::Number if anonymize => num,
                Tok::Str if anonymize => st,
                _ => h(t.text(text)),
            };
            Norm {
                hash,
                literal: matches!(t.kind, Tok::Str | Tok::Number)
                    || (t.kind == Tok::Punct && matches!(t.text(text), "(" | ")" | "[" | "]" | "{" | "}" | ":")),
                line: t.line,
                start: t.start,
                end: t.end,
            }
        })
        .collect()
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Location {
    pub path: String,
    pub start_line: u32,
    pub end_line: u32,
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct Group {
    pub tokens: usize,
    pub lines: u32,
    pub locations: Vec<Location>,
    pub preview: String,
}

pub struct Options {
    pub min_tokens: usize,
    pub min_lines: u32,
    pub anonymize: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options { min_tokens: 60, min_lines: 5, anonymize: true }
    }
}

pub fn find(files: &[(PathBuf, &'static Language, String)], opts: &Options) -> Vec<Group> {
    let w = opts.min_tokens.max(10);
    let norms: Vec<Vec<Norm>> = files.iter().map(|(_, l, t)| normalize(l, t, opts.anonymize)).collect();
    let mut buckets: HashMap<u64, Vec<(usize, usize)>> = HashMap::new();
    const B: u64 = 1_000_003;
    let pow = (0..w).fold(1u64, |a, _| a.wrapping_mul(B));
    for (fi, toks) in norms.iter().enumerate() {
        if toks.len() < w {
            continue;
        }
        let mut roll = 0u64;
        for (i, t) in toks.iter().enumerate() {
            roll = roll.wrapping_mul(B).wrapping_add(t.hash);
            if i >= w {
                roll = roll.wrapping_sub(toks[i - w].hash.wrapping_mul(pow));
            }
            if i + 1 >= w {
                buckets.entry(roll).or_default().push((fi, i + 1 - w));
            }
        }
    }
    let same = |a: (usize, usize), b: (usize, usize), len: usize| -> bool {
        let (x, y) = (&norms[a.0], &norms[b.0]);
        a.1 + len <= x.len() && b.1 + len <= y.len() && (0..len).all(|k| x[a.1 + k].hash == y[b.1 + k].hash)
    };
    let mut covered: Vec<Vec<bool>> = norms.iter().map(|n| vec![false; n.len()]).collect();
    let mut keys: Vec<u64> = buckets.iter().filter(|(_, v)| v.len() > 1).map(|(k, _)| *k).collect();
    keys.sort_by_key(|k| {
        let v = &buckets[k];
        (v[0].0, v[0].1)
    });
    let mut groups = Vec::new();
    for key in keys {
        let occ = &buckets[&key];
        if occ.iter().all(|(f, s)| covered[*f][*s]) {
            continue;
        }
        let first = occ[0];
        let mut members: Vec<(usize, usize)> = vec![first];
        for &o in &occ[1..] {
            let overlaps = members.iter().any(|m| m.0 == o.0 && o.1.abs_diff(m.1) < w);
            if !overlaps && same(first, o, w) {
                members.push(o);
            }
        }
        if members.len() < 2 {
            continue;
        }
        let mut len = w;
        loop {
            let ok = members.iter().all(|m| m.1 + len < norms[m.0].len())
                && members.iter().all(|m| norms[m.0][m.1 + len].hash == norms[first.0][first.1 + len].hash)
                && members.windows(2).all(|p| p[0].0 != p[1].0 || p[0].1 + len < p[1].1);
            if !ok {
                break;
            }
            len += 1;
        }
        for m in &members {
            for c in covered[m.0].iter_mut().skip(m.1).take(len) {
                *c = true;
            }
        }
        let locations: Vec<Location> = members
            .iter()
            .map(|m| {
                let t = &norms[m.0];
                Location {
                    path: files[m.0].0.to_string_lossy().into_owned(),
                    start_line: t[m.1].line,
                    end_line: t[m.1 + len - 1].line,
                    start: t[m.1].start,
                    end: t[m.1 + len - 1].end,
                }
            })
            .collect();
        let lines = locations[0].end_line - locations[0].start_line + 1;
        let literal = norms[first.0][first.1..first.1 + len].iter().filter(|t| t.literal).count();
        if lines < opts.min_lines || literal * 100 > len * 55 {
            continue;
        }
        let text = &files[first.0].2;
        let preview: String = text[locations[0].start..locations[0].end].lines().take(6).collect::<Vec<_>>().join("\n");
        groups.push(Group { tokens: len, lines, locations, preview });
    }
    groups.sort_by_key(|a| std::cmp::Reverse(a.tokens * a.locations.len()));
    let inside = |a: &Location, b: &Location| a.path == b.path && a.start >= b.start && a.end <= b.end;
    let mut kept: Vec<Group> = Vec::new();
    for g in groups {
        let redundant = kept
            .iter()
            .any(|k| k.tokens >= g.tokens && g.locations.iter().all(|l| k.locations.iter().any(|kl| inside(l, kl))));
        if !redundant {
            kept.push(g);
        }
    }
    kept
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lang::for_path;
    use std::path::Path;

    #[test]
    fn finds_renamed_clones() {
        let l = for_path(Path::new("a.rs")).unwrap();
        let body = |v: &str, n: &str| {
            format!(
                "fn {n}(items: &[i32]) -> i32 {{\n    let mut {v} = 0;\n    for x in items {{\n        if *x > 10 {{\n            {v} += x * 2;\n        }} else {{\n            {v} -= 1;\n        }}\n    }}\n    println!(\"{{}}\", {v});\n    {v}\n}}\n"
            )
        };
        let a = format!("{}\nfn other() {{ let q = 1; }}\n", body("total", "sum_a"));
        let b = format!("// header\n\n{}", body("acc", "sum_b"));
        let files = vec![(PathBuf::from("a.rs"), l, a), (PathBuf::from("b.rs"), l, b)];
        let g = find(&files, &Options { min_tokens: 30, min_lines: 5, anonymize: true });
        assert_eq!(g.len(), 1, "{g:?}");
        assert_eq!(g[0].locations.len(), 2);
        assert_eq!((g[0].locations[0].start_line, g[0].locations[1].start_line), (1, 3));
        assert!(g[0].lines >= 10);
        let exact = find(&files, &Options { min_tokens: 30, min_lines: 5, anonymize: false });
        assert!(exact.is_empty());
        let same = vec![(PathBuf::from("c.rs"), l, format!("{}{}", body("t", "x"), body("u", "y")))];
        assert_eq!(find(&same, &Options { min_tokens: 30, min_lines: 5, anonymize: true }).len(), 1);
    }

    #[test]
    #[ignore]
    fn scans_this_repository_quickly() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let files = crate::features::commands::project_sources(root, &HashMap::new());
        let t = std::time::Instant::now();
        let g = find(&files, &Options::default());
        eprintln!("{} files, {} groups in {:?}", files.len(), g.len(), t.elapsed());
        for x in g.iter().take(5) {
            eprintln!(
                "{} tokens x{}: {:?}",
                x.tokens,
                x.locations.len(),
                x.locations.iter().map(|l| format!("{}:{}-{}", l.path, l.start_line, l.end_line)).collect::<Vec<_>>()
            );
        }
        assert!(t.elapsed().as_secs() < 10);
    }
}
