//! Member and method refactorings: inline method, change visibility, change return type, extract interface, move
//! members, introduce parameter object, convert lambdas and extract field.

use super::refactor::{Doc, Edit, Refactoring};
use super::signature::{function_at, params};
use super::syntax::Family;
use crate::lang::analyze::Symbol;
use crate::lang::lexer::{Tok, Token};
use crate::lang::{Language, SymKind};
use regex::Regex;

fn is_name(t: &Token) -> bool {
    matches!(t.kind, Tok::Ident | Tok::Type)
}

fn matching(d: &Doc, sig: &[&Token], open: usize) -> Option<usize> {
    let mut depth = 0i32;
    for (i, t) in sig.iter().enumerate().skip(open) {
        match d.tok(t) {
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

fn split_top(d: &Doc, sig: &[&Token], open: usize, close: usize) -> Vec<String> {
    let mut out = Vec::new();
    if close <= open + 1 {
        return out;
    }
    let mut depth = 0;
    let mut start = sig[open + 1].start;
    for t in &sig[open + 1..close] {
        match d.tok(t) {
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" => depth -= 1,
            "," if depth == 0 => {
                out.push(d.text[start..t.start].trim().to_string());
                start = t.end;
            }
            _ => {}
        }
    }
    out.push(d.text[start..sig[close].start].trim().to_string());
    out
}

fn body_range(d: &Doc, s: &Symbol) -> (usize, usize) {
    (d.line_start(s.line as usize), d.line_end(s.end_line.max(s.line) as usize))
}

fn substitute(d: &Doc, expr_from: usize, expr_to: usize, map: &[(String, String)]) -> String {
    let toks: Vec<&Token> = d.a.tokens.iter().filter(|t| t.start >= expr_from && t.end <= expr_to).collect();
    let mut out = String::new();
    let mut last = expr_from;
    for (i, t) in toks.iter().enumerate() {
        if is_name(t)
            && !(i > 0 && matches!(d.tok(toks[i - 1]), "." | "->" | "::"))
            && let Some((_, v)) = map.iter().find(|(k, _)| k == d.tok(t))
        {
            out.push_str(&d.text[last..t.start]);
            let simple = v.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '.')
                || (v.starts_with('"') || v.starts_with('\'')) && v.len() >= 2 && v.ends_with(&v[..1]);
            out.push_str(&if simple { v.clone() } else { format!("({v})") });
            last = t.end;
        }
    }
    out.push_str(&d.text[last..expr_to]);
    out
}

pub fn inline_method(lang: &Language, text: &str, offset: usize) -> Result<Refactoring, String> {
    let d = Doc::new(lang, text);
    let sig = d.sig();
    let t = function_at(&d, &sig, offset).ok_or("put the cursor on a function")?;
    let name = t.symbol.name.clone();
    let ps: Vec<String> = params(&d, &sig, &t).into_iter().filter(|p| !p.receiver).map(|p| p.name).collect();
    let (fs, fe) = body_range(&d, t.symbol);
    let open_body = (t.close + 1..sig.len())
        .find(|&i| matches!(d.tok(sig[i]), "{" | ":" | "=" | "=>"))
        .ok_or("could not find the function body")?;
    let body_text = if d.tok(sig[open_body]) == "{" {
        let close = matching(&d, &sig, open_body).ok_or("unbalanced body")?;
        d.text[sig[open_body].end..sig[close].start].trim().to_string()
    } else {
        d.text[sig[open_body].end..fe].trim().to_string()
    };
    let lines: Vec<&str> = body_text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("//") && !l.starts_with('#'))
        .collect();
    let single = if lines.len() == 1 {
        let l = lines[0].trim_end_matches(';');
        Some(l.strip_prefix("return ").unwrap_or(l).to_string())
    } else if d.fam == Family::Rust && lines.last().is_some_and(|l| !l.ends_with(';')) && lines.len() == 1 {
        Some(lines[0].to_string())
    } else {
        None
    };
    let mut edits = Vec::new();
    let mut warnings = Vec::new();
    let mut inlined = 0;
    for i in 0..sig.len().saturating_sub(1) {
        if d.tok(sig[i]) != name || d.tok(sig[i + 1]) != "(" || i == t.name_idx {
            continue;
        }
        if i > 0 && matches!(d.tok(sig[i - 1]), "fn" | "def" | "function" | "func" | "fun") {
            continue;
        }
        let Some(close) = matching(&d, &sig, i + 1) else { continue };
        let args = split_top(&d, &sig, i + 1, close);
        let map: Vec<(String, String)> = ps.iter().cloned().zip(args.iter().cloned()).collect();
        if sig[i].start >= fs && sig[i].start <= fe {
            continue;
        }
        let receiver = i >= 2 && matches!(d.tok(sig[i - 1]), "." | "->" | "::");
        if receiver && t.symbol.kind == SymKind::Function {
            continue;
        }
        let call_start = if receiver { sig[i - 2].start } else { sig[i].start };
        if receiver && !matches!(d.tok(sig[i - 2]), "self" | "this") {
            warnings.push(format!("skipped a call on another object at line {}", sig[i].line));
            continue;
        }
        let tmp = Doc::new(lang, &body_text);
        let replaced = substitute(&tmp, 0, body_text.len(), &map);
        match &single {
            Some(expr) => {
                let tmp = Doc::new(lang, expr);
                let e = substitute(&tmp, 0, expr.len(), &map);
                edits.push(Edit {
                    start: call_start,
                    end: sig[close].end,
                    text: if e.contains(' ') { format!("({e})") } else { e },
                });
                inlined += 1;
            }
            None => {
                let line_no = d.line_of(call_start);
                let ls = d.line_start(line_no);
                let le = d.line_end(line_no);
                let stmt = d.text[ls..le].trim().trim_end_matches(';');
                if stmt != d.text[call_start..sig[close].end].trim() || replaced.contains("return") {
                    warnings.push(format!("skipped the call at line {line_no}: only calls used as whole statements can inline multi-line bodies"));
                    continue;
                }
                let indent = d.indent_of(line_no);
                let block: String = replaced.lines().map(|l| format!("{indent}{}\n", l.trim_start())).collect();
                edits.push(Edit { start: ls, end: (le + 1).min(text.len()), text: block });
                inlined += 1;
            }
        }
    }
    if inlined == 0 {
        return Err(if warnings.is_empty() {
            format!("`{name}` is not called in this file")
        } else {
            warnings.join("; ")
        });
    }
    if warnings.is_empty() {
        let mut start = fs;
        while start > 0 {
            let prev_line = d.line_of(start - 1);
            let t = d.text[d.line_start(prev_line)..d.line_end(prev_line)].trim();
            if t.starts_with("///")
                || t.starts_with("#[")
                || t.starts_with('@')
                || t.starts_with("/**")
                || t.starts_with('*')
            {
                start = d.line_start(prev_line);
            } else {
                break;
            }
        }
        edits.push(Edit { start, end: (fe + 1).min(text.len()), text: String::new() });
    } else {
        warnings.push(format!("kept `{name}` because some calls were not inlined"));
    }
    Ok(Refactoring { edits, cursor: None, warnings })
}

pub fn change_visibility(lang: &Language, text: &str, offset: usize, to: &str) -> Result<Refactoring, String> {
    let d = Doc::new(lang, text);
    let line = d.line_of(offset);
    let s =
        d.a.symbols
            .iter()
            .filter(|s| {
                s.line as usize == line
                    || (s.line as usize) < line && s.end_line as usize >= line && !matches!(s.kind, SymKind::Variable)
            })
            .max_by_key(|s| s.line)
            .ok_or("put the cursor on a declaration")?;
    let ls = d.line_start(s.line as usize);
    let le = d.line_end(s.line as usize);
    let decl = &text[ls..le];
    let indent: String = decl.chars().take_while(|c| c.is_whitespace()).collect();
    let body = decl.trim_start();
    let (re, replacement) = match d.fam {
        Family::Rust => (
            Regex::new(r"^pub(\([^)]*\))?\s+").unwrap(),
            match to {
                "private" => String::new(),
                "crate" => "pub(crate) ".into(),
                "super" => "pub(super) ".into(),
                _ => "pub ".into(),
            },
        ),
        Family::Java
        | Family::CSharp
        | Family::Ts
        | Family::Php
        | Family::Kotlin
        | Family::Scala
        | Family::Dart
        | Family::Swift
        | Family::Cpp => (
            Regex::new(r"^(public|private|protected|internal|fileprivate|open)\s+(internal\s+)?").unwrap(),
            match to {
                "package" | "default" => String::new(),
                v => format!("{v} "),
            },
        ),
        Family::Go => {
            let first = s.name.chars().next().unwrap_or('a');
            let renamed: String = if to == "public" {
                first.to_uppercase().chain(s.name.chars().skip(1)).collect()
            } else {
                first.to_lowercase().chain(s.name.chars().skip(1)).collect()
            };
            let refs = crate::lang::index::references_in(lang, text, &s.name, std::path::Path::new(""));
            let edits = refs.into_iter().map(|r| Edit { start: r.start, end: r.end, text: renamed.clone() }).collect();
            return Ok(Refactoring {
                edits,
                cursor: None,
                warnings: vec![
                    "Go visibility is the first letter; references in other packages are not renamed".into(),
                ],
            });
        }
        Family::Python => {
            let bare = s.name.trim_start_matches('_');
            let renamed = match to {
                "private" => format!("__{bare}"),
                "protected" => format!("_{bare}"),
                _ => bare.to_string(),
            };
            let refs = crate::lang::index::references_in(lang, text, &s.name, std::path::Path::new(""));
            return Ok(Refactoring {
                edits: refs.into_iter().map(|r| Edit { start: r.start, end: r.end, text: renamed.clone() }).collect(),
                cursor: None,
                warnings: vec!["Python visibility is a naming convention; only this file was updated".into()],
            });
        }
        _ => return Err("changing visibility is not supported for this language".into()),
    };
    let stripped = re.replace(body, "").into_owned();
    Ok(Refactoring {
        edits: vec![Edit { start: ls, end: le, text: format!("{indent}{replacement}{stripped}") }],
        cursor: None,
        warnings: Vec::new(),
    })
}

pub fn change_return_type(lang: &Language, text: &str, offset: usize, ty: &str) -> Result<Refactoring, String> {
    let d = Doc::new(lang, text);
    let sig = d.sig();
    let t = function_at(&d, &sig, offset).ok_or("put the cursor on a function")?;
    let after = sig[t.close].end;
    let body_at = (t.close + 1..sig.len())
        .find(|&i| matches!(d.tok(sig[i]), "{" | ";" | "=>" | "where"))
        .map(|i| sig[i].start)
        .unwrap_or(d.line_end(t.symbol.line as usize));
    let between = &text[after..body_at];
    let edit = match d.fam {
        Family::Rust | Family::Python | Family::Swift => {
            let arrow = if d.fam == Family::Python { ":" } else { "" };
            if let Some(i) = between.find("->") {
                let end = if d.fam == Family::Python {
                    between.rfind(':').unwrap_or(between.len())
                } else {
                    between.trim_end().len()
                };
                Edit {
                    start: after + i,
                    end: after + end,
                    text: if ty.is_empty() || ty == "()" && d.fam == Family::Rust {
                        String::new()
                    } else {
                        format!("-> {ty}")
                    },
                }
            } else if d.fam == Family::Python {
                let colon = between.rfind(':').ok_or("could not find the signature end")?;
                Edit { start: after + colon, end: after + colon, text: format!(" -> {ty}") }
            } else {
                Edit { start: after, end: after, text: format!(" -> {ty}{arrow}") }
            }
        }
        Family::Ts | Family::Kotlin | Family::Scala | Family::Php | Family::Dart if d.fam != Family::Dart => {
            let colon = between.find(':');
            match colon {
                Some(i) => Edit { start: after + i, end: after + between.trim_end().len(), text: format!(": {ty}") },
                None => Edit { start: after, end: after, text: format!(": {ty}") },
            }
        }
        Family::Go => Edit {
            start: after,
            end: after + between.trim_end().len(),
            text: if ty.is_empty() { String::new() } else { format!(" {ty}") },
        },
        _ => {
            if t.name_idx == 0 {
                return Err("could not find the return type".into());
            }
            let ty_tok = sig[t.name_idx - 1];
            let mut s = t.name_idx - 1;
            while s > 0 && matches!(d.tok(sig[s]), ">" | "]" | "*" | "&") {
                s -= 1;
                while s > 0 && !matches!(d.tok(sig[s]), "<" | "[") && sig[s].line == ty_tok.line {
                    s -= 1;
                }
                s = s.saturating_sub(1);
            }
            Edit { start: sig[s].start, end: ty_tok.end, text: ty.to_string() }
        }
    };
    Ok(Refactoring {
        edits: vec![edit],
        cursor: None,
        warnings: vec![
            "return statements and callers were not changed; the compiler or inspections will point at mismatches"
                .into(),
        ],
    })
}

pub struct ClassInfo {
    pub name: String,
    pub body_open: usize,
    pub body_close: usize,
    pub header_end: usize,
    pub methods: Vec<(String, String, usize, usize)>,
}

pub fn class_at(lang: &Language, text: &str, offset: usize) -> Result<ClassInfo, String> {
    let d = Doc::new(lang, text);
    let sig = d.sig();
    let line = d.line_of(offset);
    let (ci, c) =
        d.a.symbols
            .iter()
            .enumerate()
            .filter(|(_, s)| {
                matches!(s.kind, SymKind::Class | SymKind::Struct | SymKind::Impl | SymKind::Interface | SymKind::Trait)
                    && s.line as usize <= line
                    && s.end_line as usize >= line
            })
            .max_by_key(|(_, s)| s.line)
            .ok_or("put the cursor inside a class")?;
    let start = d.line_start(c.line as usize);
    let open_i = sig
        .iter()
        .position(|t| t.start >= start && matches!(d.tok(t), "{" | ":") && t.line >= c.line)
        .ok_or("could not find the class body")?;
    let (body_open, body_close) = if d.tok(sig[open_i]) == "{" {
        let close = matching(&d, &sig, open_i).ok_or("unbalanced class body")?;
        (sig[open_i].end, sig[close].start)
    } else {
        (sig[open_i].end, d.line_end(c.end_line as usize))
    };
    let methods =
        d.a.symbols
            .iter()
            .filter(|m| m.container == Some(ci) && matches!(m.kind, SymKind::Method | SymKind::Function))
            .map(|m| {
                let ms = d.line_start(m.line as usize);
                let me = d.line_end(m.end_line.max(m.line) as usize);
                let raw = d.text[ms..d.line_end(m.line as usize)].trim();
                let header = if d.fam == Family::Python {
                    raw.trim_end_matches(':').trim().to_string()
                } else {
                    raw.split('{').next().unwrap_or(raw).trim().trim_end_matches(':').trim().to_string()
                };
                (m.name.clone(), header, ms, (me + 1).min(text.len()))
            })
            .collect();
    Ok(ClassInfo { name: c.name.clone(), body_open, body_close, header_end: sig[open_i].start, methods })
}

pub fn extract_interface(
    lang: &Language,
    text: &str,
    offset: usize,
    iface: &str,
    methods: &[String],
    superclass: bool,
) -> Result<(Refactoring, String), String> {
    let d = Doc::new(lang, text);
    let c = class_at(lang, text, offset)?;
    let chosen: Vec<&(String, String, usize, usize)> = c.methods.iter().filter(|m| methods.contains(&m.0)).collect();
    if chosen.is_empty() {
        return Err("choose at least one method".into());
    }
    let strip_mods = Regex::new(r"^(public|private|protected|internal|static|final|override|async|virtual|abstract|open|suspend|pub(\([^)]*\))?)\s+").unwrap();
    let decl_of = |h: &str| -> String {
        let mut h = h.to_string();
        while let Some(m) = strip_mods.find(&h) {
            h = h[m.end()..].to_string();
        }
        h
    };
    let fam = d.fam;
    let unit = "    ";
    let (new_type, header_edit) = match (fam, superclass) {
        (Family::Java, false) => (
            format!(
                "public interface {iface} {{\n{}}}\n",
                chosen.iter().map(|m| format!("{unit}{};\n", decl_of(&m.1))).collect::<String>()
            ),
            " implements",
        ),
        (Family::Java, true) => (
            format!(
                "public abstract class {iface} {{\n{}}}\n",
                chosen
                    .iter()
                    .map(|m| format!(
                        "{unit}{}\n",
                        text[m.2..m.3]
                            .trim_end()
                            .lines()
                            .map(|l| l.strip_prefix(unit).unwrap_or(l))
                            .collect::<Vec<_>>()
                            .join("\n")
                            .replace('\n', &format!("\n{unit}"))
                    ))
                    .collect::<String>()
            ),
            " extends",
        ),
        (Family::CSharp, _) => (
            format!(
                "public {} {iface}\n{{\n{}}}\n",
                if superclass { "abstract class" } else { "interface" },
                chosen.iter().map(|m| format!("{unit}{};\n", decl_of(&m.1))).collect::<String>()
            ),
            ":",
        ),
        (Family::Ts, false) => (
            format!(
                "export interface {iface} {{\n{}}}\n",
                chosen.iter().map(|m| format!("{unit}{};\n", decl_of(&m.1).trim_end_matches(';'))).collect::<String>()
            ),
            " implements",
        ),
        (Family::Ts, true) => (
            format!(
                "export abstract class {iface} {{\n{}}}\n",
                chosen.iter().map(|m| format!("{unit}abstract {};\n", decl_of(&m.1))).collect::<String>()
            ),
            " extends",
        ),
        (Family::Kotlin, _) => (
            format!(
                "{} {iface} {{\n{}}}\n",
                if superclass { "abstract class" } else { "interface" },
                chosen
                    .iter()
                    .map(|m| format!("{unit}{}{}\n", if superclass { "abstract " } else { "" }, decl_of(&m.1)))
                    .collect::<String>()
            ),
            ":",
        ),
        (Family::Php, _) => (
            format!(
                "interface {iface}\n{{\n{}}}\n",
                chosen.iter().map(|m| format!("{unit}{};\n", m.1.trim())).collect::<String>()
            ),
            " implements",
        ),
        (Family::Python, _) => (
            format!(
                "class {iface}(ABC):\n{}",
                chosen
                    .iter()
                    .map(|m| format!(
                        "{unit}@abstractmethod\n{unit}{}:\n{unit}{unit}...\n\n",
                        m.1.trim().trim_end_matches(':')
                    ))
                    .collect::<String>()
            ),
            "(",
        ),
        (Family::Rust, _) => (
            format!(
                "pub trait {iface} {{\n{}}}\n",
                chosen
                    .iter()
                    .map(|m| format!("{unit}{};\n", decl_of(&m.1).trim_end_matches('{').trim()))
                    .collect::<String>()
            ),
            "",
        ),
        (Family::Go, _) => (
            format!(
                "type {iface} interface {{\n{}}}\n",
                chosen
                    .iter()
                    .map(|m| format!(
                        "\t{}\n",
                        m.1.split_once(')').map(|(_, r)| r.trim()).unwrap_or(&m.1).trim_end_matches('{').trim()
                    ))
                    .collect::<String>()
            ),
            "",
        ),
        _ => return Err("extracting an interface is not supported for this language".into()),
    };
    let mut edits = Vec::new();
    let header = &text[d.line_start(d.line_of(c.header_end))..c.header_end];
    match fam {
        Family::Java | Family::Ts | Family::Php => {
            let hs = d.line_start(d.line_of(c.header_end));
            if header_edit == " implements" && header.contains(" implements ") {
                let i = hs + header.find(" implements ").unwrap() + " implements ".len();
                edits.push(Edit { start: i, end: i, text: format!("{iface}, ") });
            } else if header_edit == " extends" && header.contains(" extends ") {
                return Err(format!("{} already extends a class", c.name));
            } else {
                let at = hs + header.trim_end().len();
                edits.push(Edit { start: at, end: at, text: format!("{header_edit} {iface}") });
            }
        }
        Family::CSharp | Family::Kotlin => {
            let hs = d.line_start(d.line_of(c.header_end));
            let at = hs + header.trim_end().len();
            let sep = if header.contains(':') { ", " } else { " : " };
            edits.push(Edit {
                start: at,
                end: at,
                text: format!("{sep}{iface}{}", if fam == Family::Kotlin && superclass { "()" } else { "" }),
            });
        }
        Family::Python => {
            let hs = d.line_start(d.line_of(c.header_end));
            if let Some(p) = header.find('(') {
                edits.push(Edit { start: hs + p + 1, end: hs + p + 1, text: format!("{iface}, ") });
            } else {
                let colon = hs + header.rfind(':').unwrap_or(header.len());
                edits.push(Edit { start: colon, end: colon, text: format!("({iface})") });
            }
        }
        Family::Rust => {
            let impl_text = format!(
                "\nimpl {iface} for {} {{\n{}}}\n",
                c.name,
                chosen.iter().map(|m| text[m.2..m.3].to_string()).collect::<String>()
            );
            for m in &chosen {
                edits.push(Edit { start: m.2, end: m.3, text: String::new() });
            }
            let end = (c.body_close + 1).min(text.len());
            let nl = text[end..].find('\n').map_or(text.len(), |i| end + i + 1);
            edits.push(Edit { start: nl, end: nl, text: impl_text });
        }
        _ => {}
    }
    if superclass && fam != Family::Rust {
        for m in &chosen {
            if fam == Family::Java {
                edits.push(Edit { start: m.2, end: m.3, text: String::new() });
            }
        }
    }
    let cls_line = d.line_of(c.header_end);
    let mut insert_line = cls_line;
    while insert_line > 1 {
        let t = d.text[d.line_start(insert_line - 1)..d.line_end(insert_line - 1)].trim();
        if t.starts_with('@')
            || t.starts_with("#[")
            || t.starts_with("///")
            || t.starts_with("/**")
            || t.starts_with('*')
        {
            insert_line -= 1;
        } else {
            break;
        }
    }
    let at = d.line_start(insert_line);
    let separate_file = fam == Family::Java || fam == Family::CSharp;
    if !separate_file {
        let pre = if fam == Family::Python && !text.contains("from abc import") {
            "from abc import ABC, abstractmethod\n\n\n"
        } else {
            ""
        };
        edits.push(Edit { start: at, end: at, text: format!("{new_type}\n\n") });
        if !pre.is_empty() {
            edits.push(Edit { start: 0, end: 0, text: pre.into() });
        }
    }
    Ok((
        Refactoring { edits, cursor: None, warnings: Vec::new() },
        if separate_file { new_type } else { String::new() },
    ))
}

pub fn move_members(
    lang: &Language,
    src: &str,
    offset: usize,
    methods: &[String],
    target: &str,
    target_offset: usize,
) -> Result<(Vec<Edit>, Vec<Edit>), String> {
    let c = class_at(lang, src, offset)?;
    let t = class_at(lang, target, target_offset)?;
    let chosen: Vec<&(String, String, usize, usize)> = c.methods.iter().filter(|m| methods.contains(&m.0)).collect();
    if chosen.is_empty() {
        return Err("choose at least one member".into());
    }
    let d = Doc::new(lang, src);
    let src_indent = d.indent_of(d.line_of(chosen[0].2));
    let td = Doc::new(lang, target);
    let tgt_indent =
        td.a.symbols
            .iter()
            .find(|s| {
                matches!(s.kind, SymKind::Method | SymKind::Function | SymKind::Field)
                    && td.line_start(s.line as usize) > t.body_open
                    && td.line_start(s.line as usize) < t.body_close
            })
            .map(|s| td.indent_of(s.line as usize))
            .unwrap_or_else(|| format!("{}    ", td.indent_of(td.line_of(t.header_end))));
    let moved: String = chosen
        .iter()
        .map(|m| {
            let block = &src[m.2..m.3];
            let re_indented: String = block
                .lines()
                .map(|l| {
                    if let Some(r) = l.strip_prefix(src_indent.as_str()) {
                        format!("{tgt_indent}{r}\n")
                    } else {
                        format!("{l}\n")
                    }
                })
                .collect();
            format!("\n{re_indented}")
        })
        .collect();
    let src_edits = chosen.iter().map(|m| Edit { start: m.2, end: m.3, text: String::new() }).collect();
    let insert_at = if td.fam == Family::Python { t.body_close } else { td.line_start(td.line_of(t.body_close)) };
    let tgt_edits = vec![Edit { start: insert_at, end: insert_at, text: moved.trim_start_matches('\n').to_string() }];
    Ok((src_edits, tgt_edits))
}

pub fn introduce_parameter_object(
    lang: &Language,
    text: &str,
    offset: usize,
    class_name: &str,
    chosen: &[String],
) -> Result<(String, Vec<super::signature::NewParam>, Refactoring, super::signature::Signature), String> {
    let d = Doc::new(lang, text);
    let sig = d.sig();
    let t = function_at(&d, &sig, offset).ok_or("put the cursor on a function")?;
    let all = params(&d, &sig, &t);
    let own: Vec<&super::signature::Param> = all.iter().filter(|p| !p.receiver).collect();
    let picked: Vec<&&super::signature::Param> = own.iter().filter(|p| chosen.contains(&p.name)).collect();
    if picked.len() < 2 {
        return Err("choose at least two parameters".into());
    }
    let lower = {
        let mut c = class_name.chars();
        c.next().map(|f| f.to_lowercase().chain(c).collect::<String>()).unwrap_or_default()
    };
    let pname = match d.fam {
        Family::Rust | Family::Python | Family::Ruby => class_name
            .chars()
            .enumerate()
            .flat_map(|(i, c)| {
                if c.is_uppercase() && i > 0 { vec!['_', c.to_ascii_lowercase()] } else { vec![c.to_ascii_lowercase()] }
            })
            .collect(),
        _ => lower,
    };
    let field = |p: &super::signature::Param| -> String {
        let ty = p.text.split_once(':').map(|(_, t)| t.split('=').next().unwrap_or("").trim().to_string());
        match d.fam {
            Family::Rust => format!("    pub {}: {},", p.name, ty.unwrap_or_else(|| "()".into())),
            Family::Python => format!("    {}: {}", p.name, ty.unwrap_or_else(|| "object".into())),
            Family::Ts => format!("  {}: {};", p.name, ty.unwrap_or_else(|| "unknown".into())),
            Family::Go => format!(
                "\t{}",
                p.text
                    .trim()
                    .split_once(' ')
                    .map(|(n, t)| format!("{} {t}", capitalize(n)))
                    .unwrap_or_else(|| p.text.clone())
            ),
            Family::Kotlin => format!("val {}", p.text.trim()),
            _ => p.text.trim().to_string(),
        }
    };
    let decl = match d.fam {
        Family::Rust => format!(
            "#[derive(Debug, Clone)]\npub struct {class_name} {{\n{}\n}}\n\n",
            picked.iter().map(|p| field(p)).collect::<Vec<_>>().join("\n")
        ),
        Family::Python => format!(
            "@dataclass\nclass {class_name}:\n{}\n\n\n",
            picked.iter().map(|p| field(p)).collect::<Vec<_>>().join("\n")
        ),
        Family::Ts => format!(
            "export interface {class_name} {{\n{}\n}}\n\n",
            picked.iter().map(|p| field(p)).collect::<Vec<_>>().join("\n")
        ),
        Family::Go => format!(
            "type {class_name} struct {{\n{}\n}}\n\n",
            picked.iter().map(|p| field(p)).collect::<Vec<_>>().join("\n")
        ),
        Family::Java => format!(
            "record {class_name}({}) {{}}\n\n",
            picked.iter().map(|p| p.text.trim().to_string()).collect::<Vec<_>>().join(", ")
        ),
        Family::Kotlin => {
            format!("data class {class_name}({})\n\n", picked.iter().map(|p| field(p)).collect::<Vec<_>>().join(", "))
        }
        Family::CSharp => format!(
            "public record {class_name}({});\n\n",
            picked
                .iter()
                .map(|p| {
                    let mut w = p.text.trim().rsplitn(2, ' ');
                    let n = w.next().unwrap_or("");
                    let ty = w.next().unwrap_or("object");
                    format!("{ty} {}", capitalize(n))
                })
                .collect::<Vec<_>>()
                .join(", ")
        ),
        _ => return Err("introducing a parameter object is not supported for this language".into()),
    };
    let access = |n: &str| -> String {
        match d.fam {
            Family::Go | Family::CSharp => format!("{pname}.{}", capitalize(n)),
            Family::Java => format!("{pname}.{n}()"),
            _ => format!("{pname}.{n}"),
        }
    };
    let obj_ty = match d.fam {
        Family::Rust => format!("{pname}: {class_name}"),
        Family::Python | Family::Ts | Family::Kotlin => format!("{pname}: {class_name}"),
        Family::Go => format!("{pname} {class_name}"),
        _ => format!("{class_name} {pname}"),
    };
    let mut spec: Vec<super::signature::NewParam> = Vec::new();
    let first_idx = own.iter().position(|p| chosen.contains(&p.name)).unwrap_or(0);
    for (i, p) in own.iter().enumerate() {
        if chosen.contains(&p.name) {
            if i == first_idx {
                spec.push(super::signature::NewParam {
                    from: None,
                    name: pname.clone(),
                    text: obj_ty.clone(),
                    default: String::new(),
                });
            }
            continue;
        }
        spec.push(super::signature::NewParam {
            from: Some(i),
            name: p.name.clone(),
            text: p.text.clone(),
            default: String::new(),
        });
    }
    let s = super::signature::change_signature(lang, text, sig[t.name_idx].start, &spec, None)?;
    let mut edits = s.decl_edits.clone();
    let (fs, fe) = body_range(&d, t.symbol);
    for (i, tok) in sig.iter().enumerate() {
        if tok.start <= sig[t.close].end || tok.start > fe || tok.start < fs || !is_name(tok) {
            continue;
        }
        if i > 0 && matches!(d.tok(sig[i - 1]), "." | "->" | "::") {
            continue;
        }
        if chosen.iter().any(|c| c == d.tok(tok).trim_start_matches('$')) {
            edits.push(Edit { start: tok.start, end: tok.end, text: access(d.tok(tok)) });
        }
    }
    let mut insert_line = t.symbol.line as usize;
    while insert_line > 1 {
        let l = d.text[d.line_start(insert_line - 1)..d.line_end(insert_line - 1)].trim();
        if l.starts_with('@')
            || l.starts_with("#[")
            || l.starts_with("///")
            || l.starts_with("/**")
            || l.starts_with('*')
            || l.starts_with("//")
        {
            insert_line -= 1;
        } else {
            break;
        }
    }
    let top =
        d.a.symbols
            .iter()
            .filter(|x| x.depth == 0 && x.line as usize <= insert_line && x.end_line as usize >= insert_line)
            .min_by_key(|x| x.line)
            .map(|x| x.line as usize)
            .unwrap_or(insert_line);
    let at =
        d.line_start(if d.fam == Family::Java || d.fam == Family::CSharp { insert_line } else { top.min(insert_line) });
    let indent =
        if d.fam == Family::Java || d.fam == Family::CSharp { d.indent_of(insert_line) } else { String::new() };
    edits.push(Edit {
        start: at,
        end: at,
        text: decl.lines().map(|l| if l.is_empty() { "\n".to_string() } else { format!("{indent}{l}\n") }).collect(),
    });
    if d.fam == Family::Python && !text.contains("from dataclasses import") {
        edits.push(Edit { start: 0, end: 0, text: "from dataclasses import dataclass\n".into() });
    }
    let ctor = match d.fam {
        Family::Rust => format!(
            "{class_name} {{ {} }}",
            picked.iter().map(|p| format!("{}: {{{}}}", p.name, p.name)).collect::<Vec<_>>().join(", ")
        ),
        Family::Ts => format!(
            "{{ {} }}",
            picked.iter().map(|p| format!("{}: {{{}}}", p.name, p.name)).collect::<Vec<_>>().join(", ")
        ),
        Family::Go => format!(
            "{class_name}{{{}}}",
            picked.iter().map(|p| format!("{}: {{{}}}", capitalize(&p.name), p.name)).collect::<Vec<_>>().join(", ")
        ),
        Family::Java | Family::CSharp => format!(
            "new {class_name}({})",
            picked.iter().map(|p| format!("{{{}}}", p.name)).collect::<Vec<_>>().join(", ")
        ),
        _ => {
            format!("{class_name}({})", picked.iter().map(|p| format!("{{{}}}", p.name)).collect::<Vec<_>>().join(", "))
        }
    };
    Ok((ctor, spec, Refactoring { edits, cursor: None, warnings: Vec::new() }, s))
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

#[allow(clippy::too_many_arguments)]
pub fn object_calls(
    lang: &Language,
    text: &str,
    name: &str,
    old: &[super::signature::Param],
    spec: &[super::signature::NewParam],
    ctor: &str,
    chosen: &[String],
    skip: Option<usize>,
) -> Vec<Edit> {
    let own: Vec<&super::signature::Param> = old.iter().filter(|p| !p.receiver).collect();
    let mut spec2: Vec<super::signature::NewParam> = spec.to_vec();
    let d = Doc::new(lang, text);
    let sig = d.sig();
    let mut edits = Vec::new();
    for i in 0..sig.len().saturating_sub(1) {
        if d.tok(sig[i]) != name || d.tok(sig[i + 1]) != "(" || Some(sig[i].start) == skip {
            continue;
        }
        if i > 0 && matches!(d.tok(sig[i - 1]), "fn" | "def" | "function" | "func" | "fun") {
            continue;
        }
        let Some(close) = matching(&d, &sig, i + 1) else { continue };
        let args = split_top(&d, &sig, i + 1, close);
        let mut c = ctor.to_string();
        for (k, p) in own.iter().enumerate() {
            if chosen.contains(&p.name) {
                c = c.replace(&format!("{{{}}}", p.name), args.get(k).map(String::as_str).unwrap_or("todo!()"));
            }
        }
        for sp in &mut spec2 {
            if sp.from.is_none() {
                sp.default = c.clone();
            }
        }
        let e = super::signature::update_calls(
            lang,
            &text[..sig[close].end.min(text.len())],
            name,
            old,
            &spec2,
            skip,
            None,
        );
        if let Some(last) = e.into_iter().find(|e| e.start == sig[i + 1].end) {
            edits.push(last);
        }
    }
    edits
}

pub fn convert_lambda(lang: &Language, text: &str, offset: usize) -> Result<Refactoring, String> {
    let d = Doc::new(lang, text);
    let line = d.line_of(offset);
    let ls = d.line_start(line);
    let le = d.line_end(line);
    let l = &text[ls..le];
    match d.fam {
        Family::Js | Family::Ts => {
            let func = Regex::new(r"function\s*(\w*)\s*\(([^)]*)\)\s*\{").unwrap();
            let arrow = Regex::new(r"(async\s+)?\(([^)]*)\)\s*=>\s*").unwrap();
            if let Some(m) = func.captures(l) {
                let whole = m.get(0).unwrap();
                return Ok(Refactoring {
                    edits: vec![Edit {
                        start: ls + whole.start(),
                        end: ls + whole.end(),
                        text: format!("({}) => {{", &m[2]),
                    }],
                    cursor: None,
                    warnings: if l.contains("this") {
                        vec!["arrow functions keep the outer `this`".into()]
                    } else {
                        Vec::new()
                    },
                });
            }
            if let Some(m) = arrow.captures(l) {
                let whole = m.get(0).unwrap();
                let rest = &l[whole.end()..];
                let asy = m.get(1).map_or("", |x| x.as_str());
                if rest.trim_start().starts_with('{') {
                    return Ok(Refactoring {
                        edits: vec![Edit {
                            start: ls + whole.start(),
                            end: ls + whole.end() + (rest.len() - rest.trim_start().len()) + 1,
                            text: format!("{asy}function ({}) {{", &m[2]),
                        }],
                        cursor: None,
                        warnings: Vec::new(),
                    });
                }
                let mut depth = 0i32;
                let mut body_end = rest.trim_end().len();
                for (i, ch) in rest.char_indices() {
                    match ch {
                        '(' | '[' | '{' => depth += 1,
                        ')' | ']' | '}' if depth == 0 => {
                            body_end = i;
                            break;
                        }
                        ')' | ']' | '}' => depth -= 1,
                        ';' | ',' if depth == 0 => {
                            body_end = i;
                            break;
                        }
                        _ => {}
                    }
                }
                let expr = rest[..body_end].trim();
                return Ok(Refactoring {
                    edits: vec![Edit {
                        start: ls + whole.start(),
                        end: ls + whole.end() + body_end,
                        text: format!("{asy}function ({}) {{ return {expr}; }}", &m[2]),
                    }],
                    cursor: None,
                    warnings: Vec::new(),
                });
            }
            Err("put the cursor on a function expression or arrow function".into())
        }
        Family::Python => {
            let lam = Regex::new(r"^(\s*)(\w+)\s*=\s*lambda\s*([^:]*):\s*(.+)$").unwrap();
            if let Some(m) = lam.captures(l) {
                return Ok(Refactoring {
                    edits: vec![Edit {
                        start: ls,
                        end: le,
                        text: format!("{0}def {1}({2}):\n{0}    return {3}", &m[1], &m[2], m[3].trim(), m[4].trim()),
                    }],
                    cursor: None,
                    warnings: Vec::new(),
                });
            }
            let def = Regex::new(r"^(\s*)def\s+(\w+)\s*\(([^)]*)\)\s*(->[^:]*)?:\s*$").unwrap();
            if let Some(m) = def.captures(l) {
                let next_line = line + 1;
                let body = text[d.line_start(next_line)..d.line_end(next_line)].trim();
                if let Some(expr) = body.strip_prefix("return ") {
                    let after = d.line_end(next_line);
                    let following = text[after..].lines().nth(1).unwrap_or("");
                    if following.starts_with(&format!("{}    ", &m[1])) && !following.trim().is_empty() {
                        return Err("only single-expression functions can become lambdas".into());
                    }
                    return Ok(Refactoring {
                        edits: vec![Edit {
                            start: ls,
                            end: after,
                            text: format!("{}{} = lambda {}: {expr}", &m[1], &m[2], m[3].trim()),
                        }],
                        cursor: None,
                        warnings: Vec::new(),
                    });
                }
            }
            Err("put the cursor on a lambda assignment or a single-return function".into())
        }
        Family::Java => {
            let anon = Regex::new(r"new\s+(\w+)(<[^>]*>)?\s*\(\s*\)\s*\{").unwrap();
            let Some(m) = anon.captures(l) else { return Err("put the cursor on an anonymous class".into()) };
            let start = ls + m.get(0).unwrap().start();
            let sig = d.sig();
            let open = sig.iter().position(|t| t.start >= start && d.tok(t) == "{").ok_or("no body")?;
            let close = matching(&d, &sig, open).ok_or("unbalanced")?;
            let body = &text[sig[open].end..sig[close].start];
            let meth = Regex::new(r"(?s)(?:@Override\s*)?(?:public\s+)?[\w<>\[\], ?]+\s+\w+\s*\(([^)]*)\)\s*(?:throws [\w, .]+)?\{(.*)\}\s*$").unwrap();
            let c = meth.captures(body.trim()).ok_or("the anonymous class must have exactly one method")?;
            let params: Vec<String> = c[1]
                .split(',')
                .map(|p| p.split_whitespace().last().unwrap_or("").to_string())
                .filter(|p| !p.is_empty())
                .collect();
            let inner = c[2].trim();
            let lambda_body = if let Some(e) = inner.strip_prefix("return ").filter(|e| e.matches(';').count() == 1) {
                e.trim_end_matches(';').to_string()
            } else {
                format!("{{\n{inner}\n}}")
            };
            Ok(Refactoring {
                edits: vec![Edit {
                    start,
                    end: sig[close].end,
                    text: format!("({}) -> {lambda_body}", params.join(", ")),
                }],
                cursor: None,
                warnings: Vec::new(),
            })
        }
        _ => Err("lambda conversion is available for JavaScript/TypeScript, Python and Java".into()),
    }
}

pub fn extract_field(lang: &Language, text: &str, start: usize, end: usize, name: &str) -> Result<Refactoring, String> {
    let d = Doc::new(lang, text);
    let expr = text.get(start..end).ok_or("invalid selection")?.trim().to_string();
    if expr.is_empty() {
        return Err("select an expression".into());
    }
    let c = class_at(lang, text, start)?;
    let ty = super::signature::infer_type(d.fam, &expr);
    let (decl, usage) = match d.fam {
        Family::Java => (
            format!("private final {} {name} = {expr};", ty.unwrap_or("var").replace("var", "Object")),
            name.to_string(),
        ),
        Family::CSharp => (format!("private readonly {} {name} = {expr};", ty.unwrap_or("object")), name.to_string()),
        Family::Ts => (format!("private readonly {name} = {expr};"), format!("this.{name}")),
        Family::Kotlin => (format!("private val {name} = {expr}"), name.to_string()),
        Family::Php => (format!("private ${name} = {expr};"), format!("$this->{name}")),
        Family::Python => {
            let init = c.methods.iter().find(|m| m.0 == "__init__");
            return match init {
                Some(m) => {
                    let body_indent = text[m.2..m.3]
                        .lines()
                        .nth(1)
                        .map(|l| l.chars().take_while(|c| c.is_whitespace()).collect::<String>())
                        .unwrap_or_else(|| "        ".into());
                    let header_end = text[m.2..].find('\n').map_or(m.3, |i| m.2 + i + 1);
                    Ok(Refactoring {
                        edits: vec![
                            Edit {
                                start: header_end,
                                end: header_end,
                                text: format!("{body_indent}self.{name} = {expr}\n"),
                            },
                            Edit { start, end, text: format!("self.{name}") },
                        ],
                        cursor: None,
                        warnings: Vec::new(),
                    })
                }
                None => {
                    let indent = "    ";
                    Ok(Refactoring {
                        edits: vec![
                            Edit {
                                start: c.body_open,
                                end: c.body_open,
                                text: format!("\n{indent}def __init__(self):\n{indent}{indent}self.{name} = {expr}\n"),
                            },
                            Edit { start, end, text: format!("self.{name}") },
                        ],
                        cursor: None,
                        warnings: Vec::new(),
                    })
                }
            };
        }
        _ => return Err("extracting a field is available for Java, C#, TypeScript, Kotlin, PHP and Python".into()),
    };
    let first_member = c.methods.first().map(|m| m.2).unwrap_or(c.body_close);
    let indent = d.indent_of(d.line_of(first_member.max(c.body_open + 1)));
    let indent = if indent.is_empty() { "    ".to_string() } else { indent };
    let at = d.line_start(d.line_of(c.body_open) + 1);
    Ok(Refactoring {
        edits: vec![Edit { start: at, end: at, text: format!("{indent}{decl}\n\n") }, Edit { start, end, text: usage }],
        cursor: None,
        warnings: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::super::refactor::apply;
    use super::*;
    use crate::lang::for_path;
    use std::path::Path;

    fn l(p: &str) -> &'static Language {
        for_path(Path::new(p)).unwrap()
    }

    #[test]
    fn inlines_and_changes() {
        let src = "fn double(x: i32) -> i32 {\n    x * 2\n}\n\nfn main() {\n    let a = double(3 + 1);\n    let b = double(a);\n}\n";
        let r = inline_method(l("a.rs"), src, 4).unwrap();
        assert_eq!(apply(src, &r.edits), "\nfn main() {\n    let a = ((3 + 1) * 2);\n    let b = (a * 2);\n}\n");
        let js = "function log(msg) {\n  console.log(msg);\n  save(msg);\n}\nlog('hi');\n";
        let r = inline_method(l("a.js"), js, 10).unwrap();
        assert_eq!(apply(js, &r.edits), "console.log('hi');\nsave('hi');\n");
        let java = "class A {\n    public void run() {}\n}\n";
        let r = change_visibility(l("A.java"), java, java.find("run").unwrap(), "private").unwrap();
        assert_eq!(apply(java, &r.edits), "class A {\n    private void run() {}\n}\n");
        let rs = "pub(crate) fn go() {}\n";
        assert_eq!(apply(rs, &change_visibility(l("a.rs"), rs, 12, "private").unwrap().edits), "fn go() {}\n");
        let rs = "fn go(a: u8) -> u8 { a }\n";
        assert_eq!(
            apply(rs, &change_return_type(l("a.rs"), rs, 3, "u16").unwrap().edits),
            "fn go(a: u8) -> u16 { a }\n"
        );
        let ts = "function f(a: number) { return a; }\n";
        assert_eq!(
            apply(ts, &change_return_type(l("a.ts"), ts, 10, "number").unwrap().edits),
            "function f(a: number): number { return a; }\n"
        );
        let py = "def f(a):\n    return a\n";
        assert_eq!(
            apply(py, &change_return_type(l("a.py"), py, 4, "int").unwrap().edits),
            "def f(a) -> int:\n    return a\n"
        );
    }

    #[test]
    fn extracts_and_converts() {
        let java = "class Repo {\n    public User find(int id) { return null; }\n    public void save(User u) {}\n}\n";
        let (r, file) =
            extract_interface(l("Repo.java"), java, 20, "Store", &["find".into(), "save".into()], false).unwrap();
        assert_eq!(
            apply(java, &r.edits),
            "class Repo implements Store {\n    public User find(int id) { return null; }\n    public void save(User u) {}\n}\n"
        );
        assert_eq!(file, "public interface Store {\n    User find(int id);\n    void save(User u);\n}\n");
        let ts = "class Svc {\n  run(x: number): void {}\n}\n";
        let (r, _) = extract_interface(l("a.ts"), ts, 15, "Runner", &["run".into()], false).unwrap();
        assert_eq!(
            apply(ts, &r.edits),
            "export interface Runner {\n    run(x: number): void;\n}\n\n\nclass Svc implements Runner {\n  run(x: number): void {}\n}\n"
        );
        let js = "const f = (a, b) => a + b;\n";
        assert_eq!(
            apply(js, &convert_lambda(l("a.js"), js, 3).unwrap().edits),
            "const f = function (a, b) { return a + b; };\n"
        );
        let js2 = "arr.map(function (x) {\n  return x;\n});\n";
        assert_eq!(
            apply(js2, &convert_lambda(l("a.js"), js2, 3).unwrap().edits),
            "arr.map((x) => {\n  return x;\n});\n"
        );
        let py = "sq = lambda x: x * x\n";
        assert_eq!(apply(py, &convert_lambda(l("a.py"), py, 2).unwrap().edits), "def sq(x):\n    return x * x\n");
        let jv = "class A {\n    Runnable r = new Runnable() {\n        @Override\n        public void run() { go(); }\n    };\n}\n";
        assert_eq!(
            apply(jv, &convert_lambda(l("A.java"), jv, 25).unwrap().edits),
            "class A {\n    Runnable r = () -> {\ngo();\n};\n}\n"
        );
        let tsf = "class A {\n  go() {\n    return fetch('/api');\n  }\n}\n";
        let s = tsf.find("'/api'").unwrap();
        assert_eq!(
            apply(tsf, &extract_field(l("a.ts"), tsf, s, s + 6, "url").unwrap().edits),
            "class A {\n  private readonly url = '/api';\n\n  go() {\n    return fetch(this.url);\n  }\n}\n"
        );
    }

    #[test]
    fn introduces_parameter_object() {
        let py = "def area(w, h, unit):\n    return str(w * h) + unit\n\nprint(area(2, 3, 'm'))\n";
        let (ctor, spec, r, s) =
            introduce_parameter_object(l("a.py"), py, 5, "Size", &["w".into(), "h".into()]).unwrap();
        let calls =
            object_calls(l("a.py"), py, &s.name, &s.old, &spec, &ctor, &["w".into(), "h".into()], Some(s.name_pos));
        let out = apply(py, &super::super::signature::merge(r.edits, calls));
        assert_eq!(
            out,
            "from dataclasses import dataclass\n@dataclass\nclass Size:\n    w: object\n    h: object\n\n\ndef area(size: Size, unit):\n    return str(size.w * size.h) + unit\n\nprint(area(Size(2, 3), 'm'))\n"
        );
    }
}
