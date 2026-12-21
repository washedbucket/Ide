//! Code inspections: unused imports and variables, suspicious code and similar findings for each language, with
//! data-flow checks in a submodule.

use super::refactor::{Edit, Refactoring};
use super::syntax::{Family, family};
use crate::lang::analyze::{Analysis, analyze};
use crate::lang::lexer::{Tok, Token};
use crate::lang::{Language, SymKind};
use serde::Serialize;
use std::collections::HashSet;

mod dataflow;

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Finding {
    pub kind: &'static str,
    pub name: String,
    pub line: u32,
    pub col: u32,
    pub start: usize,
    pub end: usize,
    pub message: String,
}

#[derive(Clone, Debug)]
struct Name {
    local: String,
    raw: String,
    tok: Token,
}

#[derive(Clone, Debug)]
enum Shape {
    Whole,
    PyImport,
    PyFrom(String),
    Js { default: Option<Name>, ns: Option<Name>, source: String, type_only: bool, semi: bool },
    RustList { head: String },
    GoGroup,
    PhpGroup { head: String },
}

#[derive(Clone, Debug)]
struct Import {
    start: usize,
    end: usize,
    names: Vec<Name>,
    shape: Shape,
    skip: bool,
}

struct Ctx<'a> {
    text: &'a str,
    fam: Family,
    lang_id: &'a str,
    sig: Vec<Token>,
    all: &'a [Token],
    depth: Vec<i32>,
}

impl Ctx<'_> {
    fn t(&self, i: usize) -> &str {
        self.sig.get(i).map_or("", |t| t.text(self.text))
    }
    fn first_on_line(&self, i: usize) -> bool {
        i == 0 || self.sig[i - 1].line != self.sig[i].line
    }
    fn glued(&self, i: usize) -> bool {
        i + 1 < self.sig.len() && self.sig[i].end == self.sig[i + 1].start
    }
    fn is_name(&self, i: usize) -> bool {
        self.sig.get(i).is_some_and(|t| matches!(t.kind, Tok::Ident | Tok::Type))
    }
}

fn name(c: &Ctx, local_idx: usize, raw: String) -> Name {
    Name { local: c.t(local_idx).to_string(), raw, tok: c.sig[local_idx] }
}

fn raw_span(c: &Ctx, a: usize, b: usize) -> String {
    if a > b || b >= c.sig.len() {
        return String::new();
    }
    let mut out = String::new();
    for i in a..=b {
        if i > a && c.sig[i - 1].end != c.sig[i].start {
            out.push(' ');
        }
        out.push_str(c.t(i));
    }
    out
}

fn split_commas(c: &Ctx, a: usize, b: usize) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut depth = 0;
    let mut s = a;
    for i in a..b {
        match c.t(i) {
            "(" | "{" | "[" => depth += 1,
            ")" | "}" | "]" => depth -= 1,
            "," if depth == 0 => {
                if i > s {
                    out.push((s, i - 1));
                }
                s = i + 1;
            }
            _ => {}
        }
    }
    if b > s {
        out.push((s, b - 1));
    }
    out
}

fn stmt_end_semicolon(c: &Ctx, from: usize) -> Option<usize> {
    let mut depth = 0i32;
    for i in from..c.sig.len() {
        match c.t(i) {
            "(" | "{" | "[" => depth += 1,
            ")" | "}" | "]" => depth -= 1,
            ";" if depth == 0 => return Some(i),
            _ => {}
        }
        if depth < 0 {
            return None;
        }
    }
    None
}

fn continues(between: &str) -> bool {
    between.split('\n').next().is_some_and(|l| l.trim_end().ends_with('\\'))
}

fn python_imports(c: &Ctx) -> Vec<Import> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < c.sig.len() {
        let w = c.t(i);
        if !(c.first_on_line(i) && (w == "import" || w == "from") && c.sig[i].kind == Tok::Keyword) {
            i += 1;
            continue;
        }
        let line = c.sig[i].line;
        let mut j = i;
        let mut depth = 0;
        while j + 1 < c.sig.len() {
            match c.t(j) {
                "(" => depth += 1,
                ")" => depth -= 1,
                _ => {}
            }
            let next = &c.sig[j + 1];
            let continued = continues(&c.text[c.sig[j].end..next.start]);
            if next.line != c.sig[j].line && depth <= 0 && !continued
                || next.line != line && depth <= 0 && c.first_on_line(j + 1) && !continued
            {
                break;
            }
            j += 1;
        }
        let (start, end) = (c.sig[i].start, c.sig[j].end);
        let col = c.sig[i].col as usize;
        let in_class = col > 1 && {
            let before = &c.text[..c.text[..start].rfind('\n').unwrap_or(0)];
            before
                .lines()
                .rev()
                .find(|l| {
                    !l.trim().is_empty() && !l.trim_start().starts_with('#') && l.len() - l.trim_start().len() < col - 1
                })
                .is_some_and(|l| l.trim_start().starts_with("class "))
        };
        if in_class {
            i = j + 1;
            continue;
        }
        if w == "import" {
            let mut names = Vec::new();
            for (a, b) in split_commas(c, i + 1, j + 1) {
                let alias = (a..=b).position(|k| c.t(k) == "as").map(|p| a + p);
                let local = match alias {
                    Some(p) if p < b => p + 1,
                    _ => a,
                };
                names.push(name(c, local, raw_span(c, a, b)));
            }
            out.push(Import { start, end, names, shape: Shape::PyImport, skip: false });
        } else {
            let Some(imp) = (i..=j).find(|k| c.t(*k) == "import") else {
                i = j + 1;
                continue;
            };
            let module = raw_span(c, i + 1, imp - 1);
            let (mut a, mut b) = (imp + 1, j + 1);
            if c.t(a) == "(" {
                a += 1;
                if c.t(b - 1) == ")" {
                    b -= 1;
                }
            }
            let star = (a..b).any(|k| c.t(k) == "*");
            let mut names = Vec::new();
            for (x, y) in split_commas(c, a, b) {
                let alias = (x..=y).position(|k| c.t(k) == "as").map(|p| x + p);
                let local = match alias {
                    Some(p) if p < y => p + 1,
                    _ => x,
                };
                names.push(name(c, local, raw_span(c, x, y)));
            }
            out.push(Import { start, end, names, skip: star || module == "__future__", shape: Shape::PyFrom(module) });
        }
        i = j + 1;
    }
    out
}

fn js_imports(c: &Ctx) -> Vec<Import> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut i = 0;
    while i < c.sig.len() {
        match c.t(i) {
            "{" => depth += 1,
            "}" => depth -= 1,
            _ => {}
        }
        if depth != 0 || c.t(i) != "import" || c.t(i + 1) == "(" || c.t(i + 1) == "." || i > 0 && c.t(i - 1) == "." {
            i += 1;
            continue;
        }
        let Some(from) = (i + 1..c.sig.len().min(i + 400)).find(|k| {
            c.t(*k) == "from" && c.sig.get(k + 1).is_some_and(|t| t.kind == Tok::Str)
                || c.sig[*k].kind == Tok::Str && *k == i + 1
        }) else {
            i += 1;
            continue;
        };
        if c.sig[from].kind == Tok::Str {
            i = from + 1;
            continue;
        }
        let src = from + 1;
        let semi = c.t(src + 1) == ";";
        let last = if semi { src + 1 } else { src };
        let mut a = i + 1;
        let type_only = c.t(a) == "type" && c.t(a + 1) != "," && c.t(a + 1) != "from";
        if type_only {
            a += 1;
        }
        let mut default = None;
        let mut ns = None;
        let mut named = Vec::new();
        let mut k = a;
        while k < from {
            if c.t(k) == "," {
                k += 1;
                continue;
            }
            if c.t(k) == "*" && c.t(k + 1) == "as" {
                ns = Some(name(c, k + 2, raw_span(c, k, k + 2)));
                k += 3;
                continue;
            }
            if c.t(k) == "{" {
                let close = (k..from).find(|x| c.t(*x) == "}").unwrap_or(from);
                for (x, y) in split_commas(c, k + 1, close) {
                    named.push(name(c, y, raw_span(c, x, y)));
                }
                k = close + 1;
                continue;
            }
            if c.is_name(k) || c.sig[k].kind == Tok::Keyword {
                default = Some(name(c, k, c.t(k).to_string()));
            }
            k += 1;
        }
        let mut names = named;
        let d2 = default.clone();
        let n2 = ns.clone();
        names.extend(d2);
        names.extend(n2);
        out.push(Import {
            start: c.sig[i].start,
            end: c.sig[last].end,
            names,
            shape: Shape::Js { default, ns, source: c.t(src).to_string(), type_only, semi },
            skip: false,
        });
        i = last + 1;
    }
    out
}

