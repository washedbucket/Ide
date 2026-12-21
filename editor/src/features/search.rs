//! Search and replace across the project: plain text or regular expressions, globs and ignore files.

use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Clone, Debug, Deserialize, Default)]
#[serde(default)]
pub struct Query {
    pub pattern: String,
    pub regex: bool,
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub include: Vec<String>,
    pub exclude: Vec<String>,
    pub max_results: usize,
}

#[derive(Clone, Debug, Serialize)]
pub struct Hit {
    pub line: u32,
    pub col: u32,
    pub start: usize,
    pub end: usize,
    pub start16: usize,
    pub end16: usize,
    pub line_text: String,
    pub match_start: usize,
    pub match_end: usize,
}

#[derive(Clone, Debug, Serialize)]
pub struct FileHits {
    pub path: PathBuf,
    pub hits: Vec<Hit>,
}

#[derive(Clone, Debug, Serialize, Default)]
pub struct SearchResult {
    pub files: Vec<FileHits>,
    pub total: usize,
    pub truncated: bool,
    pub searched_files: usize,
}

pub fn glob_to_regex(glob: &str) -> Option<Regex> {
    let g = glob.trim();
    if g.is_empty() {
        return None;
    }
    let anchored = g.contains('/');
    let mut re = String::from(if anchored { "^" } else { "(^|/)" });
    let chars: Vec<char> = g.trim_start_matches("./").trim_start_matches('/').chars().collect();
    let mut i = 0;
    let mut in_group = false;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '*' if chars.get(i + 1) == Some(&'*') => {
                re.push_str(".*");
                i += 1;
                if chars.get(i + 1) == Some(&'/') {
                    i += 1;
                    re.push_str("/?");
                }
            }
            '*' => re.push_str("[^/]*"),
            '?' => re.push_str("[^/]"),
            '{' => {
                in_group = true;
                re.push('(');
            }
            '}' if in_group => {
                in_group = false;
                re.push(')');
            }
            ',' if in_group => re.push('|'),
            c => re.push_str(&regex::escape(&c.to_string())),
        }
        i += 1;
    }
    re.push_str("(/|$)");
    Regex::new(&re).ok()
}

pub fn build_regex(q: &Query) -> Result<Regex, String> {
    if q.pattern.is_empty() {
        return Err("type something to search for".into());
    }
    let mut p = if q.regex { q.pattern.clone() } else { regex::escape(&q.pattern) };
    if q.whole_word {
        p = format!(r"\b(?:{p})\b");
    }
    RegexBuilder::new(&p)
        .case_insensitive(!q.case_sensitive)
        .multi_line(true)
        .size_limit(1 << 22)
        .build()
        .map_err(|e| format!("invalid pattern: {e}"))
}

pub struct Ignore {
    rules: Vec<(Regex, bool)>,
}

impl Ignore {
    pub fn load(root: &Path) -> Ignore {
        let mut rules = Vec::new();
        if let Ok(text) = std::fs::read_to_string(root.join(".gitignore")) {
            for line in text.lines() {
                let l = line.trim();
                if l.is_empty() || l.starts_with('#') {
                    continue;
                }
                let (neg, pat) = match l.strip_prefix('!') {
                    Some(p) => (true, p),
                    None => (false, l),
                };
                let pat = pat.trim_end_matches('/');
                if let Some(re) = glob_to_regex(pat) {
                    rules.push((re, neg));
                }
            }
        }
        Ignore { rules }
    }

    pub fn ignored(&self, rel: &str) -> bool {
        let mut out = false;
        for (re, neg) in &self.rules {
            if re.is_match(rel) {
                out = !neg;
            }
        }
        out
    }
}

