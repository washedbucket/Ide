//! Change signature: adding, removing and reordering parameters, with every call site updated.

use super::refactor::{Doc, Edit, Refactoring};
use super::syntax::Family;
use crate::lang::analyze::Symbol;
use crate::lang::lexer::{Tok, Token};
use crate::lang::{Language, SymKind};
use serde::{Deserialize, Serialize};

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

#[allow(clippy::needless_range_loop)]
fn split_args(d: &Doc, sig: &[&Token], open: usize, close: usize) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    if close <= open + 1 {
        return out;
    }
    let mut depth = 0i32;
    let mut angle = 0i32;
    let mut start = open + 1;
    for i in open + 1..close {
        match d.tok(sig[i]) {
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" => depth -= 1,
            "<" if depth == 0 && d.fam.types_first() => angle += 1,
            ">" if depth == 0 && angle > 0 => angle -= 1,
            "," if depth == 0 && angle == 0 => {
                out.push((start, i - 1));
                start = i + 1;
            }
            _ => {}
        }
    }
    if start < close {
        out.push((start, close - 1));
    }
    out
}

fn slice<'a>(d: &Doc<'a>, sig: &[&Token], r: (usize, usize)) -> &'a str {
    &d.text[sig[r.0].start..sig[r.1].end]
}

#[derive(Debug, Clone, Serialize)]
pub struct Param {
    pub name: String,
    pub text: String,
    pub receiver: bool,
}

fn param_name(fam: Family, text: &str) -> String {
    let idents: Vec<&str> =
        text.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$')).filter(|w| !w.is_empty()).collect();
    let before = |sep: char| text.split(sep).next().unwrap_or(text);
    let pick_last = |s: &str| {
        s.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
            .rfind(|w| {
                !w.is_empty()
                    && !matches!(
                        *w,
                        "mut"
                            | "ref"
                            | "final"
                            | "const"
                            | "readonly"
                            | "public"
                            | "private"
                            | "protected"
                            | "val"
                            | "var"
                            | "in"
                            | "out"
                            | "params"
                            | "this"
                    )
            })
            .unwrap_or("")
            .to_string()
    };
    let n = match fam {
        Family::Rust | Family::Ts | Family::Kotlin | Family::Swift | Family::Scala | Family::Python => {
            pick_last(before(':').split('=').next().unwrap_or(""))
        }
        Family::Go => idents.first().copied().unwrap_or("").to_string(),
        Family::Java | Family::CSharp | Family::C | Family::Cpp | Family::Dart => pick_last(before('=')),
        _ => pick_last(before('=')),
    };
    n.trim_start_matches('$').to_string()
}

fn is_receiver(text: &str) -> bool {
    let t = text.replace(' ', "");
    matches!(t.as_str(), "self" | "&self" | "&mutself" | "mutself" | "cls" | "this")
        || t.starts_with("self:")
        || t.starts_with("&'") && t.ends_with("self")
}

pub struct Target<'s> {
    pub symbol: &'s Symbol,
    pub name_idx: usize,
    pub open: usize,
    pub close: usize,
}

pub fn function_at<'a, 's>(d: &'s Doc<'a>, sig: &[&Token], offset: usize) -> Option<Target<'s>> {
    let line = d.line_of(offset);
    let on_name = d.a.symbols.iter().filter(|s| matches!(s.kind, SymKind::Function | SymKind::Method)).find(|s| {
        let start = d.line_start(s.line as usize) + s.col as usize - 1;
        offset >= start && offset <= start + s.name.len()
    });
    let s = on_name.or_else(|| d.enclosing(line, &[SymKind::Function, SymKind::Method]).map(|(_, s)| s))?;
    let pos = d.line_start(s.line as usize) + s.col as usize - 1;
    let name_idx = sig
        .iter()
        .position(|t| t.start == pos)
        .or_else(|| sig.iter().position(|t| t.line == s.line && d.tok(t) == s.name))?;
    let open = (name_idx + 1..sig.len().min(name_idx + 40)).find(|&i| d.tok(sig[i]) == "(")?;
    let close = matching(d, sig, open)?;
    Some(Target { symbol: s, name_idx, open, close })
}

