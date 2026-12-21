//! The IDE's own language engine: languages, their rules and the analysis, completion and index built on them.

pub mod analyze;
pub mod complete;
pub mod fuzzy;
pub mod index;
pub mod knowledge;
pub mod langs;
pub mod lexer;
pub mod user;

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::OnceLock;

use knowledge::{KNOWLEDGE, Knowledge, PLAIN};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SymKind {
    Function,
    Method,
    Class,
    Struct,
    Enum,
    EnumMember,
    Interface,
    Trait,
    Impl,
    Module,
    Type,
    Variable,
    Constant,
    Field,
    Macro,
}

impl SymKind {
    pub fn label(self) -> &'static str {
        match self {
            SymKind::Function => "function",
            SymKind::Method => "method",
            SymKind::Class => "class",
            SymKind::Struct => "struct",
            SymKind::Enum => "enum",
            SymKind::EnumMember => "enum member",
            SymKind::Interface => "interface",
            SymKind::Trait => "trait",
            SymKind::Impl => "impl",
            SymKind::Module => "module",
            SymKind::Type => "type",
            SymKind::Variable => "variable",
            SymKind::Constant => "constant",
            SymKind::Field => "field",
            SymKind::Macro => "macro",
        }
    }

    pub fn is_container(self) -> bool {
        matches!(
            self,
            SymKind::Class
                | SymKind::Struct
                | SymKind::Enum
                | SymKind::Interface
                | SymKind::Trait
                | SymKind::Impl
                | SymKind::Module
                | SymKind::Function
                | SymKind::Method
        )
    }

    pub fn is_type_like(self) -> bool {
        matches!(
            self,
            SymKind::Class | SymKind::Struct | SymKind::Enum | SymKind::Interface | SymKind::Trait | SymKind::Type
        )
    }
}

pub struct Language {
    pub id: String,
    pub name: String,
    pub extensions: Vec<String>,
    pub filenames: Vec<String>,
    pub k: &'static Knowledge,
    pub line_comments: Vec<String>,
    pub block_comment: Option<(String, String)>,

    pub brackets: Vec<(char, char)>,
    pub auto_closing: Vec<langs::Pair>,
    pub snippets: &'static [langs::Snippet],
    keywords: HashSet<String>,
    types: HashSet<String>,
    defs: HashMap<String, SymKind>,
}

impl Language {
    fn norm(&self, word: &str) -> String {
        if self.k.case_insensitive { word.to_lowercase() } else { word.to_string() }
    }
    pub fn is_keyword(&self, word: &str) -> bool {
        self.keywords.contains(&self.norm(word))
    }
    pub fn is_type(&self, word: &str) -> bool {
        self.types.contains(&self.norm(word))
    }
    pub fn def_kind(&self, word: &str) -> Option<SymKind> {
        self.defs.get(&self.norm(word)).copied()
    }
    pub fn keywords(&self) -> impl Iterator<Item = &'static str> {
        self.k.keywords.iter().chain(self.k.types.iter()).copied()
    }
    pub fn is_ident_start(&self, c: char) -> bool {
        c.is_alphabetic() || c == '_' || self.k.ident_start.contains(c)
    }
    pub fn is_ident_char(&self, c: char) -> bool {
        c.is_alphanumeric() || c == '_' || self.k.ident_chars.contains(c)
    }
}

fn set(words: &[&str], ci: bool) -> HashSet<String> {
    words.iter().map(|w| if ci { w.to_lowercase() } else { w.to_string() }).collect()
}