fn go_local(path: &str) -> Option<String> {
    let p = path.trim_matches(['"', '`']);
    let mut segs: Vec<&str> = p.split('/').collect();
    if segs.len() > 1
        && segs.last().is_some_and(|s| s.len() >= 2 && s.starts_with('v') && s[1..].chars().all(|c| c.is_ascii_digit()))
    {
        segs.pop();
    }
    let mut last = segs.last()?.to_string();
    if let Some((base, ver)) = last.rsplit_once(".v")
        && ver.chars().all(|c| c.is_ascii_digit())
    {
        last = base.to_string();
    }
    let last = last.trim_start_matches("go-").trim_end_matches("-go").trim_end_matches(".go").to_string();
    (!last.is_empty() && last.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')).then_some(last)
}

fn go_imports(c: &Ctx) -> Vec<Import> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < c.sig.len() {
        if c.t(i) != "import" || !c.first_on_line(i) {
            i += 1;
            continue;
        }
        let spec = |k: usize| -> Option<(Name, usize)> {
            let (alias, s) =
                if c.sig.get(k).is_some_and(|t| t.kind == Tok::Str) { (None, k) } else { (Some(k), k + 1) };
            if c.sig.get(s).is_none_or(|t| t.kind != Tok::Str) {
                return None;
            }
            let path = c.t(s).to_string();
            let (local, tok) = match alias {
                Some(a) => (c.t(a).to_string(), c.sig[a]),
                None => (go_local(&path).unwrap_or_else(|| "_".into()), c.sig[s]),
            };
            let raw = match alias {
                Some(a) => format!("{} {}", c.t(a), path),
                None => path.clone(),
            };
            let skip = local == "_" || local == "." || path == "\"C\"";
            Some((Name { local: if skip { "_".into() } else { local }, raw, tok }, s))
        };
        if c.t(i + 1) == "(" {
            let close = (i + 2..c.sig.len()).find(|k| c.t(*k) == ")").unwrap_or(c.sig.len() - 1);
            let mut names = Vec::new();
            let mut k = i + 2;
            while k < close {
                match spec(k) {
                    Some((n, s)) => {
                        names.push(n);
                        k = s + 1;
                    }
                    None => k += 1,
                }
                while k < close && c.t(k) == ";" {
                    k += 1;
                }
            }
            out.push(Import {
                start: c.sig[i].start,
                end: c.sig[close].end,
                names,
                shape: Shape::GoGroup,
                skip: false,
            });
            i = close + 1;
        } else if let Some((n, s)) = spec(i + 1) {
            out.push(Import {
                start: c.sig[i].start,
                end: c.sig[s].end,
                names: vec![n],
                shape: Shape::Whole,
                skip: false,
            });
            i = s + 1;
        } else {
            i += 1;
        }
    }
    out
}

fn rust_imports(c: &Ctx) -> Vec<Import> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut i = 0;
    while i < c.sig.len() {
        match c.t(i) {
            "{" => depth += 1,
            "}" => depth -= 1,
            _ => {}
        }
        if c.t(i) != "use" || c.sig[i].kind != Tok::Keyword {
            i += 1;
            continue;
        }
        let Some(end) = stmt_end_semicolon(c, i + 1) else {
            i += 1;
            continue;
        };
        let mut start_i = i;
        let mut public = false;
        if i > 0 && c.t(i - 1) == "pub" {
            public = true;
            start_i = i - 1;
        } else if i > 3 && c.t(i - 1) == ")" && (i.saturating_sub(5)..i).any(|k| c.t(k) == "pub") {
            public = true;
            start_i = (i.saturating_sub(5)..i).find(|k| c.t(*k) == "pub").unwrap_or(i);
        }
        let _ = depth;
        let brace = (i + 1..end).find(|k| c.t(*k) == "{");
        let nested = brace.is_some_and(|b| (b + 1..end).any(|k| c.t(k) == "{"));
        let upper = |s: &str| s.chars().next().is_some_and(char::is_uppercase);
        let mut names = Vec::new();

        let shape = match brace {
            Some(b) if !nested => {
                let close = (b..end).rev().find(|k| c.t(*k) == "}").unwrap_or(end);
                let head = raw_span(c, i + 1, b.saturating_sub(2));
                for (x, y) in split_commas(c, b + 1, close) {
                    let raw = raw_span(c, x, y);
                    let local_i = if c.t(y) == "*" { None } else { Some(y) };
                    let local_i = if c.t(y) == "self" { Some(b.saturating_sub(2)) } else { local_i };
                    match local_i {
                        Some(li) => {
                            let mut n = name(c, li, raw);
                            n.tok = c.sig[y];
                            names.push(n);
                        }
                        None => names.push(Name { local: "*".into(), raw, tok: c.sig[y] }),
                    }
                }
                Shape::RustList { head }
            }
            Some(_) => Shape::Whole,
            None => {
                let last = end - 1;
                if c.t(last) != "*" {
                    let local_i = if c.t(last) == "self" { last.saturating_sub(2) } else { last };
                    let mut n = name(c, local_i, raw_span(c, i + 1, last));
                    n.tok = c.sig[last];
                    names.push(n);
                }
                Shape::Whole
            }
        };
        for n in names.iter_mut() {
            if upper(&n.local) || n.local == "*" || n.local == "_" {
                n.local = "_".into();
            }
        }
        out.push(Import { start: c.sig[start_i].start, end: c.sig[end].end, names, shape, skip: public || nested });
        i = end + 1;
    }
    out
}

