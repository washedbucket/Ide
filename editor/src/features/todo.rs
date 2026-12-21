//! To-do comments (TODO, FIXME and the like) found across the project.

use crate::lang::lexer::{Tok, lex};
use regex::Regex;
use serde::Serialize;
use std::path::{Path, PathBuf};

pub const DEFAULT_PATTERNS: &[&str] = &["TODO", "FIXME", "HACK", "XXX", "BUG", "OPTIMIZE"];

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Item {
    pub path: PathBuf,
    pub line: u32,
    pub col: u32,
    pub kind: String,
    pub text: String,
}

pub fn pattern(words: &[String]) -> Option<Regex> {
    let list: Vec<String> = if words.is_empty() {
        DEFAULT_PATTERNS.iter().map(|s| regex::escape(s)).collect()
    } else {
        words.iter().map(|s| regex::escape(s)).collect()
    };
    Regex::new(&format!(r"\b({})\b[:(\s]?(.*)", list.join("|"))).ok()
}

pub fn scan_text(path: &Path, text: &str, re: &Regex) -> Vec<Item> {
    let mut out = Vec::new();
    let lang = crate::lang::for_path(path);
    let mut push = |line: u32, col: u32, chunk: &str| {
        for (i, l) in chunk.lines().enumerate() {
            if let Some(c) = re.captures(l) {
                let m = c.get(1).expect("group");
                let rest =
                    c.get(2).map_or("", |x| x.as_str()).trim().trim_end_matches("*/").trim_end_matches("-->").trim();
                out.push(Item {
                    path: path.to_path_buf(),
                    line: line + i as u32,
                    col: if i == 0 {
                        col + l[..m.start()].chars().count() as u32
                    } else {
                        l[..m.start()].chars().count() as u32 + 1
                    },
                    kind: m.as_str().to_string(),
                    text: rest.chars().take(300).collect(),
                });
            }
        }
    };
    match lang {
        Some(l) if !l.line_comments.is_empty() || l.block_comment.is_some() => {
            for t in lex(l, text).tokens.iter().filter(|t| t.kind == Tok::Comment) {
                push(t.line, t.col, t.text(text));
            }
        }
        _ => {
            for (i, l) in text.lines().enumerate() {
                if re.is_match(l) {
                    push(i as u32 + 1, 1, l);
                }
            }
        }
    }
    out
}

pub fn scan(root: &Path, words: &[String]) -> Vec<Item> {
    let Some(re) = pattern(words) else { return Vec::new() };
    let files = super::search::text_files(root, &[], &[]);
    let mut out: Vec<Item> = Vec::new();
    for p in files {
        let Ok(text) = std::fs::read_to_string(&p) else { continue };
        if !re.is_match(&text) {
            continue;
        }
        out.extend(scan_text(&p, &text, &re));
    }
    out.sort_by(|a, b| a.path.cmp(&b.path).then(a.line.cmp(&b.line)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_todos_only_in_comments() {
        let re = pattern(&[]).unwrap();
        let text = "fn main() {\n    let s = \"TODO not me\";\n    // TODO: wire this up\n    /* FIXME(ann) leaks\n       HACK second line */\n}\n";
        let items = scan_text(Path::new("a.rs"), text, &re);
        assert_eq!(items.len(), 3, "{items:?}");
        assert_eq!((items[0].line, items[0].kind.as_str(), items[0].text.as_str()), (3, "TODO", "wire this up"));
        assert_eq!(items[1].kind, "FIXME");
        assert_eq!(items[2].line, 5);
        let md = scan_text(Path::new("notes.txt"), "- TODO buy milk\n", &re);
        assert_eq!(md[0].text, "buy milk");
    }
}
