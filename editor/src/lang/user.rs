//! Languages and snippets the user defines in plain JSON files.

use serde::Deserialize;
use std::collections::HashMap;
use std::path::Path;
use std::sync::OnceLock;

use super::SymKind;
use super::knowledge::{Knowledge, PLAIN, Str};
use super::langs::{Config, Pair, Snippet};

#[derive(Deserialize)]
struct StrDef {
    open: String,
    close: String,
    #[serde(default = "yes")]
    escape: bool,
    #[serde(default)]
    multiline: bool,
}

fn yes() -> bool {
    true
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct LanguageDef {
    id: String,
    name: String,
    extensions: Vec<String>,
    filenames: Vec<String>,
    line_comment: Option<String>,
    block_comment: Option<(String, String)>,
    nested_comments: bool,
    strings: Vec<StrDef>,
    keywords: Vec<String>,
    types: Vec<String>,
    definitions: HashMap<String, String>,
    brackets: Vec<(String, String)>,
    auto_closing: Vec<(String, String)>,
    increase_indent: Option<String>,
    decrease_indent: Option<String>,
    ident_start: String,
    ident_chars: String,
    case_insensitive: bool,
    c_style: bool,
    assign_defs: bool,
    indent_scopes: bool,
    check_brackets: Option<bool>,
    char_literals: bool,
}

#[derive(Deserialize)]
struct SnippetDef {
    prefix: serde_json::Value,
    body: serde_json::Value,
    #[serde(default)]
    description: String,
}

pub struct UserLanguage {
    pub id: String,
    pub name: String,
    pub extensions: Vec<String>,
    pub filenames: Vec<String>,
    pub config: &'static Config,
    pub knowledge: &'static Knowledge,
}

#[derive(Default)]
pub struct UserData {
    pub languages: Vec<UserLanguage>,
    pub snippets: HashMap<String, Vec<Snippet>>,
}

static USER: OnceLock<UserData> = OnceLock::new();

pub fn data() -> Option<&'static UserData> {
    USER.get()
}

fn leak(s: String) -> &'static str {
    Box::leak(s.into_boxed_str())
}

fn leak_all(v: Vec<String>) -> &'static [&'static str] {
    Box::leak(v.into_iter().map(leak).collect::<Vec<_>>().into_boxed_slice())
}

pub fn parse_kind(s: &str) -> Option<SymKind> {
    Some(match s.to_ascii_lowercase().as_str() {
        "function" | "fn" | "func" => SymKind::Function,
        "method" => SymKind::Method,
        "class" => SymKind::Class,
        "struct" => SymKind::Struct,
        "enum" => SymKind::Enum,
        "interface" => SymKind::Interface,
        "trait" => SymKind::Trait,
        "module" | "namespace" | "package" => SymKind::Module,
        "type" => SymKind::Type,
        "variable" | "var" => SymKind::Variable,
        "constant" | "const" => SymKind::Constant,
        "field" | "property" => SymKind::Field,
        "macro" => SymKind::Macro,
        _ => return None,
    })
}