fn java_like_imports(c: &Ctx) -> Vec<Import> {
    let mut out = Vec::new();
    let php = c.fam == Family::Php;
    let kw = if php { "use" } else { "import" };
    let mut depth = 0i32;
    let mut i = 0;
    while i < c.sig.len() {
        match c.t(i) {
            "{" => depth += 1,
            "}" => depth -= 1,
            _ => {}
        }
        if c.t(i) != kw || !c.first_on_line(i) || depth > if php { 1 } else { 0 } {
            i += 1;
            continue;
        }
        if php
            && depth == 1
            && !(0..i).any(|k| {
                c.t(k) == "namespace"
                    && (k + 1..i).find(|x| matches!(c.t(*x), ";" | "{")).is_some_and(|x| c.t(x) == "{")
            })
        {
            i += 1;
            continue;
        }
        let end = if c.fam == Family::Kotlin || c.fam == Family::Scala {
            (i + 1..c.sig.len()).take_while(|k| c.sig[*k].line == c.sig[i].line && c.t(*k) != ";").last().unwrap_or(i)
        } else {
            match stmt_end_semicolon(c, i + 1) {
                Some(e) => e,
                None => {
                    i += 1;
                    continue;
                }
            }
        };
        let last = if c.t(end) == ";" { end - 1 } else { end };
        let brace = (i + 1..=last).find(|k| c.t(*k) == "{");
        if php && let Some(b) = brace {
            let close = (b..=last).rev().find(|k| c.t(*k) == "}").unwrap_or(last);
            let head = raw_span(c, i + 1, b - 1).replace(' ', "");
            let head = head.trim_start_matches("function").trim_start_matches("const").to_string();
            let kind = raw_span(c, i + 1, i + 1);
            let kind = if kind == "function" || kind == "const" { format!("{kind} ") } else { String::new() };
            let mut names = Vec::new();
            for (x, y) in split_commas(c, b + 1, close) {
                names.push(name(c, y, raw_span(c, x, y).replace(" \\ ", "\\").replace("\\ ", "\\")));
            }
            out.push(Import {
                start: c.sig[i].start,
                end: c.sig[end].end,
                names,
                shape: Shape::PhpGroup { head: format!("{kind}{head}") },
                skip: false,
            });
            i = end + 1;
            continue;
        }
        let star = c.t(last) == "*";
        let mut names = Vec::new();
        if !star {
            for (x, y) in split_commas(c, i + 1, last + 1) {
                names.push(name(c, y, raw_span(c, x, y)));
            }
        }
        out.push(Import { start: c.sig[i].start, end: c.sig[end].end, names, shape: Shape::Whole, skip: star });
        i = end + 1;
    }
    out
}

fn imports(c: &Ctx) -> Vec<Import> {
    match c.fam {
        Family::Python => python_imports(c),
        Family::Js | Family::Ts
            if matches!(c.lang_id, "javascript" | "javascriptreact" | "typescript" | "typescriptreact") =>
        {
            js_imports(c)
        }
        Family::Go => go_imports(c),
        Family::Rust => rust_imports(c),
        Family::Java | Family::Kotlin | Family::Scala | Family::Php => java_like_imports(c),
        _ => Vec::new(),
    }
}

fn word_in(hay: &str, w: &str) -> bool {
    let mut from = 0;
    while let Some(p) = hay[from..].find(w) {
        let s = from + p;
        let e = s + w.len();
        let before = hay[..s].chars().next_back().is_none_or(|ch| !(ch.is_alphanumeric() || ch == '_' || ch == '$'));
        let after = hay[e..].chars().next().is_none_or(|ch| !(ch.is_alphanumeric() || ch == '_'));
        if before && after {
            return true;
        }
        from = e;
    }
    false
}

fn used_names(c: &Ctx, imports: &[Import]) -> HashSet<String> {
    let max_end = imports.iter().map(|im| im.end).max().unwrap_or(0);
    let inside = |pos: usize| pos < max_end && imports.iter().any(|im| pos >= im.start && pos < im.end);
    let wanted: HashSet<&str> = imports.iter().flat_map(|im| im.names.iter().map(|n| n.local.as_str())).collect();
    let mut used = HashSet::new();
    if c.lang_id.ends_with("react") {
        used.insert("React".to_string());
        used.insert("h".to_string());
    }
    let comments = matches!(c.fam, Family::Java | Family::Kotlin | Family::Php | Family::Scala);
    for (k, t) in c.all.iter().enumerate() {
        if inside(t.start) {
            continue;
        }
        let s = t.text(c.text);
        match t.kind {
            Tok::Str => {
                for w in &wanted {
                    if word_in(s, w) {
                        used.insert(w.to_string());
                    }
                }
            }
            Tok::Comment if comments || c.fam == Family::Python && s.contains("type:") => {
                for w in &wanted {
                    if word_in(s, w) {
                        used.insert(w.to_string());
                    }
                }
            }
            Tok::Comment | Tok::Newline => {}
            _ if s.starts_with('@') && s.len() > 1 => {
                for part in s[1..].split('.') {
                    if wanted.contains(part) {
                        used.insert(part.to_string());
                    }
                }
            }
            _ => {
                if wanted.contains(s) {
                    let mut sig_prev = c.all[..k].iter().rev().filter(|x| x.is_significant());
                    let p1 = sig_prev.next();
                    let p2 = sig_prev.next();
                    let member = p1.is_some_and(|x| x.text(c.text) == "." && x.end == t.start)
                        && !p2.is_some_and(|y| y.text(c.text) == "." && p1.is_some_and(|x| y.end == x.start));
                    if !member || c.fam == Family::Rust || c.fam == Family::Php {
                        used.insert(s.to_string());
                    }
                } else if c.fam == Family::Php && s.starts_with('\\') {
                    for w in &wanted {
                        if s.split('\\').any(|p| p == *w) {
                            used.insert(w.to_string());
                        }
                    }
                }
            }
        }
    }
    used
}

fn unused_import_findings(c: &Ctx, imps: &[Import], used: &HashSet<String>, path_is_init: bool) -> Vec<Finding> {
    let mut out = Vec::new();
    if path_is_init {
        return out;
    }
    let reexport_module =
        c.fam == Family::Python && !c.sig.iter().any(|t| matches!(t.text(c.text), "def" | "class")) && imps.len() >= 3;
    if reexport_module {
        return out;
    }
    for im in imps.iter().filter(|im| !im.skip) {
        let line_text = c.text[im.start..im.end].to_string();
        let tail = c.text[im.end..].lines().next().unwrap_or("").to_lowercase();
        if line_text.to_lowercase().contains("noqa")
            || tail.contains("noqa")
            || tail.contains("eslint-disable")
            || tail.contains("nosonar")
            || tail.contains("unused")
        {
            continue;
        }
        for n in &im.names {
            if n.local == "_"
                || n.local == "*"
                || used.contains(&n.local)
                || n.raw == format!("{} as {}", n.local, n.local)
            {
                continue;
            }
            out.push(Finding {
                kind: "unused_import",
                name: n.local.clone(),
                line: n.tok.line,
                col: n.tok.col,
                start: n.tok.start,
                end: n.tok.end,
                message: format!("unused import `{}`", n.local),
            });
        }
    }
    out
}

fn rebuild(im: &Import, keep: &[&Name], fam: Family) -> Option<String> {
    if keep.is_empty() {
        return None;
    }
    let raws = |v: &[&Name]| v.iter().map(|n| n.raw.clone()).collect::<Vec<_>>().join(", ");
    Some(match &im.shape {
        Shape::Whole => String::new(),
        Shape::PyImport => format!("import {}", raws(keep)),
        Shape::PyFrom(m) => {
            let line = format!("from {m} import {}", raws(keep));
            if line.len() > 100 {
                format!(
                    "from {m} import (\n{}\n)",
                    keep.iter().map(|n| format!("    {},", n.raw)).collect::<Vec<_>>().join("\n")
                )
            } else {
                line
            }
        }
        Shape::Js { default, ns, source, type_only, semi } => {
            let named: Vec<&&Name> = keep
                .iter()
                .filter(|n| {
                    default.as_ref().is_none_or(|d| d.tok.start != n.tok.start)
                        && ns.as_ref().is_none_or(|x| x.tok.start != n.tok.start)
                })
                .collect();
            let mut parts = Vec::new();
            if let Some(d) = default
                && keep.iter().any(|n| n.tok.start == d.tok.start)
            {
                parts.push(d.raw.clone());
            }
            if let Some(x) = ns
                && keep.iter().any(|n| n.tok.start == x.tok.start)
            {
                parts.push(x.raw.clone());
            }
            if !named.is_empty() {
                parts.push(format!("{{ {} }}", named.iter().map(|n| n.raw.clone()).collect::<Vec<_>>().join(", ")));
            }
            format!(
                "import {}{} from {source}{}",
                if *type_only { "type " } else { "" },
                parts.join(", "),
                if *semi { ";" } else { "" }
            )
        }
        Shape::RustList { head } => {
            if keep.len() == 1 {
                if keep[0].raw == "self" { format!("use {head};") } else { format!("use {head}::{};", keep[0].raw) }
            } else {
                format!("use {head}::{{{}}};", raws(keep))
            }
        }
        Shape::GoGroup => {
            if keep.len() == 1 && fam == Family::Go {
                format!("import {}", keep[0].raw)
            } else {
                format!("import (\n{}\n)", keep.iter().map(|n| format!("\t{}", n.raw)).collect::<Vec<_>>().join("\n"))
            }
        }
        Shape::PhpGroup { head } => format!("use {head}{{{}}};", raws(keep)),
    })
}