pub fn params(d: &Doc, sig: &[&Token], t: &Target) -> Vec<Param> {
    split_args(d, sig, t.open, t.close)
        .into_iter()
        .map(|r| {
            let text = slice(d, sig, r).trim().to_string();
            Param { name: param_name(d.fam, &text), receiver: is_receiver(&text), text }
        })
        .collect()
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct NewParam {
    pub from: Option<usize>,
    pub name: String,
    pub text: String,
    #[serde(default)]
    pub default: String,
}

fn keyword_arg(fam: Family, arg: &str) -> Option<(String, String)> {
    let sep = match fam {
        Family::Python | Family::Kotlin | Family::Scala | Family::R | Family::Julia => "=",
        Family::CSharp | Family::Swift | Family::Php | Family::Dart => ":",
        _ => return None,
    };
    let (k, v) = arg.split_once(sep)?;
    let k = k.trim();
    if k.is_empty()
        || !k.chars().all(|c| c.is_alphanumeric() || c == '_')
        || v.starts_with('=')
        || (sep == "=" && k.chars().next().is_some_and(|c| c.is_ascii_digit()))
    {
        return None;
    }
    Some((k.to_string(), v.trim().to_string()))
}

fn is_declaration(d: &Doc, sig: &[&Token], i: usize) -> bool {
    if i == 0 {
        return false;
    }
    let prev = d.tok(sig[i - 1]);
    matches!(prev, "fn" | "def" | "function" | "func" | "fun" | "sub" | "proc" | "method")
        || (d.fam.types_first()
            && is_name(sig[i - 1])
            && !matches!(
                prev,
                "return"
                    | "new"
                    | "await"
                    | "yield"
                    | "throw"
                    | "else"
                    | "case"
                    | "in"
                    | "is"
                    | "as"
                    | "not"
                    | "and"
                    | "or"
            ))
}

pub fn update_calls(
    lang: &Language,
    text: &str,
    name: &str,
    old: &[Param],
    spec: &[NewParam],
    skip: Option<usize>,
    rename: Option<&str>,
) -> Vec<Edit> {
    let d = Doc::new(lang, text);
    let sig = d.sig();
    let old_args: Vec<&Param> = old.iter().filter(|p| !p.receiver).collect();
    let mut calls: Vec<(usize, usize)> = (0..sig.len().saturating_sub(1))
        .filter(|&i| {
            d.tok(sig[i]) == name
                && d.tok(sig[i + 1]) == "("
                && Some(sig[i].start) != skip
                && !is_declaration(&d, &sig, i)
        })
        .filter_map(|i| matching(&d, &sig, i + 1).map(|c| (i + 1, c)))
        .collect();
    calls.sort_by_key(|(o, c)| sig[*c].start - sig[*o].end);
    let mut done: Vec<Edit> = Vec::new();
    if let Some(n) = rename.filter(|n| *n != name) {
        for (open, _) in &calls {
            done.push(Edit { start: sig[open - 1].start, end: sig[open - 1].end, text: n.to_string() });
        }
    }
    for (open, close) in calls {
        let rewrite = |r: (usize, usize), done: &[Edit]| -> String {
            let (s, e) = (sig[r.0].start, sig[r.1].end);
            let inner: Vec<Edit> = done
                .iter()
                .filter(|x| x.start >= s && x.end <= e)
                .map(|x| Edit { start: x.start - s, end: x.end - s, text: x.text.clone() })
                .collect();
            super::refactor::apply(&text[s..e], &inner).trim().to_string()
        };
        let args: Vec<String> = split_args(&d, &sig, open, close).into_iter().map(|r| rewrite(r, &done)).collect();
        if args.iter().any(|a| a.starts_with("...") || (a.starts_with('*') && d.fam == Family::Python)) {
            continue;
        }
        let mut positional: Vec<&str> = Vec::new();
        let mut keywords: Vec<(String, String)> = Vec::new();
        for a in &args {
            match keyword_arg(d.fam, a) {
                Some(kv) => keywords.push(kv),
                None => positional.push(a),
            }
        }
        let mut out: Vec<String> = Vec::new();
        let mut named = false;
        for p in spec {
            let value = match p.from {
                Some(k) => {
                    let old_name = old_args.get(k).map(|o| o.name.as_str()).unwrap_or("");
                    match positional.get(k) {
                        Some(v) => Some(v.to_string()),
                        None => match keywords.iter().find(|(kk, _)| kk == old_name) {
                            Some((_, v)) => {
                                out.push(keyword_text(d.fam, &p.name, v));
                                named = true;
                                continue;
                            }
                            None => None,
                        },
                    }
                }
                None => (!p.default.is_empty()).then(|| p.default.clone()),
            };
            match value {
                Some(v) if named => out.push(keyword_text(d.fam, &p.name, &v)),
                Some(v) => out.push(v),
                None => named = true,
            }
        }
        for (k, v) in &keywords {
            if !old_args.iter().any(|o| &o.name == k) {
                out.push(keyword_text(d.fam, k, v));
            }
        }
        let (s, e) = (sig[open].end, sig[close].start);
        let new_text = out.join(", ");
        done.retain(|x| !(x.start >= s && x.end <= e));
        if text[s..e].trim() != new_text {
            done.push(Edit { start: s, end: e, text: new_text });
        }
    }
    done
}

fn keyword_text(fam: Family, k: &str, v: &str) -> String {
    match fam {
        Family::CSharp | Family::Swift | Family::Php | Family::Dart => format!("{k}: {v}"),
        _ => format!("{k}={v}"),
    }
}

pub struct Signature {
    pub name: String,
    pub old: Vec<Param>,
    pub decl_edits: Vec<Edit>,
    pub name_pos: usize,
}

pub fn change_signature(
    lang: &Language,
    text: &str,
    offset: usize,
    spec: &[NewParam],
    new_name: Option<&str>,
) -> Result<Signature, String> {
    let d = Doc::new(lang, text);
    let sig = d.sig();
    let t = function_at(&d, &sig, offset).ok_or("put the cursor on a function or method")?;
    let old = params(&d, &sig, &t);
    let non_recv: Vec<&Param> = old.iter().filter(|p| !p.receiver).collect();
    for p in spec {
        if let Some(k) = p.from
            && k >= non_recv.len()
        {
            return Err(format!("parameter {k} does not exist"));
        }
        if !crate::lang::index::is_valid_identifier(lang, p.name.trim_start_matches('$')) {
            return Err(format!("`{}` is not a valid parameter name", p.name));
        }
    }
    let mut names: Vec<&str> = spec.iter().map(|p| p.name.as_str()).collect();
    names.sort();
    if names.windows(2).any(|w| w[0] == w[1]) {
        return Err("two parameters have the same name".into());
    }
    let mut parts: Vec<String> = old.iter().filter(|p| p.receiver).map(|p| p.text.clone()).collect();
    parts.extend(spec.iter().map(|p| p.text.trim().to_string()));
    let mut edits = vec![Edit { start: sig[t.open].end, end: sig[t.close].start, text: parts.join(", ") }];
    let body_end = d.line_end(t.symbol.end_line as usize);
    for p in spec {
        let Some(k) = p.from else { continue };
        let old_name = &non_recv[k].name;
        if old_name == &p.name || old_name.is_empty() {
            continue;
        }
        for (i, tok) in sig.iter().enumerate() {
            if tok.start <= sig[t.close].start || tok.start > body_end {
                continue;
            }
            let txt = d.tok(tok).trim_start_matches('$');
            if txt == old_name && is_name(tok) && (i == 0 || !matches!(d.tok(sig[i - 1]), "." | "->" | "::")) {
                let prefix = if d.tok(tok).starts_with('$') { "$" } else { "" };
                edits.push(Edit {
                    start: tok.start,
                    end: tok.end,
                    text: format!("{prefix}{}", p.name.trim_start_matches('$')),
                });
            }
        }
    }
    let name = t.symbol.name.clone();
    if let Some(n) = new_name.filter(|n| *n != name) {
        if !crate::lang::index::is_valid_identifier(lang, n) {
            return Err(format!("`{n}` is not a valid name"));
        }
        edits.push(Edit { start: sig[t.name_idx].start, end: sig[t.name_idx].end, text: n.to_string() });
    }
    Ok(Signature { name, old, decl_edits: edits, name_pos: sig[t.name_idx].start })
}

pub fn merge(mut a: Vec<Edit>, b: Vec<Edit>) -> Vec<Edit> {
    for e in b {
        if !a.iter().any(|x| x.start < e.end && e.start < x.end || (x.start == e.start && x.end == e.end)) {
            a.push(e);
        }
    }
    a
}

pub fn infer_type(fam: Family, expr: &str) -> Option<&'static str> {
    let e = expr.trim();
    let is_str = (e.starts_with('"') && e.ends_with('"') && e.len() >= 2)
        || (e.starts_with('\'')
            && e.ends_with('\'')
            && e.len() >= 2
            && !matches!(
                fam,
                Family::Rust | Family::Java | Family::C | Family::Cpp | Family::CSharp | Family::Kotlin | Family::Go
            ));
    let is_char = e.starts_with('\'') && e.ends_with('\'') && e.chars().count() <= 4;
    let digits = e.trim_start_matches('-').replace('_', "");
    let is_int = !digits.is_empty()
        && (digits.chars().all(|c| c.is_ascii_digit())
            || digits.starts_with("0x") && digits[2..].chars().all(|c| c.is_ascii_hexdigit()));
    let is_float = !is_int && digits.parse::<f64>().is_ok() && digits.contains('.');
    let is_bool = matches!(e, "true" | "false" | "True" | "False");
    Some(match fam {
        Family::Rust if is_str => "&str",
        Family::Rust if is_char => "char",
        Family::Rust if is_int => "i32",
        Family::Rust if is_float => "f64",
        Family::Rust if is_bool => "bool",
        Family::Java if is_str => "String",
        Family::Java | Family::CSharp | Family::C | Family::Cpp | Family::Dart if is_int => "int",
        Family::Java | Family::CSharp | Family::C | Family::Cpp | Family::Dart if is_float => "double",
        Family::Java | Family::Dart if is_bool => "boolean",
        Family::CSharp | Family::Cpp | Family::C if is_bool => "bool",
        Family::Java | Family::CSharp | Family::C | Family::Cpp if is_char => "char",
        Family::CSharp if is_str => "string",
        Family::Dart if is_str => "String",
        Family::Cpp if is_str => "char*",
        Family::C if is_str => "char*",
        Family::Ts if is_str => "string",
        Family::Ts if is_int || is_float => "number",
        Family::Ts if is_bool => "boolean",
        Family::Kotlin if is_str => "String",
        Family::Kotlin if is_int => "Int",
        Family::Kotlin if is_float => "Double",
        Family::Kotlin if is_bool => "Boolean",
        Family::Swift if is_str => "String",
        Family::Swift if is_int => "Int",
        Family::Swift if is_float => "Double",
        Family::Swift if is_bool => "Bool",
        Family::Go if is_str => "string",
        Family::Go if is_int => "int",
        Family::Go if is_float => "float64",
        Family::Go if is_bool => "bool",
        Family::Scala if is_str => "String",
        Family::Scala if is_int => "Int",
        Family::Scala if is_float => "Double",
        _ => return None,
    })
}