pub fn text_files(root: &Path, include: &[Regex], exclude: &[Regex]) -> Vec<PathBuf> {
    let ignore = Ignore::load(root);
    let mut out = Vec::new();
    let walker = crate::walkdir::WalkDir::new(root).into_iter().filter_entry(|e| {
        if e.depth() == 0 {
            return true;
        }
        let name = e.file_name().to_string_lossy();
        if e.file_type().is_dir() && (crate::lang::index::SKIP_DIRS.contains(&name.as_ref()) || name == ".git") {
            return false;
        }
        let rel = e.path().strip_prefix(root).unwrap_or(e.path()).to_string_lossy().replace('\\', "/");
        !ignore.ignored(&rel)
    });
    for e in walker.flatten() {
        if !e.file_type().is_file() || e.metadata().map_or(true, |m| m.len() > 8 * 1024 * 1024) {
            continue;
        }
        let rel = e.path().strip_prefix(root).unwrap_or(e.path()).to_string_lossy().replace('\\', "/");
        if !include.is_empty() && !include.iter().any(|r| r.is_match(&rel)) {
            continue;
        }
        if exclude.iter().any(|r| r.is_match(&rel)) {
            continue;
        }
        out.push(e.into_path());
    }
    out
}

fn read_text(path: &Path) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    if bytes.iter().take(8000).any(|b| *b == 0) {
        return None;
    }
    String::from_utf8(bytes).ok()
}

fn hits_in(text: &str, re: &Regex, limit: usize) -> Vec<Hit> {
    let mut out = Vec::new();
    let mut line_starts = vec![0usize];
    for (i, b) in text.bytes().enumerate() {
        if b == b'\n' {
            line_starts.push(i + 1);
        }
    }
    let (mut at, mut units) = (0usize, 0usize);
    let mut to16 = |b: usize| {
        units += text[at..b].encode_utf16().count();
        at = b;
        units
    };
    for m in re.find_iter(text) {
        if m.start() == m.end() {
            continue;
        }
        let start16 = to16(m.start());
        let end16 = to16(m.end());
        let line = line_starts.partition_point(|&s| s <= m.start());
        let ls = line_starts[line - 1];
        let le = text[ls..].find('\n').map_or(text.len(), |p| ls + p);
        let full = &text[ls..le];
        let trim_left = full.len() - full.trim_start().len();
        let shown_start = ls + trim_left;
        let shown: String = text[shown_start..le].chars().take(400).collect();
        let ms = m.start().saturating_sub(shown_start).min(shown.len());
        let me = (m.end().min(le)).saturating_sub(shown_start).min(shown.len());
        out.push(Hit {
            line: line as u32,
            col: text[ls..m.start()].chars().count() as u32 + 1,
            start: m.start(),
            end: m.end(),
            start16,
            end16,
            line_text: shown.trim_end_matches('\r').to_string(),
            match_start: text[shown_start..shown_start + ms].chars().count(),
            match_end: text[shown_start..shown_start + me].chars().count(),
        });
        if out.len() >= limit {
            break;
        }
    }
    out
}

pub fn search(root: &Path, q: &Query, buffers: &HashMap<PathBuf, String>) -> Result<SearchResult, String> {
    let re = Arc::new(build_regex(q)?);
    let include: Vec<Regex> = q.include.iter().filter_map(|g| glob_to_regex(g)).collect();
    let exclude: Vec<Regex> = q.exclude.iter().filter_map(|g| glob_to_regex(g)).collect();
    let files = text_files(root, &include, &exclude);
    let limit = if q.max_results == 0 { 5000 } else { q.max_results };
    let searched = files.len();
    let buffers = Arc::new(buffers.clone());
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).clamp(1, 16);
    let chunk = files.len().div_ceil(threads).max(1);
    let mut handles = Vec::new();
    for part in files.chunks(chunk) {
        let part = part.to_vec();
        let re = re.clone();
        let buffers = buffers.clone();
        handles.push(std::thread::spawn(move || {
            let mut found = Vec::new();
            for p in part {
                let text = match buffers.get(&p) {
                    Some(t) => t.clone(),
                    None => match read_text(&p) {
                        Some(t) => t,
                        None => continue,
                    },
                };
                if !re.is_match(&text) {
                    continue;
                }
                let hits = hits_in(&text, &re, limit);
                if !hits.is_empty() {
                    found.push(FileHits { path: p, hits });
                }
            }
            found
        }));
    }
    let mut files: Vec<FileHits> = handles.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect();
    files.sort_by(|a, b| a.path.cmp(&b.path));
    let mut total = 0;
    let mut truncated = false;
    let mut kept = Vec::new();
    for mut f in files {
        if total >= limit {
            truncated = true;
            break;
        }
        if total + f.hits.len() > limit {
            f.hits.truncate(limit - total);
            truncated = true;
        }
        total += f.hits.len();
        kept.push(f);
    }
    Ok(SearchResult { files: kept, total, truncated, searched_files: searched })
}