fn line_bounds(text: &str, start: usize, end: usize) -> (usize, usize) {
    let ls = text[..start].rfind('\n').map_or(0, |p| p + 1);
    let le = text[end..].find('\n').map_or(text.len(), |p| end + p + 1);
    if text[ls..start].trim().is_empty() && text[end..le].trim().is_empty() { (ls, le) } else { (start, end) }
}

fn is_import_line(fam: Family, l: &str) -> bool {
    let t = l.trim_end();
    if t.starts_with(char::is_whitespace) && fam != Family::Go {
        return false;
    }
    match fam {
        Family::Python => {
            (t.starts_with("import ") || t.starts_with("from ") && t.contains(" import "))
                && !t.ends_with('(')
                && !t.ends_with('\\')
        }
        Family::Java | Family::Kotlin | Family::Scala => t.starts_with("import "),
        Family::Rust => (t.starts_with("use ") || t.starts_with("pub use ")) && t.ends_with(';'),
        Family::Php => t.starts_with("use ") && t.ends_with(';'),
        _ => false,
    }
}

const PY_STDLIB: &[&str] = &[
    "__future__",
    "abc",
    "argparse",
    "array",
    "ast",
    "asyncio",
    "atexit",
    "base64",
    "binascii",
    "bisect",
    "builtins",
    "bz2",
    "calendar",
    "cmath",
    "codecs",
    "collections",
    "colorsys",
    "concurrent",
    "configparser",
    "contextlib",
    "contextvars",
    "copy",
    "copyreg",
    "cProfile",
    "csv",
    "ctypes",
    "curses",
    "dataclasses",
    "datetime",
    "dbm",
    "decimal",
    "difflib",
    "dis",
    "email",
    "encodings",
    "enum",
    "errno",
    "faulthandler",
    "fcntl",
    "filecmp",
    "fileinput",
    "fnmatch",
    "fractions",
    "ftplib",
    "functools",
    "gc",
    "getopt",
    "getpass",
    "gettext",
    "glob",
    "graphlib",
    "grp",
    "gzip",
    "hashlib",
    "heapq",
    "hmac",
    "html",
    "http",
    "imaplib",
    "importlib",
    "inspect",
    "io",
    "ipaddress",
    "itertools",
    "json",
    "keyword",
    "linecache",
    "locale",
    "logging",
    "lzma",
    "mailbox",
    "marshal",
    "math",
    "mimetypes",
    "mmap",
    "multiprocessing",
    "netrc",
    "numbers",
    "operator",
    "os",
    "pathlib",
    "pdb",
    "pickle",
    "pkgutil",
    "platform",
    "plistlib",
    "poplib",
    "posixpath",
    "pprint",
    "profile",
    "pstats",
    "pty",
    "pwd",
    "queue",
    "random",
    "re",
    "readline",
    "reprlib",
    "resource",
    "sched",
    "secrets",
    "select",
    "selectors",
    "shelve",
    "shlex",
    "shutil",
    "signal",
    "site",
    "smtplib",
    "socket",
    "socketserver",
    "sqlite3",
    "ssl",
    "stat",
    "statistics",
    "string",
    "stringprep",
    "struct",
    "subprocess",
    "sys",
    "sysconfig",
    "syslog",
    "tarfile",
    "tempfile",
    "termios",
    "textwrap",
    "threading",
    "time",
    "timeit",
    "tkinter",
    "token",
    "tokenize",
    "tomllib",
    "trace",
    "traceback",
    "tracemalloc",
    "tty",
    "turtle",
    "types",
    "typing",
    "unicodedata",
    "unittest",
    "urllib",
    "uuid",
    "venv",
    "warnings",
    "wave",
    "weakref",
    "webbrowser",
    "winreg",
    "wsgiref",
    "xml",
    "xmlrpc",
    "zipapp",
    "zipfile",
    "zipimport",
    "zlib",
    "zoneinfo",
];

fn sort_key(fam: Family, l: &str) -> (u8, String) {
    let t = l.trim();
    match fam {
        Family::Python => {
            let module = t.trim_start_matches("from ").trim_start_matches("import ");
            let top = module.split(['.', ' ', ',']).next().unwrap_or("");
            let section = if top.is_empty() || module.starts_with('.') {
                3
            } else if PY_STDLIB.contains(&top) {
                0
            } else {
                1
            };
            (section * 2 + u8::from(t.starts_with("from ")), module.to_lowercase())
        }
        Family::Java => (u8::from(!t.starts_with("import static")), t.to_string()),
        Family::Rust => (u8::from(t.starts_with("pub ")), t.trim_start_matches("pub ").to_string()),
        Family::Go => (0, t.split('"').nth(1).unwrap_or(t).to_string()),
        _ => (0, t.to_lowercase()),
    }
}

fn sort_runs(fam: Family, text: &str) -> String {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut out: Vec<String> = Vec::with_capacity(lines.len());
    let mut run: Vec<&str> = Vec::new();
    let mut in_go = false;
    let flush = |run: &mut Vec<&str>, out: &mut Vec<String>| {
        if run.len() > 1 {
            let mut v: Vec<String> =
                run.iter().map(|l| if l.ends_with('\n') { l.to_string() } else { format!("{l}\n") }).collect();
            let had_nl = run.last().is_some_and(|l| l.ends_with('\n'));
            v.sort_by_key(|l| sort_key(fam, l));
            v.dedup();
            if !had_nl && let Some(l) = v.last_mut() {
                l.pop();
            }
            out.extend(v);
        } else {
            out.extend(run.iter().map(|l| l.to_string()));
        }
        run.clear();
    };
    for l in lines {
        let t = l.trim();
        let member = if fam == Family::Go {
            if t.starts_with("import (") {
                in_go = true;
                false
            } else if in_go && t == ")" {
                in_go = false;
                false
            } else {
                in_go && !t.is_empty() && !t.starts_with("//") && t.contains('"')
            }
        } else {
            is_import_line(fam, l)
        };
        if member {
            run.push(l);
        } else {
            flush(&mut run, &mut out);
            out.push(l.to_string());
        }
    }
    flush(&mut run, &mut out);
    out.concat()
}

fn ctx<'a>(lang: &'a Language, text: &'a str, a: &'a Analysis) -> Ctx<'a> {
    let sig: Vec<Token> = a.tokens.iter().filter(|t| t.is_significant()).copied().collect();
    let mut depth = Vec::with_capacity(sig.len());
    let mut d = 0i32;
    for t in &sig {
        let s = t.text(text);
        if t.kind == Tok::Punct && matches!(s, ")" | "]" | "}") {
            d -= 1;
        }
        depth.push(d);
        if t.kind == Tok::Punct && matches!(s, "(" | "[" | "{") {
            d += 1;
        }
    }
    Ctx { text, fam: family(&lang.id), lang_id: &lang.id, sig, all: &a.tokens, depth }
}