fn needs_type(fam: Family) -> bool {
    matches!(
        fam,
        Family::Rust
            | Family::Java
            | Family::CSharp
            | Family::C
            | Family::Cpp
            | Family::Go
            | Family::Kotlin
            | Family::Swift
            | Family::Scala
            | Family::Dart
            | Family::Ts
    )
}

pub fn param_decl(fam: Family, name: &str, ty: Option<&str>) -> Result<String, String> {
    let ty = match ty {
        Some(t) => t,
        None if matches!(fam, Family::Ts) => "unknown",
        None if needs_type(fam) => {
            return Err("could not infer the parameter type; use Change Signature to add it with a type".into());
        }
        None => {
            return Ok(if fam == Family::Php {
                format!("${}", name.trim_start_matches('$'))
            } else {
                name.to_string()
            });
        }
    };
    Ok(match fam {
        Family::Rust | Family::Ts | Family::Kotlin | Family::Swift | Family::Scala | Family::Python => {
            format!("{name}: {ty}")
        }
        Family::Go => format!("{name} {ty}"),
        _ => format!("{ty} {name}"),
    })
}

fn selection(d: &Doc, sig: &[&Token], start: usize, end: usize) -> Result<(usize, usize, Vec<usize>), String> {
    let raw = &d.text[start.min(d.text.len())..end.min(d.text.len())];
    let lead = raw.len() - raw.trim_start().len();
    let (start, end) = (start + lead, start + lead + raw.trim().len());
    let inside: Vec<usize> = (0..sig.len()).filter(|&i| sig[i].start >= start && sig[i].end <= end).collect();
    if inside.is_empty() || sig[inside[0]].start != start || sig[*inside.last().unwrap()].end != end {
        return Err("select a whole expression".into());
    }
    let mut depth = 0i32;
    for &i in &inside {
        match d.tok(sig[i]) {
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" => depth -= 1,
            ";" if depth == 0 => return Err("select an expression, not a statement".into()),
            _ => {}
        }
        if depth < 0 {
            return Err("the selection is not a complete expression".into());
        }
    }
    if depth != 0 {
        return Err("the selection is not a complete expression".into());
    }
    Ok((start, end, inside))
}

