//! Inlay hints: parameter names at call sites, inferred types and lifetimes, shown inside the code.

use super::refactor::Doc;
use super::syntax::Family;
use crate::lang::analyze::Symbol;
use crate::lang::lexer::Tok;
use crate::lang::{Language, SymKind};
use serde::Serialize;
use std::collections::HashMap;

#[derive(Debug, Serialize, PartialEq)]
pub struct Hint {
    pub pos: usize,
    pub label: String,
    pub kind: &'static str,
}

pub fn params_from_signature(fam: Family, sig: &str, name: &str) -> Option<Vec<String>> {
    let at = sig
        .find(&format!("{name}("))
        .or_else(|| sig.find(name).filter(|&i| sig[i + name.len()..].trim_start().starts_with(['(', '<'])))?;
    let rest = &sig[at + name.len()..];
    let open = rest.find('(')?;
    let mut depth = 0i32;
    let mut close = None;
    for (i, c) in rest[open..].char_indices() {
        match c {
            '(' | '[' | '{' | '<' => depth += 1,
            ')' | ']' | '}' | '>' => {
                depth -= 1;
                if depth == 0 {
                    close = Some(open + i);
                    break;
                }
            }
            _ => {}
        }
    }
    let inner = &rest[open + 1..close?];
    let mut out = Vec::new();
    let mut depth = 0;
    let mut cur = String::new();
    for c in inner.chars().chain(std::iter::once(',')) {
        match c {
            '(' | '[' | '{' | '<' => depth += 1,
            ')' | ']' | '}' | '>' => depth -= 1,
            ',' if depth == 0 => {
                let p = cur.trim().to_string();
                cur.clear();
                if p.is_empty() {
                    continue;
                }
                let n = param_name(fam, &p);
                if matches!(n.as_str(), "self" | "cls" | "this")
                    || p.starts_with('&') && p.ends_with("self")
                    || p == "mut self"
                {
                    continue;
                }
                if p.starts_with('*') || p.starts_with("...") {
                    out.push(format!("…{n}"));
                    continue;
                }
                out.push(n);
                continue;
            }
            _ => {}
        }
        cur.push(c);
    }
    Some(out)
}

fn param_name(fam: Family, p: &str) -> String {
    let words = |s: &str| -> Vec<String> {
        s.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
            .filter(|w| {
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
                            | "inout"
                    )
            })
            .map(|w| w.trim_start_matches('$').to_string())
            .collect()
    };
    let colon = matches!(
        fam,
        Family::Rust
            | Family::Ts
            | Family::Kotlin
            | Family::Swift
            | Family::Scala
            | Family::Python
            | Family::Php
            | Family::Js
    );
    let head = if colon {
        p.split(':').next().unwrap_or(p).split('=').next().unwrap_or(p)
    } else {
        p.split('=').next().unwrap_or(p)
    };
    let w = words(head);
    match fam {
        Family::Go => words(p).into_iter().next().unwrap_or_default(),
        _ if colon => w.last().cloned().unwrap_or_default(),
        _ => w.last().cloned().unwrap_or_default(),
    }
}

fn literal(text: &str, kind: Tok) -> bool {
    matches!(kind, Tok::Str | Tok::Number)
        || matches!(
            text,
            "true" | "false" | "True" | "False" | "null" | "nil" | "None" | "undefined" | "NULL" | "nullptr"
        )
}