fn build(
    id: &str,
    name: &str,
    extensions: Vec<String>,
    filenames: Vec<String>,
    cfg: Option<&'static langs::Config>,
    snippets: &'static [langs::Snippet],
    k: &'static Knowledge,
) -> Language {
    let ci = k.case_insensitive;
    let mut line_comments: Vec<String> = cfg.and_then(|c| c.line_comment.clone()).into_iter().collect();
    for c in k.line_comments {
        if !line_comments.iter().any(|x| x == c) {
            line_comments.push(c.to_string());
        }
    }

    let block_comment = k
        .block_comment
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .or_else(|| cfg.and_then(|c| c.block_comment.clone()).filter(|(a, _)| a != "\"\"\""));
    let mut brackets: Vec<(char, char)> = cfg
        .map(|c| {
            c.brackets
                .iter()
                .filter_map(|(o, c)| {
                    let (mut o, mut c) = (o.chars(), c.chars());
                    match (o.next(), o.next(), c.next(), c.next()) {
                        (Some(a), None, Some(b), None) => Some((a, b)),
                        _ => None,
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    if brackets.is_empty() {
        brackets = vec![('{', '}'), ('[', ']'), ('(', ')')];
    }
    Language {
        id: id.to_string(),
        name: name.to_string(),
        extensions,
        filenames,
        k,
        line_comments,
        block_comment,
        brackets,
        auto_closing: cfg.map(|c| c.auto_closing.clone()).unwrap_or_default(),
        snippets,
        keywords: set(k.keywords, ci),
        types: set(k.types, ci),
        defs: k.defs.iter().map(|(w, kind)| (if ci { w.to_lowercase() } else { w.to_string() }, *kind)).collect(),
    }
}

fn snippets_for(id: &str, builtin: &'static [langs::Snippet]) -> &'static [langs::Snippet] {
    match user::data().and_then(|u| u.snippets.get(id)) {
        Some(extra) if !extra.is_empty() => {
            Box::leak(builtin.iter().chain(extra.iter()).cloned().collect::<Vec<_>>().into_boxed_slice())
        }
        _ => builtin,
    }
}

pub fn languages() -> &'static [Language] {
    static L: OnceLock<Vec<Language>> = OnceLock::new();
    L.get_or_init(|| {
        let mut out = Vec::new();
        if let Some(u) = user::data() {
            for l in &u.languages {
                out.push(build(
                    &l.id,
                    &l.name,
                    l.extensions.clone(),
                    l.filenames.clone(),
                    Some(l.config),
                    snippets_for(&l.id, &[]),
                    l.knowledge,
                ));
            }
        }
        for e in langs::entries() {
            if out.iter().any(|l| l.id == e.id) {
                continue;
            }
            let k = KNOWLEDGE.iter().find(|k| k.ids.contains(&e.id.as_str())).unwrap_or(&PLAIN);
            out.push(build(
                &e.id,
                &e.name,
                e.extensions.clone(),
                e.filenames.clone(),
                Some(&e.config),
                snippets_for(&e.id, &e.snippets),
                k,
            ));
        }

        for k in KNOWLEDGE {
            for id in k.ids {
                if !out.iter().any(|l| l.id == *id) && !k.extensions.is_empty() {
                    let exts = k.extensions.iter().map(|e| e.to_string()).collect();
                    out.push(build(id, k.name, exts, Vec::new(), None, snippets_for(id, &[]), k));
                }
            }
        }
        out
    })
}

pub fn for_path(path: &Path) -> Option<&'static Language> {
    let name = path.file_name()?.to_string_lossy().to_string();
    let lower = name.to_lowercase();
    let langs = languages();
    if let Some(l) = langs.iter().find(|l| l.filenames.iter().any(|f| f == &name || f.eq_ignore_ascii_case(&name))) {
        return Some(l);
    }
    langs
        .iter()
        .enumerate()
        .flat_map(|(i, l)| l.extensions.iter().map(move |e| (i, l, e)))
        .filter(|(_, _, e)| lower.ends_with(e.as_str()) && lower.len() > e.len())
        .max_by_key(|(i, _, e)| (e.len(), std::cmp::Reverse(*i)))
        .map(|(_, l, _)| l)
        .or_else(|| (lower == "dockerfile" || lower.starts_with("dockerfile.")).then(|| by_id("dockerfile")).flatten())
        .or_else(|| (lower.starts_with(".env.") || lower.ends_with(".env.example")).then(|| by_id("dotenv")).flatten())
        .or_else(|| (lower == "makefile" || lower == "gnumakefile").then(|| by_id("makefile")).flatten())
}

pub fn by_id(id: &str) -> Option<&'static Language> {
    languages().iter().find(|l| l.id == id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_covers_builtin_and_cascade_ide_languages() {
        assert!(languages().len() >= 60, "{}", languages().len());
        assert_eq!(for_path(Path::new("a/main.rs")).unwrap().id, "rust");
        assert_eq!(for_path(Path::new("App.tsx")).unwrap().id, "typescriptreact");
        assert_eq!(for_path(Path::new("x.kt")).unwrap().id, "kotlin");
        assert_eq!(for_path(Path::new("Dockerfile")).unwrap().id, "dockerfile");
        assert_eq!(for_path(Path::new(".env.local")).unwrap().id, "dotenv");
        assert_eq!(for_path(Path::new("Makefile")).unwrap().id, "makefile");
        let py = by_id("python").unwrap();
        assert!(py.is_keyword("def") && py.def_kind("class") == Some(SymKind::Class));
        assert!(py.block_comment.is_none(), "docstrings are strings, not comments");
    }
}