pub fn introduce_parameter(
    lang: &Language,
    text: &str,
    start: usize,
    end: usize,
    name: &str,
) -> Result<(Signature, Vec<NewParam>, Refactoring), String> {
    let d = Doc::new(lang, text);
    let sig = d.sig();
    let (start, end, inside) = selection(&d, &sig, start, end)?;
    let t = function_at(&d, &sig, start).ok_or("the selection must be inside a function")?;
    if sig[t.close].end > start {
        return Err("select an expression inside the function body".into());
    }
    let expr = text[start..end].to_string();
    let old = params(&d, &sig, &t);
    let mut warnings = Vec::new();
    let locals: Vec<&str> = old.iter().map(|p| p.name.as_str()).collect();
    let uses_locals = inside.iter().any(|&i| {
        is_name(sig[i])
            && (i == 0 || d.tok(sig[i - 1]) != ".")
            && (locals.contains(&d.tok(sig[i]))
                || d.a.symbols.iter().any(|s| {
                    s.kind == SymKind::Variable
                        && s.name == d.tok(sig[i])
                        && s.line >= t.symbol.line
                        && s.line <= t.symbol.end_line
                }))
    });
    if uses_locals {
        warnings.push("the expression uses parameters or locals of the function; the callers now pass it as written, so check that it still makes sense there".into());
    }
    let decl = param_decl(d.fam, name, infer_type(d.fam, &expr))?;
    let mut spec: Vec<NewParam> = old
        .iter()
        .filter(|p| !p.receiver)
        .enumerate()
        .map(|(i, p)| NewParam { from: Some(i), name: p.name.clone(), text: p.text.clone(), default: String::new() })
        .collect();
    spec.push(NewParam { from: None, name: name.to_string(), text: decl, default: expr.clone() });
    let s = change_signature(lang, text, sig[t.name_idx].start, &spec, None)?;
    let var = if d.fam == Family::Php { format!("${}", name.trim_start_matches('$')) } else { name.to_string() };
    let mut edits = s.decl_edits.clone();
    edits.push(Edit { start, end, text: var });
    Ok((s, spec, Refactoring { edits, cursor: None, warnings }))
}