pub fn hints(lang: &Language, text: &str, lookup: &dyn Fn(&str) -> Vec<Symbol>, from: usize, to: usize) -> Vec<Hint> {
    let d = Doc::new(lang, text);
    let sig = d.sig();
    let local: HashMap<&str, &Symbol> =
        d.a.symbols
            .iter()
            .filter(|s| matches!(s.kind, SymKind::Function | SymKind::Method))
            .map(|s| (s.name.as_str(), s))
            .collect();
    let mut cache: HashMap<String, Option<Vec<String>>> = HashMap::new();
    let mut out = Vec::new();
    let kw_arg = |t: &str| {
        matches!(
            d.fam,
            Family::Python
                | Family::Kotlin
                | Family::CSharp
                | Family::Swift
                | Family::Php
                | Family::Dart
                | Family::Scala
        ) && t.ends_with([':', '='])
    };
    for i in 0..sig.len().saturating_sub(1) {
        let t = sig[i];
        if t.start < from || t.start > to || !matches!(t.kind, Tok::Ident | Tok::Type) || d.tok(sig[i + 1]) != "(" {
            continue;
        }
        let name = d.tok(t);
        if i > 0 && matches!(d.tok(sig[i - 1]), "fn" | "def" | "function" | "func" | "fun" | "class" | "new" | "struct")
        {
            continue;
        }
        let params = cache
            .entry(name.to_string())
            .or_insert_with(|| {
                let sym = local.get(name).map(|s| (*s).clone()).or_else(|| {
                    lookup(name).into_iter().find(|s| {
                        matches!(s.kind, SymKind::Function | SymKind::Method | SymKind::Class | SymKind::Struct)
                    })
                })?;
                params_from_signature(d.fam, &sym.signature, name)
            })
            .clone();
        let Some(params) = params else { continue };
        if params.is_empty() {
            continue;
        }
        let mut depth = 0i32;
        let mut arg = 0usize;
        let mut arg_start = true;
        let mut j = i + 2;
        while j < sig.len() {
            let tt = d.tok(sig[j]);
            match tt {
                "(" | "[" | "{" => depth += 1,
                ")" | "]" | "}" => {
                    if depth == 0 {
                        break;
                    }
                    depth -= 1;
                }
                "," if depth == 0 => {
                    arg += 1;
                    arg_start = true;
                    j += 1;
                    continue;
                }
                _ => {}
            }
            if arg_start && depth == 0 || arg_start && matches!(tt, "(" | "[" | "{") && depth == 1 {
                arg_start = false;
                let named = j + 1 < sig.len()
                    && kw_arg(&format!("{}{}", tt, d.tok(sig[j + 1])))
                    && d.tok(sig[j + 1]).len() == 1;
                let is_lit =
                    literal(tt, sig[j].kind) || (tt == "-" && j + 1 < sig.len() && sig[j + 1].kind == Tok::Number);
                let pname = params.get(arg).cloned().or_else(|| params.last().filter(|p| p.starts_with('…')).cloned());
                if let Some(p) = pname {
                    let same = tt == p.trim_start_matches('…');
                    if !named
                        && !same
                        && (is_lit || params.len() >= 3 && matches!(sig[j].kind, Tok::Ident) && tt.len() <= 2)
                    {
                        out.push(Hint {
                            pos: sig[j].start,
                            label: format!("{}:", p.trim_start_matches('…')),
                            kind: "parameter",
                        });
                    }
                }
            }
            j += 1;
        }
    }
    type_hints(&d, &sig, from, to, &mut out);
    if d.fam == Family::Rust {
        lifetime_hints(&d, from, to, &mut out);
    }
    out.sort_by_key(|h| h.pos);
    out.dedup_by_key(|h| h.pos);
    out
}

fn type_hints(d: &Doc, sig: &[&crate::lang::lexer::Token], from: usize, to: usize, out: &mut Vec<Hint>) {
    let decl: &[&str] = match d.fam {
        Family::Rust => &["let"],
        Family::Ts | Family::Js => &["const", "let", "var"],
        Family::Kotlin | Family::Scala => &["val", "var"],
        Family::Swift => &["let", "var"],
        Family::Java | Family::CSharp => &["var"],
        Family::Cpp => &["auto"],
        Family::Go => &[],
        _ => return,
    };
    for i in 0..sig.len().saturating_sub(4) {
        if sig[i].start < from || sig[i].start > to {
            continue;
        }
        let mut k = i;
        let go_short = d.fam == Family::Go && d.tok(sig[i + 1]) == ":=" && sig[i].kind == Tok::Ident;
        if !go_short {
            if !decl.contains(&d.tok(sig[i])) {
                continue;
            }
            k += 1;
            if d.tok(sig[k]) == "mut" {
                k += 1;
            }
            if sig[k].kind != Tok::Ident || d.tok(sig[k + 1]) != "=" {
                continue;
            }
        } else if d.tok(sig[i + 1]) != ":=" {
            continue;
        }
        let name_end = sig[k].end;
        let v = k + 2;
        if v >= sig.len() {
            continue;
        }
        let vt = d.tok(sig[v]);
        let ty = if vt == "new" && v + 1 < sig.len() && matches!(sig[v + 1].kind, Tok::Ident | Tok::Type) {
            Some(d.tok(sig[v + 1]).to_string())
        } else if matches!(sig[v].kind, Tok::Type | Tok::Ident)
            && vt.starts_with(|c: char| c.is_ascii_uppercase())
            && v + 2 < sig.len()
            && (d.tok(sig[v + 1]) == "("
                || d.text[sig[v].end..].starts_with("::")
                    && sig[v + 1..]
                        .iter()
                        .take(3)
                        .any(|t| matches!(d.tok(t), "new" | "default" | "from" | "with_capacity" | "open" | "create"))
                || d.tok(sig[v + 1]) == "{" && d.fam == Family::Rust)
        {
            Some(vt.to_string())
        } else if sig[v].kind == Tok::Str && v + 1 < sig.len() && matches!(d.tok(sig[v + 1]), ";" | ")" | ",") {
            Some(
                match d.fam {
                    Family::Rust => "&str",
                    Family::Ts | Family::Js => "string",
                    Family::Go => "string",
                    Family::CSharp => "string",
                    Family::Cpp => "const char*",
                    _ => "String",
                }
                .to_string(),
            )
        } else {
            None
        };
        if let Some(t) = ty {
            if d.fam == Family::Js {
                continue;
            }
            out.push(Hint { pos: name_end, label: format!(": {t}"), kind: "type" });
        }
    }
}