pub fn optimize_imports(lang: &Language, text: &str, path: &str) -> Result<Refactoring, String> {
    let a = analyze(lang, text);
    let c = ctx(lang, text, &a);
    let imps = imports(&c);
    if imps.is_empty() {
        return Err("no imports to optimize".into());
    }
    let used = used_names(&c, &imps);
    let init = path.ends_with("__init__.py");
    let mut edits: Vec<Edit> = Vec::new();
    let mut removed = 0;
    for im in imps.iter().filter(|im| !im.skip && !init) {
        let keep: Vec<&Name> =
            im.names.iter().filter(|n| n.local == "_" || n.local == "*" || used.contains(&n.local)).collect();
        if keep.len() == im.names.len() {
            continue;
        }
        removed += im.names.len() - keep.len();
        match rebuild(im, &keep, c.fam) {
            None => {
                let (s, e) = line_bounds(text, im.start, im.end);
                edits.push(Edit { start: s, end: e, text: String::new() });
            }
            Some(t) if t.is_empty() => {}
            Some(t) => edits.push(Edit { start: im.start, end: im.end, text: t }),
        }
    }
    let region_start = imps.iter().map(|i| line_bounds(text, i.start, i.end).0).min().unwrap_or(0);
    let region_end = imps.iter().map(|i| line_bounds(text, i.start, i.end).1).max().unwrap_or(text.len());
    let applied = super::refactor::apply(text, &edits);
    let tail = text.len() - region_end;
    let region_new_end = applied.len() - tail;
    let sorted_region = if matches!(
        c.fam,
        Family::Python | Family::Java | Family::Kotlin | Family::Scala | Family::Rust | Family::Php | Family::Go
    ) {
        sort_runs(c.fam, &applied[region_start..region_new_end])
    } else {
        applied[region_start..region_new_end].to_string()
    };
    if sorted_region == text[region_start..region_end] {
        return Ok(Refactoring {
            edits: Vec::new(),
            cursor: None,
            warnings: vec!["imports are already optimized".into()],
        });
    }
    let mut warnings = Vec::new();
    if removed > 0 {
        warnings.push(format!("removed {removed} unused import(s)"));
    }
    if c.fam == Family::Rust {
        warnings.push("Rust imports starting with an uppercase letter (types, traits) are kept; cargo check reports the unused ones".into());
    }
    Ok(Refactoring {
        edits: vec![Edit { start: region_start, end: region_end, text: sorted_region }],
        cursor: None,
        warnings,
    })
}

fn function_ranges(a: &Analysis) -> Vec<(u32, u32)> {
    a.symbols
        .iter()
        .filter(|s| matches!(s.kind, SymKind::Function | SymKind::Method))
        .map(|s| (s.line, s.end_line.max(s.line)))
        .collect()
}

fn innermost_by_line(a: &Analysis, text: &str) -> Vec<Option<usize>> {
    let lines = text.bytes().filter(|b| *b == b'\n').count() + 2;
    let mut out: Vec<Option<usize>> = vec![None; lines];
    let mut order: Vec<usize> = (0..a.symbols.len())
        .filter(|k| a.symbols[*k].kind.is_container() && a.symbols[*k].end_line > a.symbols[*k].line)
        .collect();
    order.sort_by_key(|k| a.symbols[*k].line);
    for k in order {
        let s = &a.symbols[k];
        let end = (s.end_line as usize).min(lines - 1);
        for slot in out.iter_mut().take(end + 1).skip(s.line as usize) {
            *slot = Some(k);
        }
    }
    out
}

fn unused_locals(c: &Ctx, a: &Analysis) -> Vec<Finding> {
    let inner = innermost_by_line(a, c.text);
    let mut out = Vec::new();
    let mut seen: HashSet<usize> = HashSet::new();
    for (l0, l1) in function_ranges(a) {
        let lo = c.sig.partition_point(|t| t.line < l0);
        let hi = c.sig.partition_point(|t| t.line <= l1);
        let body: Vec<usize> = (lo..hi).collect();
        if body.is_empty() {
            continue;
        }
        if body
            .iter()
            .any(|i| matches!(c.t(*i), "eval" | "locals" | "vars" | "compact" | "extract" | "get_defined_vars"))
        {
            continue;
        }
        let member = |i: usize| {
            i > 0
                && c.t(i - 1) == "."
                && c.glued(i - 1)
                && !(i > 1 && c.t(i - 2) == "." && c.glued(i - 2))
                && c.fam != Family::Php
        };
        let mut counts: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
        for &i in &body {
            if c.is_name(i) && !member(i) {
                *counts.entry(c.t(i)).or_default() += 1;
            }
        }
        let mut py_globals: HashSet<&str> = HashSet::new();
        if c.fam == Family::Python {
            for (p, &i) in body.iter().enumerate() {
                if matches!(c.t(i), "global" | "nonlocal") {
                    for &k in &body[p + 1..] {
                        if c.sig[k].line != c.sig[i].line {
                            break;
                        }
                        py_globals.insert(c.t(k));
                    }
                }
            }
        }
        let mut decls: Vec<usize> = Vec::new();
        for (p, &i) in body.iter().enumerate() {
            let w = c.t(i);
            let next = c.t(i + 1);
            let next_is_assign =
                next == "=" && c.t(i + 2) != "=" && !(c.glued(i + 1) && matches!(c.t(i + 2), ">" | "~"));
            match c.fam {
                Family::Rust if w == "let" => {
                    let n = if c.t(i + 1) == "mut" { i + 2 } else { i + 1 };
                    if c.is_name(n)
                        && matches!(c.t(n + 1), "=" | ":" | ";")
                        && !(c.t(n + 1) == ":" && c.t(n + 2) == ":")
                        && !(c.t(n + 1) == "=" && c.t(n + 2) == "=")
                    {
                        decls.push(n);
                    }
                }
                Family::Js | Family::Ts if matches!(w, "const" | "let" | "var") => {
                    if c.is_name(i + 1) && matches!(c.t(i + 2), "=" | ":" | ";") && !(p > 0 && c.t(body[p - 1]) == "(")
                    {
                        decls.push(i + 1);
                    }
                }
                Family::Kotlin | Family::Swift | Family::Scala if matches!(w, "val" | "var" | "let") => {
                    if c.is_name(i + 1)
                        && matches!(c.t(i + 2), "=" | ":")
                        && !(p > 0 && matches!(c.t(body[p - 1]), "(" | ","))
                    {
                        decls.push(i + 1);
                    }
                }
                Family::Java | Family::CSharp | Family::Dart if w == "var" || w == "final" && c.fam == Family::Dart => {
                    if c.is_name(i + 1) && c.t(i + 2) == "=" {
                        decls.push(i + 1);
                    }
                }
                Family::Go if w == ":" && c.t(i + 1) == "=" && c.glued(i) => {
                    let mut k = p;
                    while k > 0 {
                        let prev = body[k - 1];
                        if c.is_name(prev) {
                            decls.push(prev);
                            if k >= 2 && c.t(body[k - 2]) == "," {
                                k -= 2;
                                continue;
                            }
                        }
                        break;
                    }
                }
                Family::Python
                    if c.first_on_line(i)
                        && c.sig[i].kind == Tok::Ident
                        && next_is_assign
                        && c.sig[i].line > l0
                        && c.depth[i] == c.depth[body[0]] =>
                {
                    if !py_globals.contains(w) {
                        decls.push(i);
                    }
                }
                Family::Php if c.first_on_line(i) && w.starts_with('$') && w != "$this" && next_is_assign => {
                    decls.push(i)
                }
                _ => {}
            }
        }
        for d in decls {
            let n = c.t(d);
            if n.starts_with('_') || n == "_" || !seen.insert(d) {
                continue;
            }
            let own = usize::from(c.is_name(d) && !member(d));
            if counts.get(n).copied().unwrap_or(0) > own {
                continue;
            }
            if c.fam == Family::Python && body.iter().any(|i| c.t(*i) == n && *i != d) {
                continue;
            }
            let exported = d > 1 && c.t(d - 2) == "export" || d > 0 && c.t(d - 1) == "export";
            let is_fn_name = a.symbols.iter().any(|s| {
                s.line == c.sig[d].line && s.name == n && matches!(s.kind, SymKind::Function | SymKind::Method)
            });
            let line = c.sig[d].line;
            let innermost =
                inner.get(line as usize).copied().flatten().map(|k| &a.symbols[k]).filter(|s| s.line < line).or_else(
                    || {
                        a.symbols
                            .iter()
                            .filter(|s| s.kind.is_container() && s.line < line && s.end_line >= line)
                            .max_by_key(|s| s.line)
                    },
                );
            if exported
                || is_fn_name
                || c.sig[d].col <= 1
                || innermost.is_some_and(|s| !matches!(s.kind, SymKind::Function | SymKind::Method))
            {
                continue;
            }
            let range = (c.sig[body[0]].start, c.sig[*body.last().expect("nonempty")].end);
            let a0 = c.all.partition_point(|t| t.start < range.0);
            let a1 = c.all.partition_point(|t| t.start < range.1);
            let in_strings =
                c.all[a0..a1].iter().any(|t| t.kind == Tok::Str && word_in(t.text(c.text), n.trim_start_matches('$')));
            if in_strings {
                continue;
            }
            let t = c.sig[d];
            out.push(Finding {
                kind: "unused_variable",
                name: n.to_string(),
                line: t.line,
                col: t.col,
                start: t.start,
                end: t.end,
                message: format!("variable `{n}` is never used"),
            });
        }
    }
    out
}