pub fn introduce_constant(
    lang: &Language,
    text: &str,
    start: usize,
    end: usize,
    name: &str,
    all: bool,
) -> Result<Refactoring, String> {
    if !crate::lang::index::is_valid_identifier(lang, name) {
        return Err(format!("`{name}` is not a valid name"));
    }
    let d = Doc::new(lang, text);
    let sig = d.sig();
    let (start, end, inside) = selection(&d, &sig, start, end)?;
    let expr = text[start..end].to_string();
    let line = d.line_of(start);
    let ty = infer_type(d.fam, &expr);
    let class = d.enclosing(line, &[SymKind::Class, SymKind::Struct, SymKind::Interface]).map(|(_, s)| s.clone());
    let in_class_family = matches!(d.fam, Family::Java | Family::CSharp | Family::Php | Family::Scala);
    let mut warnings = Vec::new();
    let (insert_at, decl, usage) = if let Some(c) = class.filter(|_| in_class_family) {
        let open_line = (c.line as usize..=c.end_line as usize)
            .find(|&l| d.text[d.line_start(l)..d.line_end(l)].contains('{'))
            .ok_or("could not find the class body")?;
        let indent = format!("{}    ", d.indent_of(c.line as usize));
        let decl = match d.fam {
            Family::Java => {
                format!("private static final {} {name} = {expr};", ty.ok_or("could not infer the constant's type")?)
            }
            Family::CSharp => match ty {
                Some(t) => format!("private const {t} {name} = {expr};"),
                None => format!("private static readonly var {name} = {expr};"),
            },
            Family::Php => format!("private const {name} = {expr};"),
            _ => format!("private val {name} = {expr}"),
        };
        let usage = if d.fam == Family::Php { format!("self::{name}") } else { name.to_string() };
        (d.line_end(open_line) + 1, format!("{indent}{decl}\n"), usage)
    } else {
        let top =
            d.a.symbols
                .iter()
                .filter(|s| s.depth == 0 && s.line as usize <= line && s.end_line as usize >= line)
                .min_by_key(|s| s.line)
                .map(|s| s.line as usize);
        let mut at_line = top.unwrap_or_else(|| d.statement_start_line(line));
        while at_line > 1 {
            let prev = d.text[d.line_start(at_line - 1)..d.line_end(at_line - 1)].trim();
            if prev.starts_with('@')
                || prev.starts_with("#[")
                || prev.starts_with("///")
                || prev.starts_with("/**")
                || prev.starts_with('*')
                || prev.starts_with("//")
            {
                at_line -= 1;
            } else {
                break;
            }
        }
        let decl = match d.fam {
            Family::Rust => format!("const {name}: {} = {expr};", ty.ok_or("could not infer the constant's type")?),
            Family::Js => format!("const {name} = {expr};"),
            Family::Ts => format!("const {name} = {expr};"),
            Family::Go => format!("const {name} = {expr}"),
            Family::Kotlin => match ty {
                Some(_) => format!("private const val {name} = {expr}"),
                None => format!("private val {name} = {expr}"),
            },
            Family::Swift => format!("let {name} = {expr}"),
            Family::C | Family::Cpp => {
                format!("static const {} {name} = {expr};", ty.ok_or("could not infer the constant's type")?)
            }
            Family::Dart => format!("const {name} = {expr};"),
            Family::Lua => format!("local {name} = {expr}"),
            Family::Php => format!("const {name} = {expr};"),
            Family::Java | Family::CSharp => return Err("put the selection inside a class".into()),
            _ => format!("{name} = {expr}"),
        };
        if d.fam == Family::Go && ty.is_none() {
            warnings.push("Go constants must be compile-time values; use var if this is not one".into());
        }
        (d.line_start(at_line), format!("{decl}\n\n"), name.to_string())
    };
    let mut edits = vec![Edit { start: insert_at, end: insert_at, text: decl }];
    let pattern: Vec<&str> = inside.iter().map(|&i| d.tok(sig[i])).collect();
    if all {
        let mut i = 0;
        while i + pattern.len() <= sig.len() {
            if (0..pattern.len()).all(|k| d.tok(sig[i + k]) == pattern[k])
                && (i == 0 || d.tok(sig[i - 1]) != ".")
                && sig[i].start >= insert_at
            {
                edits.push(Edit { start: sig[i].start, end: sig[i + pattern.len() - 1].end, text: usage.clone() });
                i += pattern.len();
            } else {
                i += 1;
            }
        }
    } else {
        edits.push(Edit { start, end, text: usage });
    }
    Ok(Refactoring { edits, cursor: None, warnings })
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

    fn spec(v: &[(Option<usize>, &str, &str, &str)]) -> Vec<NewParam> {
        v.iter()
            .map(|(f, n, t, d)| NewParam { from: *f, name: n.to_string(), text: t.to_string(), default: d.to_string() })
            .collect()
    }

    fn change(lang: &Language, src: &str, at: &str, sp: &[NewParam], new_name: Option<&str>) -> String {
        let s = change_signature(lang, src, src.find(at).unwrap(), sp, new_name).unwrap();
        let calls = update_calls(lang, src, &s.name, &s.old, sp, Some(s.name_pos), new_name);
        apply(src, &merge(s.decl_edits, calls))
    }

    #[test]
    fn changes_rust_signature_and_calls() {
        let src = "fn area(w: u32, h: u32) -> u32 {\n    w * h\n}\nfn main() {\n    let a = area(2, 3);\n    let b = area(area(1, 1), 4);\n}\n";
        let out = change(
            l("a.rs"),
            src,
            "area",
            &spec(&[
                (Some(1), "height", "height: u32", ""),
                (Some(0), "w", "w: u32", ""),
                (None, "scale", "scale: u32", "1"),
            ]),
            Some("size"),
        );
        assert_eq!(
            out,
            "fn size(height: u32, w: u32, scale: u32) -> u32 {\n    w * height\n}\nfn main() {\n    let a = size(3, 2, 1);\n    let b = size(4, size(1, 1, 1), 1);\n}\n"
        );
    }

    #[test]
    fn keeps_receivers_and_keywords() {
        let src = "class A:\n    def go(self, a, b=2):\n        return a + b\n\nx = A().go(1, b=5)\ny = A().go(a=1)\n";
        let out =
            change(l("a.py"), src, "go", &spec(&[(Some(1), "b", "b=2", ""), (Some(0), "first", "first", "")]), None);
        assert_eq!(
            out,
            "class A:\n    def go(self, b=2, first):\n        return first + b\n\nx = A().go(b=5, first=1)\ny = A().go(first=1)\n"
        );
        let js = "function f(a, b) { return a - b; }\nf(1, 2);\nobj.f(3, 4);\n";
        let out = change(l("a.js"), js, "f(a", &spec(&[(Some(0), "a", "a", "")]), None);
        assert_eq!(out, "function f(a) { return a - b; }\nf(1);\nobj.f(3);\n");
        let java = "class C {\n    int add(int a, int b) { return a + b; }\n    void t() { int x = add(1, 2); }\n}\n";
        let out = change(
            l("C.java"),
            java,
            "add(int",
            &spec(&[(Some(1), "b", "int b", ""), (Some(0), "a", "int a", "")]),
            None,
        );
        assert_eq!(
            out,
            "class C {\n    int add(int b, int a) { return a + b; }\n    void t() { int x = add(2, 1); }\n}\n"
        );
    }

    #[test]
    fn introduces_parameter_and_constant() {
        let src = "fn greet(name: &str) -> String {\n    format!(\"{}{}\", \"Hello, \", name)\n}\nfn main() {\n    greet(\"a\");\n}\n";
        let start = src.find("\"Hello, \"").unwrap();
        let (s, sp, r) = introduce_parameter(l("a.rs"), src, start, start + 9, "prefix").unwrap();
        let calls = update_calls(l("a.rs"), src, &s.name, &s.old, &sp, Some(s.name_pos), None);
        let out = apply(src, &merge(r.edits, calls));
        assert_eq!(
            out,
            "fn greet(name: &str, prefix: &str) -> String {\n    format!(\"{}{}\", prefix, name)\n}\nfn main() {\n    greet(\"a\", \"Hello, \");\n}\n"
        );
        let src = "use std::io;\n\n/// docs\nfn f() -> u64 {\n    let t = 3600 * 2;\n    t + 3600\n}\n";
        let s = src.find("3600").unwrap();
        let r = introduce_constant(l("a.rs"), src, s, s + 4, "SECS", true).unwrap();
        assert_eq!(
            apply(src, &r.edits),
            "use std::io;\n\nconst SECS: i32 = 3600;\n\n/// docs\nfn f() -> u64 {\n    let t = SECS * 2;\n    t + SECS\n}\n"
        );
        let java = "class C {\n    void f() { log(\"x\"); }\n}\n";
        let s = java.find("\"x\"").unwrap();
        let r = introduce_constant(l("C.java"), java, s, s + 3, "TAG", false).unwrap();
        assert_eq!(
            apply(java, &r.edits),
            "class C {\n    private static final String TAG = \"x\";\n    void f() { log(TAG); }\n}\n"
        );
        let py = "def f():\n    return 0.5 * 2\n";
        let s = py.find("0.5").unwrap();
        assert_eq!(
            apply(py, &introduce_constant(l("a.py"), py, s, s + 3, "HALF", true).unwrap().edits),
            "HALF = 0.5\n\ndef f():\n    return HALF * 2\n"
        );
        assert!(introduce_constant(l("a.rs"), "fn f() { g(h()); }", 11, 14, "X", false).is_err());
    }
}