#[derive(Clone, Debug, Serialize)]
pub struct Replaced {
    pub path: PathBuf,
    pub count: usize,
    pub text: String,
}

pub fn replace(
    root: &Path,
    q: &Query,
    replacement: &str,
    only: Option<&[PathBuf]>,
    buffers: &HashMap<PathBuf, String>,
) -> Result<Vec<Replaced>, String> {
    let re = build_regex(q)?;
    let found = search(root, &Query { max_results: 1_000_000, ..q.clone() }, buffers)?;
    let mut out = Vec::new();
    for f in found.files {
        if only.is_some_and(|o| !o.contains(&f.path)) {
            continue;
        }
        let text = match buffers.get(&f.path) {
            Some(t) => t.clone(),
            None => read_text(&f.path).unwrap_or_default(),
        };
        let count = re.find_iter(&text).filter(|m| m.start() != m.end()).count();
        let new_text = if q.regex {
            re.replace_all(&text, replacement).into_owned()
        } else {
            re.replace_all(&text, regex::NoExpand(replacement)).into_owned()
        };
        if new_text != text {
            out.push(Replaced { path: f.path, count, text: new_text });
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn searches_and_replaces() {
        let dir = std::env::temp_dir().join(format!("cascade-ide-search-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::create_dir_all(dir.join("gen")).unwrap();
        std::fs::write(dir.join("src/a.rs"), "fn main() {\n    let total = 1;\n    println!(\"{}\", total);\n}\n")
            .unwrap();
        std::fs::write(dir.join("src/b.py"), "totals = 2\ntotal = 3\n").unwrap();
        std::fs::write(dir.join("gen/c.rs"), "let total = 9;\n").unwrap();
        std::fs::write(dir.join(".gitignore"), "gen/\n").unwrap();
        std::fs::write(dir.join("bin.dat"), [0u8, 1, 2, b't', b'o', b't', b'a', b'l']).unwrap();
        let q = Query { pattern: "total".into(), whole_word: true, ..Default::default() };
        let r = search(&dir, &q, &HashMap::new()).unwrap();
        assert_eq!(r.total, 3, "{r:?}");
        assert_eq!(r.files.len(), 2);
        let h = &r.files[0].hits[0];
        assert_eq!((h.line, h.col), (2, 9));
        assert_eq!(&h.line_text[h.match_start..h.match_end], "total");
        let q2 = Query { pattern: "total".into(), include: vec!["*.py".into()], ..Default::default() };
        assert_eq!(search(&dir, &q2, &HashMap::new()).unwrap().total, 2);
        let q3 = Query { pattern: r"let (\w+) = (\d+)".into(), regex: true, ..Default::default() };
        let rep = replace(&dir, &q3, "let $1: i32 = $2", None, &HashMap::new()).unwrap();
        assert_eq!(rep.len(), 1);
        assert!(rep[0].text.contains("let total: i32 = 1;"));
        let mut buf = HashMap::new();
        buf.insert(dir.join("src/b.py"), "total = 99\n".to_string());
        let r = search(&dir, &Query { pattern: "99".into(), ..Default::default() }, &buf).unwrap();
        assert_eq!(r.total, 1);
        assert!(glob_to_regex("src/**/*.rs").unwrap().is_match("src/x/y/z.rs"));
        assert!(glob_to_regex("*.{js,ts}").unwrap().is_match("a/b.ts"));
        std::fs::remove_dir_all(dir).ok();
    }
}