fn unused_private(c: &Ctx, a: &Analysis) -> Vec<Finding> {
    if !matches!(
        c.fam,
        Family::Java | Family::Kotlin | Family::Ts | Family::CSharp | Family::Php | Family::Swift | Family::Scala
    ) {
        return Vec::new();
    }
    let mut out = Vec::new();
    let lines: Vec<&str> = c.text.lines().collect();
    let mut counts: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for t in &c.sig {
        *counts.entry(t.text(c.text)).or_default() += 1;
    }
    for s in &a.symbols {
        if !matches!(
            s.kind,
            SymKind::Method | SymKind::Function | SymKind::Field | SymKind::Variable | SymKind::Constant
        ) || s.container.is_none()
        {
            continue;
        }
        let from = c.sig.partition_point(|t| t.line < s.line);
        let Some(decl) = (from..c.sig.len()).take_while(|k| c.sig[*k].line == s.line).find(|k| c.t(*k) == s.name)
        else {
            continue;
        };
        let line_toks: Vec<&str> = (0..decl).rev().take_while(|k| c.sig[*k].line == s.line).map(|k| c.t(k)).collect();
        if !line_toks.contains(&"private")
            || line_toks.contains(&"@")
            || line_toks.iter().any(|t| t.starts_with('@'))
            || line_toks.contains(&"override")
        {
            continue;
        }
        let above = s.line.checked_sub(2).and_then(|l| lines.get(l as usize)).map_or("", |l| l.trim());
        if above.starts_with('@') || above.starts_with('[') || s.name == "serialVersionUID" || s.name.starts_with("__")
        {
            continue;
        }
        let name = s.name.as_str();
        let bare = name.trim_start_matches('$');
        let n_name = counts.get(name).copied().unwrap_or(0);
        let n_bare = if bare == name { 0 } else { counts.get(bare).copied().unwrap_or(0) };
        let used = n_name + n_bare > 1 || c.all.iter().any(|t| t.kind == Tok::Str && word_in(t.text(c.text), bare));
        if used {
            continue;
        }
        let t = c.sig[decl];
        let what = if matches!(s.kind, SymKind::Method | SymKind::Function) { "method" } else { "field" };
        out.push(Finding {
            kind: "unused_private",
            name: name.to_string(),
            line: t.line,
            col: t.col,
            start: t.start,
            end: t.end,
            message: format!("private {what} `{name}` is never used"),
        });
    }
    out
}

fn unreachable(c: &Ctx, a: &Analysis) -> Vec<Finding> {
    let mut out = Vec::new();
    let fam = c.fam;
    let semis = fam.semicolons() || fam == Family::Rust;
    let inner = innermost_by_line(a, c.text);
    let item_kw = [
        "fn",
        "struct",
        "enum",
        "impl",
        "use",
        "const",
        "static",
        "mod",
        "trait",
        "type",
        "function",
        "class",
        "macro_rules",
        "func",
        "def",
    ];
    for i in 0..c.sig.len() {
        let w = c.t(i);
        if !matches!(w, "return" | "throw" | "break" | "continue" | "raise") || c.sig[i].kind != Tok::Keyword {
            continue;
        }
        if i > 0 && c.t(i - 1) == "yield" {
            continue;
        }
        let line = c.sig[i].line;
        let innermost = inner.get(line as usize).copied().flatten().map(|k| &a.symbols[k]);
        if innermost.is_some_and(|s| !matches!(s.kind, SymKind::Function | SymKind::Method))
            || matches!(c.t(i + 1), "?" | ":")
            || c.t(i + 1) == "(" && matches!(fam, Family::Ts | Family::Js) && c.t(i - 1) != "{" && c.t(i - 1) != ";"
        {
            continue;
        }
        let next = if fam == Family::Python {
            if !c.first_on_line(i) {
                continue;
            }
            let indent = c.sig[i].col;
            let mut depth = 0i32;
            let mut k = i + 1;
            let mut found = None;
            while k < c.sig.len() {
                if depth <= 0
                    && c.sig[k].line != c.sig[k - 1].line
                    && !continues(&c.text[c.sig[k - 1].end..c.sig[k].start])
                {
                    found = Some(k);
                    break;
                }
                match c.t(k) {
                    "(" | "[" | "{" => depth += 1,
                    ")" | "]" | "}" => depth -= 1,
                    _ => {}
                }
                k += 1;
            }
            match found {
                Some(k)
                    if c.sig[k].col == indent
                        && !matches!(c.t(k), "else" | "elif" | "except" | "finally" | "case" | "@") =>
                {
                    Some(k)
                }
                _ => None,
            }
        } else if fam == Family::Go {
            let mut depth = 0i32;
            let mut k = i + 1;
            let mut found = None;
            while k < c.sig.len() {
                let s = c.t(k);
                if depth == 0 && c.sig[k].line != c.sig[k - 1].line {
                    let prev = c.t(k - 1);
                    if !prev.ends_with([',', '+', '-', '*', '/', '%', '&', '|', '=', '<', '>', '!', '.', '(', '[']) {
                        found = Some(k);
                        break;
                    }
                }
                match s {
                    "(" | "[" | "{" => depth += 1,
                    ")" | "]" | "}" => {
                        depth -= 1;
                        if depth < 0 {
                            break;
                        }
                    }
                    _ => {}
                }
                k += 1;
            }
            found.filter(|k| !(matches!(c.t(*k), "}" | "case" | "default") || c.is_name(*k) && c.t(k + 1) == ":"))
        } else if semis {
            let prev = if i > 0 { c.t(i - 1) } else { "{" };
            if !matches!(prev, "{" | ";" | "}" | ":") || prev == ":" && fam == Family::Ts {
                continue;
            }
            let Some(semi) = stmt_end_semicolon(c, i + 1) else { continue };
            if matches!(fam, Family::Js | Family::Ts) && c.sig[semi].line != c.sig[i].line {
                continue;
            }
            let k = semi + 1;
            (k < c.sig.len()).then_some(k).filter(|k| {
                !(matches!(c.t(*k), "}" | "case" | "default" | "#" | "@")
                    || c.sig[*k].kind == Tok::Directive
                    || item_kw.contains(&c.t(*k))
                    || c.is_name(*k) && c.t(k + 1) == ":" && c.t(k + 2) != ":")
            })
        } else {
            None
        };
        if let Some(k) = next {
            let t = c.sig[k];
            let le = c.text[t.start..].find('\n').map_or(c.text.len(), |p| t.start + p);
            if out.iter().any(|f: &Finding| f.start == t.start) {
                continue;
            }
            out.push(Finding {
                kind: "unreachable",
                name: String::new(),
                line: t.line,
                col: t.col,
                start: t.start,
                end: le,
                message: format!("unreachable code after `{w}`"),
            });
        }
    }
    out
}