fn ref_positions(s: &str, base: usize) -> Vec<usize> {
    let b = s.as_bytes();
    (0..b.len())
        .filter(|&i| {
            b[i] == b'&' && b.get(i + 1).is_some_and(|c| *c != b'\'' && *c != b'&') && (i == 0 || b[i - 1] != b'&')
        })
        .map(|i| base + i + 1)
        .collect()
}

fn lifetime_hints(d: &Doc, from: usize, to: usize, out: &mut Vec<Hint>) {
    for s in d.a.symbols.iter().filter(|s| matches!(s.kind, SymKind::Function | SymKind::Method)) {
        let start = d.line_start(s.line as usize);
        if start < from.saturating_sub(4000) || start > to {
            continue;
        }
        let Some(name_at) = d.text[start..].find(&format!("fn {}", s.name)).map(|i| start + i + 3) else { continue };
        let name_end = name_at + s.name.len();
        let rest = &d.text[name_end..];
        let Some(open_rel) = rest.find('(') else { continue };
        let generics = &rest[..open_rel];
        if generics.contains('\'') {
            continue;
        }
        let mut depth = 0;
        let mut close_rel = None;
        for (i, c) in rest[open_rel..].char_indices() {
            match c {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        close_rel = Some(open_rel + i);
                        break;
                    }
                }
                _ => {}
            }
        }
        let Some(close_rel) = close_rel else { continue };
        let params = &rest[open_rel + 1..close_rel];
        let after = &rest[close_rel + 1..];
        let end = after.find(['{', ';']).unwrap_or(after.len());
        let ret_full = &after[..end];
        let Some(arrow) = ret_full.find("->") else { continue };
        let ret = ret_full[arrow + 2..].split(" where ").next().unwrap_or("");
        if params.contains('\'') || ret.contains('\'') {
            continue;
        }
        let pbase = name_end + open_rel + 1;
        let rbase = name_end + close_rel + 1 + arrow + 2;
        let outs = ref_positions(ret, rbase);
        if outs.is_empty() {
            continue;
        }
        let ins = ref_positions(params, pbase);
        let self_ref = params.trim_start().starts_with("&self") || params.trim_start().starts_with("&mut self");
        let target = if self_ref || ins.len() == 1 { Some(0) } else { None };
        let Some(target) = target else { continue };
        let names: Vec<String> = (0..ins.len()).map(|i| format!("'{}", (b'a' + (i % 26) as u8) as char)).collect();
        let generic_pos = name_end;
        if generics.trim().starts_with('<') {
            let lt = generic_pos + generics.find('<').unwrap_or(0) + 1;
            out.push(Hint { pos: lt, label: format!("{}, ", names.join(", ")), kind: "type" });
        } else {
            out.push(Hint { pos: generic_pos, label: format!("<{}>", names.join(", ")), kind: "type" });
        }
        for (i, p) in ins.iter().enumerate() {
            out.push(Hint { pos: *p, label: format!("{} ", names[i]), kind: "type" });
        }
        for p in outs {
            out.push(Hint { pos: p, label: format!("{} ", names[target]), kind: "type" });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lang::for_path;
    use std::path::Path;

    #[test]
    fn shows_parameter_and_type_hints() {
        let src = "fn resize(width: u32, height: u32, keep: bool) {}\nfn main() {\n    let w = 3;\n    resize(w, 20, true);\n    let p = Point::new();\n    let s = \"x\";\n}\n";
        let l = for_path(Path::new("a.rs")).unwrap();
        let h = hints(l, src, &|_| Vec::new(), 0, src.len());
        let labels: Vec<&str> = h.iter().map(|x| x.label.as_str()).collect();
        assert_eq!(labels, vec!["width:", "height:", "keep:", ": Point", ": &str"]);
        let py = "def f(self, a, b=1, *rest):\n    pass\nobj.f(1, b=2)\nf(3, 4, 5, 6)\n";
        let l = for_path(Path::new("a.py")).unwrap();
        let labels: Vec<String> = hints(l, py, &|_| Vec::new(), 0, py.len()).into_iter().map(|x| x.label).collect();
        assert_eq!(labels, vec!["a:", "a:", "b:", "rest:", "rest:"]);
    }

    #[test]
    fn shows_elided_lifetimes() {
        let src = "fn first(s: &str) -> &str { s }\nfn two(a: &str, b: &str) -> String { a.into() }\nfn get<T>(&self, k: &T) -> &T { k }\n";
        let l = for_path(Path::new("a.rs")).unwrap();
        let h = hints(l, src, &|_| Vec::new(), 0, src.len());
        let got: Vec<(usize, &str)> = h.iter().map(|x| (x.pos, x.label.as_str())).collect();
        assert!(got.contains(&(8, "<'a>")), "{got:?}");
        assert!(got.contains(&(13, "'a ")), "{got:?}");
        assert!(got.contains(&(22, "'a ")), "{got:?}");
        assert!(
            !got.iter().any(|(p, _)| *p > 32 && *p < 80 && h.iter().any(|x| x.pos == *p && x.label.contains('\''))),
            "{got:?}"
        );
        let g = src.find("get<").unwrap() + 4;
        assert!(got.contains(&(g, "'a, 'b, ")), "{got:?}");
    }
}