fn to_language(d: LanguageDef, errors: &mut Vec<String>) -> Option<UserLanguage> {
    if d.id.is_empty() || (d.extensions.is_empty() && d.filenames.is_empty()) {
        errors.push("a language needs \"id\" and \"extensions\" or \"filenames\"".into());
        return None;
    }
    let strings: Vec<Str> = if d.strings.is_empty() {
        vec![Str { open: "\"", close: "\"", escape: true, multiline: false }]
    } else {
        d.strings
            .into_iter()
            .map(|s| Str { open: leak(s.open), close: leak(s.close), escape: s.escape, multiline: s.multiline })
            .collect()
    };
    let mut defs = Vec::new();
    for (word, kind) in d.definitions {
        match parse_kind(&kind) {
            Some(k) => defs.push((leak(word), k)),
            None => errors.push(format!("{}: unknown definition kind `{kind}`", d.id)),
        }
    }
    let knowledge: &'static Knowledge = Box::leak(Box::new(Knowledge {
        ids: Box::leak(vec![leak(d.id.clone())].into_boxed_slice()),
        name: leak(d.name.clone()),
        extensions: &[],
        line_comments: &[],
        block_comment: None,
        nested_comments: d.nested_comments,
        strings: Box::leak(strings.into_boxed_slice()),
        char_literals: d.char_literals,
        ident_start: leak(d.ident_start),
        ident_chars: leak(d.ident_chars),
        case_insensitive: d.case_insensitive,
        keywords: leak_all(d.keywords),
        types: leak_all(d.types),
        defs: Box::leak(defs.into_boxed_slice()),
        c_style: d.c_style,
        assign_defs: d.assign_defs,
        indent_scopes: d.indent_scopes,
        check_brackets: d.check_brackets.unwrap_or(true),
        ..PLAIN
    }));
    let pairs = |v: Vec<(String, String)>| {
        v.into_iter()
            .map(|(open, close)| Pair { open, close, not_in: vec!["string".into(), "comment".into()] })
            .collect()
    };
    let config: &'static Config = Box::leak(Box::new(Config {
        line_comment: d.line_comment,
        block_comment: d.block_comment,
        brackets: if d.brackets.is_empty() {
            vec![("{".into(), "}".into()), ("[".into(), "]".into()), ("(".into(), ")".into())]
        } else {
            d.brackets
        },
        auto_closing: pairs(d.auto_closing),
        surrounding: Vec::new(),
        word_pattern: None,
        increase_indent: d.increase_indent,
        decrease_indent: d.decrease_indent,
        on_enter: Vec::new(),
    }));
    Some(UserLanguage {
        name: if d.name.is_empty() { d.id.clone() } else { d.name },
        id: d.id,
        extensions: d
            .extensions
            .into_iter()
            .map(|e| if e.starts_with('.') { e.to_lowercase() } else { format!(".{}", e.to_lowercase()) })
            .collect(),
        filenames: d.filenames,
        config,
        knowledge,
    })
}

fn json_files(dir: &Path) -> Vec<std::path::PathBuf> {
    let mut v: Vec<_> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|x| x == "json" || x == "jsonc" || x == "code-snippets"))
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

pub fn load(dirs: &[&Path]) -> Vec<String> {
    let mut errors = Vec::new();
    let mut data = UserData::default();
    for dir in dirs {
        for path in json_files(&dir.join("languages")) {
            match crate::settings::read_jsonc(&path) {
                Ok(Some(v)) => match serde_json::from_value::<LanguageDef>(v) {
                    Ok(def) => {
                        if let Some(l) = to_language(def, &mut errors) {
                            data.languages.retain(|x| x.id != l.id);
                            data.languages.push(l);
                        }
                    }
                    Err(e) => errors.push(format!("{}: {e}", path.display())),
                },
                Ok(None) => {}
                Err(e) => errors.push(e),
            }
        }
        for path in json_files(&dir.join("snippets")) {
            let lang = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
            match crate::settings::read_jsonc(&path)
                .map(|v| v.map(serde_json::from_value::<HashMap<String, SnippetDef>>))
            {
                Ok(Some(Ok(map))) => {
                    let list = data.snippets.entry(lang).or_default();
                    for (name, s) in map {
                        let prefixes = match s.prefix {
                            serde_json::Value::Array(a) => {
                                a.into_iter().filter_map(|x| x.as_str().map(str::to_string)).collect()
                            }
                            serde_json::Value::String(p) => vec![p],
                            _ => vec![name.clone()],
                        };
                        let body = match s.body {
                            serde_json::Value::Array(a) => {
                                a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join("\n")
                            }
                            serde_json::Value::String(b) => b,
                            _ => String::new(),
                        };
                        list.push(Snippet { name, prefixes, body, description: s.description });
                    }
                }
                Ok(Some(Err(e))) => errors.push(format!("{}: {e}", path.display())),
                Ok(None) => {}
                Err(e) => errors.push(e),
            }
        }
    }
    let _ = USER.set(data);
    errors
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_language_definition() {
        let json = serde_json::json!({
            "id": "mylang", "extensions": ["my"], "line_comment": "--",
            "keywords": ["when", "fn"], "definitions": {"fn": "function"}
        });
        let mut errors = Vec::new();
        let l = to_language(serde_json::from_value(json).unwrap(), &mut errors).unwrap();
        assert!(errors.is_empty());
        assert_eq!(l.extensions, vec![".my"]);
        assert_eq!(l.knowledge.defs[0].1, SymKind::Function);
    }
}