fn use_after_move(c: &Ctx) -> Vec<Finding> {
    let mut out = Vec::new();
    if c.fam != Family::Rust {
        return out;
    }
    let n = c.sig.len();
    let mut braces = Vec::with_capacity(n);
    let mut macro_paren = Vec::with_capacity(n);
    let mut d = 0i32;
    let mut stack: Vec<bool> = Vec::new();
    for i in 0..n {
        let t = c.t(i);
        if t == "}" {
            d -= 1;
        }
        braces.push(d);
        if t == "{" {
            d += 1;
        }
        if matches!(t, "(" | "[") {
            stack.push(i > 0 && c.t(i - 1) == "!" || stack.last().copied().unwrap_or(false));
        } else if matches!(t, ")" | "]") {
            stack.pop();
        }
        macro_paren.push(stack.last().copied().unwrap_or(false));
    }
    let owned_start =
        ["String", "Vec", "vec", "format", "Box", "HashMap", "HashSet", "BTreeMap", "BTreeSet", "VecDeque", "PathBuf"];
    for i in 0..n {
        if c.t(i) != "let" {
            continue;
        }
        let mut k = i + 1;
        if c.t(k) == "mut" {
            k += 1;
        }
        if !c.is_name(k) || c.t(k + 1) != "=" {
            continue;
        }
        let name = c.t(k);
        let Some(semi) = (k + 2..n.min(k + 200)).find(|&j| c.t(j) == ";" && braces[j] == braces[i]) else { continue };
        let init: Vec<&str> = (k + 2..semi).map(|j| c.t(j)).collect();
        let owned = init.first().is_some_and(|f| owned_start.contains(f))
            || init
                .windows(2)
                .any(|w| w[0] == "." && matches!(w[1], "to_string" | "to_owned" | "to_vec" | "into_boxed_slice"));
        if !owned || init.first() == Some(&"&") {
            continue;
        }
        let scope = braces[i];
        let mut moved: Option<usize> = None;
        let mut j = semi + 1;
        while j < n && braces[j] >= scope {
            let t = c.t(j);
            if t == "let" && c.t(j + 1) == name || t == "let" && c.t(j + 1) == "mut" && c.t(j + 2) == name {
                break;
            }
            if t == name && c.sig[j].kind == Tok::Ident && (j == 0 || c.t(j - 1) != ".") && c.t(j - 1) != "::" {
                if c.t(j + 1) == "=" && moved.is_some() {
                    moved = None;
                } else if let Some(m) = moved {
                    let tok = c.sig[j];
                    out.push(Finding {
                        kind: "use-after-move",
                        name: name.to_string(),
                        line: tok.line,
                        col: tok.col,
                        start: tok.start,
                        end: tok.end,
                        message: format!(
                            "`{name}` is used after it was moved on line {}; borrow it (&{name}) or clone it",
                            c.sig[m].line
                        ),
                    });
                    break;
                } else if braces[j] == scope
                    && !macro_paren[j]
                    && matches!(c.t(j - 1), "=" | "(" | ",")
                    && matches!(c.t(j + 1), ";" | ")" | ",")
                    && c.t(j - 1) != "&"
                    && !(c.t(j - 1) == "=" && matches!(c.t(j - 2), "=" | "!" | "<" | ">"))
                {
                    let stmt_start = (0..j).rev().find(|&x| matches!(c.t(x), ";" | "{" | "}")).map_or(0, |x| x + 1);
                    let returns = (stmt_start..j).any(|x| matches!(c.t(x), "return" | "break"));
                    let reassigned = c.t(stmt_start) == name && c.t(stmt_start + 1) == "=";
                    if !returns && !reassigned {
                        moved = Some(j);
                    }
                }
            }
            j += 1;
        }
    }
    out
}

pub fn inspect(lang: &Language, text: &str, path: &str, a: &Analysis) -> Vec<Finding> {
    if path.ends_with(".d.ts")
        || path.ends_with(".d.mts")
        || path.ends_with(".d.cts")
        || path.ends_with(".pyi")
        || path.contains(".min.")
    {
        return Vec::new();
    }
    let c = ctx(lang, text, a);
    let imps = imports(&c);
    let used = used_names(&c, &imps);
    let mut out = unused_import_findings(&c, &imps, &used, path.ends_with("__init__.py"));
    out.extend(unused_locals(&c, a));
    out.extend(unused_private(&c, a));
    out.extend(unreachable(&c, a));
    out.extend(use_after_move(&c));
    out.extend(dataflow::check(&c, a));
    out.sort_by_key(|f| f.start);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lang(id: &str) -> &'static Language {
        crate::lang::by_id(id).unwrap()
    }

    fn run(id: &str, src: &str) -> Vec<(String, String)> {
        let l = lang(id);
        let a = analyze(l, src);
        inspect(l, src, "x", &a).into_iter().map(|f| (f.kind.to_string(), f.name)).collect()
    }

    fn opt(id: &str, src: &str) -> String {
        let r = optimize_imports(lang(id), src, "x").unwrap();
        super::super::refactor::apply(src, &r.edits)
    }

    fn has(v: &[(String, String)], kind: &str, name: &str) -> bool {
        v.iter().any(|(k, n)| k == kind && n == name)
    }

    #[test]
    fn python_imports_and_locals() {
        let src = "import os, sys\nimport numpy as np\nfrom typing import List, Dict as D\nfrom . import helpers\n\ndef f(x):\n    tmp = 1\n    y = np.zeros(3)\n    print(f\"{sys.argv}\", y)\n    return List[int]\n    print('dead')\n";
        let v = run("python", src);
        assert!(
            has(&v, "unused_import", "os") && has(&v, "unused_import", "D") && has(&v, "unused_import", "helpers"),
            "{v:?}"
        );
        assert!(
            !has(&v, "unused_import", "sys") && !has(&v, "unused_import", "np") && !has(&v, "unused_import", "List"),
            "{v:?}"
        );
        assert!(has(&v, "unused_variable", "tmp") && !has(&v, "unused_variable", "y"), "{v:?}");
        assert!(v.iter().any(|(k, _)| k == "unreachable"), "{v:?}");
        let out = opt("python", src);
        assert!(out.starts_with("import sys\nfrom typing import List\nimport numpy as np\n\ndef f"), "{out}");
    }

    #[test]
    fn js_imports() {
        let src = "import React, { useState, useEffect as ue } from 'react';\nimport * as fs from \"fs\";\nimport './style.css';\nimport type { A, B } from './t';\n\nexport function App(): A {\n  const [n] = useState(0);\n  const unused = 3;\n  return <div>{n}</div>;\n}\n";
        let v = run("typescriptreact", src);
        assert!(
            has(&v, "unused_import", "ue") && has(&v, "unused_import", "fs") && has(&v, "unused_import", "B"),
            "{v:?}"
        );
        assert!(
            !has(&v, "unused_import", "React")
                && !has(&v, "unused_import", "useState")
                && !has(&v, "unused_import", "A"),
            "{v:?}"
        );
        assert!(has(&v, "unused_variable", "unused"), "{v:?}");
        let out = opt("typescriptreact", src);
        assert!(
            out.starts_with(
                "import React, { useState } from 'react';\nimport './style.css';\nimport type { A } from './t';\n"
            ),
            "{out}"
        );
    }

    #[test]
    fn go_rust_java_php() {
        let go = "package main\n\nimport (\n\t\"os\"\n\t\"fmt\"\n\tyaml \"gopkg.in/yaml.v3\"\n\t_ \"embed\"\n)\n\nfunc main() {\n\tx := 1\n\tfmt.Println(\"hi\")\n\treturn\n\tfmt.Println(\"dead\")\n}\n";
        let v = run("go", go);
        assert!(
            has(&v, "unused_import", "os") && has(&v, "unused_import", "yaml") && !has(&v, "unused_import", "fmt"),
            "{v:?}"
        );
        assert!(has(&v, "unused_variable", "x") && v.iter().any(|(k, _)| k == "unreachable"), "{v:?}");
        assert_eq!(
            opt("go", go).split("func").next().unwrap(),
            "package main\n\nimport (\n\t_ \"embed\"\n\t\"fmt\"\n)\n\n"
        );
        let rs = "use std::collections::{HashMap, HashSet};\nuse std::io::Write;\nuse crate::util::helper;\nuse std::fs;\n\nfn main() {\n    let m: HashMap<u8, u8> = HashMap::new();\n    let unused = 2;\n    fs::read(\"x\").ok();\n    return;\n    println!(\"{m:?}\");\n}\n";
        let v = run("rust", rs);
        assert!(
            has(&v, "unused_import", "helper")
                && !has(&v, "unused_import", "fs")
                && !has(&v, "unused_import", "Write")
                && !has(&v, "unused_import", "HashSet"),
            "{v:?}"
        );
        assert!(has(&v, "unused_variable", "unused") && !has(&v, "unused_variable", "m"), "{v:?}");
        assert!(v.iter().any(|(k, _)| k == "unreachable"), "{v:?}");
        let out = opt("rust", rs);
        assert!(
            out.starts_with("use std::collections::{HashMap, HashSet};\nuse std::fs;\nuse std::io::Write;\n\nfn main"),
            "{out}"
        );
        let java = "package a;\n\nimport java.util.Map;\nimport java.util.List;\nimport java.io.*;\n\npublic class A {\n    private int count;\n    private int used;\n    /** see {@link Map} */\n    private void helper() {}\n    public int get() { return used; }\n}\n";
        let v = run("java", java);
        assert!(has(&v, "unused_import", "List") && !has(&v, "unused_import", "Map"), "{v:?}");
        assert!(
            has(&v, "unused_private", "count")
                && has(&v, "unused_private", "helper")
                && !has(&v, "unused_private", "used"),
            "{v:?}"
        );
        assert!(
            opt("java", java).contains("import java.io.*;\nimport java.util.Map;\n\npublic"),
            "{}",
            opt("java", java)
        );
        let php = "<?php\nnamespace App;\n\nuse App\\Models\\User;\nuse App\\Models\\{Post, Tag};\n\nclass C {\n    use Loggable;\n    public function f(): User { return new Post(); }\n}\n";
        let v = run("php", php);
        assert!(
            has(&v, "unused_import", "Tag")
                && !has(&v, "unused_import", "User")
                && !has(&v, "unused_import", "Loggable"),
            "{v:?}"
        );
        assert!(opt("php", php).contains("use App\\Models\\{Post};"), "{}", opt("php", php));
    }

    #[test]
    fn no_false_unreachable() {
        let js = "function f(a) {\n  if (a) return 1;\n  switch (a) {\n    case 1:\n      return 2;\n    default:\n      break;\n  }\n  return helper();\n  function helper() { return 3; }\n}\n";
        assert!(run("javascript", js).iter().all(|(k, _)| k != "unreachable"), "{:?}", run("javascript", js));
        let cs = "class A { IEnumerable<int> F() { yield return 1; yield return 2; } }\n";
        assert!(run("csharp", cs).iter().all(|(k, _)| k != "unreachable"));
        let rs = "fn f(x: u8) -> u8 {\n    match x {\n        0 => return 1,\n        _ => {}\n    }\n    x\n}\n";
        assert!(run("rust", rs).iter().all(|(k, _)| k != "unreachable"), "{:?}", run("rust", rs));
    }

    #[test]
    fn dataflow_python() {
        let src = "import re\n\ndef f(s):\n    m = re.match(r\"(\\d+)\", s)\n    print(m.group(1))\n    g = re.search(\"x\", s)\n    if g:\n        print(g.group(0))\n    re.match(\"a\", s).group()\n    total = 0\n    total = compute()\n    keep = 1\n    keep = keep + 1\n    cfg = None\n    if cfg is None:\n        cfg = load()\n    n = 5\n    if n is None:\n        pass\n    return total, keep, cfg\n";
        let v = run("python", src);
        let names = |k: &str| v.iter().filter(|(kk, _)| kk == k).map(|(_, n)| n.clone()).collect::<Vec<_>>();
        assert_eq!(names("null_deref"), ["m", "match"], "{v:?}");
        assert_eq!(names("dead_store"), ["total"], "{v:?}");
        assert_eq!(names("constant_condition"), ["cfg", "n"], "{v:?}");
    }

    #[test]
    fn dataflow_js_and_branches() {
        let src = "function f(items) {\n  const el = document.querySelector('#x');\n  el.textContent = 'a';\n  const ok = document.getElementById('y');\n  if (ok) ok.remove();\n  items.find(i => i.id === 1).name;\n  let x = 1;\n  if (items.length) { x = 2; }\n  x = 3;\n  let y = 1;\n  if (items) {\n    y = 2;\n  }\n  console.log(x, y, el?.id);\n}\n";
        let v = run("javascript", src);
        let names = |k: &str| v.iter().filter(|(kk, _)| kk == k).map(|(_, n)| n.clone()).collect::<Vec<_>>();
        assert_eq!(names("possible_null"), ["el"], "{v:?}");
        assert_eq!(names("null_deref"), ["find"], "{v:?}");
        assert_eq!(names("dead_store"), ["x"], "{v:?}");
        assert!(names("constant_condition").is_empty(), "{v:?}");
    }

    #[test]
    fn detects_use_after_move() {
        let src = "fn main() {\n    let s = String::from(\"a\");\n    take(s);\n    println!(\"{}\", s);\n}\nfn ok() {\n    let v = vec![1];\n    println!(\"{:?}\", v);\n    take(&v);\n    take(v);\n}\nfn re() {\n    let mut s = String::new();\n    s = grow(s);\n    use_it(s);\n}\n";
        let f: Vec<(String, String)> = run("rust", src).into_iter().filter(|(k, _)| k == "use-after-move").collect();
        assert_eq!(f, vec![("use-after-move".to_string(), "s".to_string())]);
    }
}
