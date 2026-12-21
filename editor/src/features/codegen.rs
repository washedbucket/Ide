//! Code generation: getters and setters, constructors, equals and hash, builders and similar members from a class's
//! fields, for the languages with classes.

use super::refactor::{Doc, Edit, Refactoring};
use super::syntax::Family;
use crate::lang::lexer::{Tok, Token};
use crate::lang::{Language, SymKind};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Gen {
    Constructor,
    Getters,
    Setters,
    GettersAndSetters,
    ToString,
    EqualsHashCode,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Field {
    pub name: String,
    pub ty: String,
    pub readonly: bool,
    pub property: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct Class {
    pub name: String,
    pub fields: Vec<Field>,
    #[serde(skip)]
    body_open: Option<usize>,
    #[serde(skip)]
    body_close: Option<usize>,
    #[serde(skip)]
    line: usize,
    #[serde(skip)]
    end_line: usize,
}

const MODS: &[&str] = &[
    "pub",
    "private",
    "public",
    "protected",
    "internal",
    "readonly",
    "final",
    "mutable",
    "volatile",
    "transient",
    "late",
    "required",
    "open",
    "override",
    "lateinit",
    "abstract",
    "weak",
    "lazy",
    "unowned",
    "fileprivate",
    "declare",
    "optional",
    "var",
    "val",
    "let",
    "crate",
    "super",
    "in",
    "new",
];
const STATIC: &[&str] = &[
    "static",
    "const",
    "companion",
    "object",
    "class",
    "enum",
    "struct",
    "interface",
    "trait",
    "impl",
    "type",
    "typealias",
    "using",
    "import",
    "use",
    "package",
    "fn",
    "fun",
    "func",
    "def",
    "function",
    "constructor",
    "init",
    "deinit",
    "get",
    "set",
    "return",
    "if",
    "for",
    "while",
    "case",
    "default",
    "operator",
    "event",
    "delegate",
    "extension",
    "protocol",
    "mod",
    "macro_rules",
    "where",
    "subscript",
];

fn is_word(t: &Token) -> bool {
    matches!(t.kind, Tok::Ident | Tok::Type | Tok::Keyword)
}

fn split_top(d: &Doc, toks: &[&Token], idx: &[usize], seps: &[&str], by_line: bool) -> Vec<Vec<usize>> {
    let mut out: Vec<Vec<usize>> = Vec::new();
    let mut cur: Vec<usize> = Vec::new();
    let mut depth = 0i32;
    let mut angle = 0i32;
    let mut last_line = 0u32;
    let mut seen_eq = false;
    for &i in idx {
        let t = toks[i];
        let s = d.tok(t);
        if depth == 0 && angle == 0 && by_line && t.line != last_line && !cur.is_empty() {
            let prev = d.tok(toks[*cur.last().expect("nonempty")]);
            if !matches!(prev, "," | "=" | ":" | "<" | "|" | "&" | "(" | "[" | "->" | "." | "?")
                && !matches!(s, "." | "=" | "|" | "&" | "->" | "?" | ":" | "{")
            {
                out.push(std::mem::take(&mut cur));
                seen_eq = false;
            }
        }
        last_line = t.line;
        let mut close_block = false;
        if t.kind == Tok::Punct {
            match s {
                "=" => seen_eq = true,
                "(" | "[" | "{" => depth += 1,
                ")" | "]" if depth > 0 => depth -= 1,
                "}" if depth > 0 => {
                    depth -= 1;
                    close_block = depth == 0;
                }
                "<" if !seen_eq && depth == 0 && cur.last().is_some_and(|p| is_word(toks[*p])) => angle += 1,
                ">" if angle > 0 => angle -= 1,
                _ => {}
            }
            if depth == 0 && angle == 0 && seps.contains(&s) {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
                seen_eq = false;
                continue;
            }
        }
        cur.push(i);
        if close_block && !seen_eq {
            out.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn span(d: &Doc, toks: &[&Token], idx: &[usize]) -> String {
    match (idx.first(), idx.last()) {
        (Some(a), Some(b)) => d.text[toks[*a].start..toks[*b].end]
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .replace(" <", "<")
            .replace("< ", "<")
            .replace(" >", ">")
            .replace(" ,", ","),
        _ => String::new(),
    }
}

fn parse_member(d: &Doc, fam: Family, toks: &[&Token], stmt: &[usize]) -> Vec<Field> {
    let mut k = 0;
    let mut readonly = false;
    while k < stmt.len() {
        let t = toks[stmt[k]];
        let s = d.tok(t);
        if s == "@" || s == "#" || s.len() > 1 && s.starts_with('@') {
            if s.len() > 1 {
                k = k.wrapping_sub(1);
            }
            k = k.wrapping_add(1);
            if k < stmt.len() && matches!(d.tok(toks[stmt[k]]), "[") {
                let mut depth = 0;
                while k < stmt.len() {
                    match d.tok(toks[stmt[k]]) {
                        "[" => depth += 1,
                        "]" => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                    k += 1;
                }
                k += 1;
                continue;
            }
            k += 1;
            if k < stmt.len() && d.tok(toks[stmt[k]]) == "(" {
                let mut depth = 0;
                while k < stmt.len() {
                    match d.tok(toks[stmt[k]]) {
                        "(" => depth += 1,
                        ")" => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                    k += 1;
                }
                k += 1;
            }
            continue;
        }
        if t.kind == Tok::Directive || t.kind == Tok::Comment {
            k += 1;
            continue;
        }
        break;
    }
    let body: Vec<usize> = stmt[k..].to_vec();
    let Some(first) = body.first() else { return Vec::new() };
    let words: Vec<&str> = body.iter().map(|i| d.tok(toks[*i])).collect();
    if words
        .iter()
        .take_while(|w| MODS.contains(w) || STATIC.contains(w) || **w == "(" || **w == ")")
        .any(|w| STATIC.contains(w))
        || STATIC.contains(&d.tok(toks[*first]))
    {
        return Vec::new();
    }
    let eq = words.iter().position(|w| *w == "=" || *w == ":=");
    let paren = (0..words.len()).find(|i| words[*i] == "(" && (*i == 0 || words[*i - 1] != "pub"));
    let brace = words.iter().position(|w| *w == "{");
    let arrow = words.iter().position(|w| *w == "=>");
    if paren.is_some_and(|p| eq.is_none_or(|e| p < e)) && fam != Family::Go {
        return Vec::new();
    }
    let property = brace.is_some_and(|b| {
        eq.is_none_or(|e| b < e)
            && words
                .get(b + 1)
                .is_some_and(|w| matches!(*w, "get" | "set" | "init" | "private" | "protected" | "internal"))
    });
    if brace.is_some_and(|b| eq.is_none_or(|e| b < e)) && !property || arrow.is_some_and(|a| eq.is_none_or(|e| a < e)) {
        return Vec::new();
    }
    let end = [eq, if property { brace } else { None }].into_iter().flatten().min().unwrap_or(words.len());
    for w in &words[..end] {
        if matches!(*w, "val" | "let" | "readonly" | "final") {
            readonly = true;
        }
    }
    let mut start = 0;
    while start < end
        && (MODS.contains(&words[start])
            || words[start] == "(" && start > 0 && words[start - 1] == "pub"
            || words[start] == ")" && start > 0)
    {
        if words[start] == "pub" && words.get(start + 1) == Some(&"(") {
            start += 1;
            while start < end && words[start] != ")" {
                start += 1;
            }
        }
        start += 1;
    }
    let part: Vec<usize> = body[start..end].to_vec();
    let pw: Vec<&str> = words[start..end].to_vec();
    if part.is_empty() {
        return Vec::new();
    }
    let colon = pw.iter().position(|w| *w == ":");
    if fam == Family::Php {
        let Some(n) = pw.iter().position(|w| w.starts_with('$')) else { return Vec::new() };
        return vec![Field {
            name: pw[n].trim_start_matches('$').to_string(),
            ty: span(d, toks, &part[..n]),
            readonly,
            property: false,
        }];
    }
    if let Some(c) = colon
        && c > 0
        && fam != Family::Go
    {
        let Some(name_i) = (0..c).rev().find(|i| is_word(toks[part[*i]]) && pw[*i] != "?" && pw[*i] != "!") else {
            return Vec::new();
        };
        let name = pw[name_i];
        let ty = span(d, toks, &part[c + 1..]);
        let optional = pw.get(name_i + 1) == Some(&"?");
        return vec![Field {
            name: name.to_string(),
            ty: if optional && !ty.is_empty() { format!("{ty} | undefined") } else { ty },
            readonly,
            property: false,
        }];
    }
    if fam == Family::Go {
        let names: Vec<usize> =
            (0..pw.len()).take_while(|i| is_word(toks[part[*i]]) || pw[*i] == ",").filter(|i| pw[*i] != ",").collect();
        if names.is_empty() {
            return Vec::new();
        }
        let last = *names.last().expect("nonempty");
        if last + 1 >= pw.len() {
            if names.len() == 1 && pw.len() == 1 {
                return vec![Field {
                    name: pw[0].trim_start_matches('*').to_string(),
                    ty: pw[0].to_string(),
                    readonly: false,
                    property: false,
                }];
            }
            if names.len() >= 2 {
                let ty = pw[last].to_string();
                return names[..names.len() - 1]
                    .iter()
                    .map(|i| Field { name: pw[*i].to_string(), ty: ty.clone(), readonly: false, property: false })
                    .collect();
            }
            return Vec::new();
        }
        let ty = span(d, toks, &part[last + 1..]);
        let ty = if ty.starts_with('`') { String::new() } else { ty.split(" `").next().unwrap_or("").to_string() };
        return names
            .iter()
            .map(|i| Field { name: pw[*i].to_string(), ty: ty.clone(), readonly: false, property: false })
            .collect();
    }
    if fam.types_first() || matches!(fam, Family::Ts | Family::Js | Family::Python | Family::Ruby | Family::Other) {
        let groups = split_top(d, toks, &part, &[","], false);
        let mut out = Vec::new();
        let mut ty = String::new();
        for (gi, g) in groups.iter().enumerate() {
            let w: Vec<&str> = g.iter().map(|i| d.tok(toks[*i])).collect();
            let Some(ni) = (0..w.len()).rev().find(|i| is_word(toks[g[*i]]) && w[*i] != "]") else { continue };
            if gi == 0 {
                ty = span(d, toks, &g[..ni]);
            }
            if fam.types_first() && ty.is_empty() {
                continue;
            }
            let arr = w[ni + 1..].concat();
            out.push(Field {
                name: w[ni].to_string(),
                ty: format!("{ty}{}", if arr.starts_with('[') { "[]" } else { "" }),
                readonly,
                property,
            });
        }
        return out;
    }
    Vec::new()
}

fn match_close(toks: &[&Token], d: &Doc, open: usize) -> Option<usize> {
    let mut depth = 0i32;
    for (i, t) in toks.iter().enumerate().skip(open) {
        if t.kind == Tok::Punct {
            match d.tok(t) {
                "{" | "(" | "[" => depth += 1,
                "}" | ")" | "]" => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(i);
                    }
                }
                _ => {}
            }
        }
    }
    None
}

pub fn class_at(lang: &Language, text: &str, offset: usize) -> Result<Class, String> {
    let d = Doc::new(lang, text);
    let line = d.line_of(offset);
    let kinds = [SymKind::Class, SymKind::Struct];
    let (_, sym) = match d.enclosing(line, &kinds) {
        Some(x) => x,
        None => {
            let imp = d.enclosing(line, &[SymKind::Impl]).map(|(_, s)| s.name.clone());
            let name = imp
                .as_deref()
                .map(|n| n.split(" for ").last().unwrap_or(n).trim().to_string())
                .ok_or("put the cursor inside a class or struct")?;
            d.a.symbols
                .iter()
                .enumerate()
                .find(|(_, s)| kinds.contains(&s.kind) && s.name == name)
                .ok_or("put the cursor inside a class or struct")?
        }
    };
    let sig = d.sig();
    let fam = d.fam;
    let name = sym.name.clone();
    let (line, end_line) = (sym.line as usize, sym.end_line.max(sym.line) as usize);
    let mut fields: Vec<Field> = Vec::new();
    let name_tok = sig.iter().position(|t| t.line as usize == line && d.tok(t) == name).unwrap_or(0);
    if fam == Family::Python {
        let body: Vec<&Token> =
            sig.iter().copied().filter(|t| (t.line as usize) > line && (t.line as usize) <= end_line).collect();
        let class_indent = d.indent_of(line).len();
        let mut direct: Vec<usize> = Vec::new();
        let mut member_indent = None;
        let mut last_line = 0;
        for (i, t) in body.iter().enumerate() {
            if t.line != last_line {
                last_line = t.line;
                let ind = d.indent_of(t.line as usize).len();
                if ind > class_indent && member_indent.is_none() {
                    member_indent = Some(ind);
                }
                if Some(ind) == member_indent {
                    direct.push(i);
                }
            }
        }
        for s in &direct {
            let l = body[*s].line;
            let stmt: Vec<usize> = (*s..body.len()).take_while(|i| body[*i].line == l).collect();
            if d.tok(body[stmt[0]]) == "def" || d.tok(body[stmt[0]]) == "@" {
                continue;
            }
            for f in parse_member(&d, fam, &body, &stmt) {
                if f.ty.is_empty() && d.tok(body[stmt[0]]) != f.name {
                    continue;
                }
                if !f.ty.is_empty() || stmt.iter().any(|i| d.tok(body[*i]) == ":") {
                    fields.push(f);
                }
            }
        }
        for s in
            d.a.symbols
                .iter()
                .filter(|s| s.kind == SymKind::Field && (s.line as usize) > line && (s.line as usize) <= end_line)
        {
            let n = s.name.trim_start_matches("self.").to_string();
            if !fields.iter().any(|f| f.name == n) {
                fields.push(Field { name: n, ty: String::new(), readonly: false, property: false });
            }
        }
        return Ok(Class { name, fields, body_open: None, body_close: None, line, end_line });
    }
    let open = (name_tok..sig.len()).find(|i| {
        d.tok(sig[*i]) == "{"
            || d.tok(sig[*i]) == ";"
            || (d.tok(sig[*i]) == "(" && matches!(fam, Family::Kotlin | Family::Scala | Family::Rust))
    });
    let mut body_open = None;
    let mut body_close = None;
    if let Some(o) = open {
        let mut o = o;
        if d.tok(sig[o]) == "(" {
            let c = match_close(&sig, &d, o).ok_or("unbalanced parentheses")?;
            let params: Vec<usize> = ((o + 1)..c).collect();
            for g in split_top(&d, &sig, &params, &[","], false) {
                let w: Vec<&str> = g.iter().map(|i| d.tok(sig[*i])).collect();
                if fam == Family::Rust {
                    let ty = span(
                        &d,
                        &sig,
                        &g.iter().copied().filter(|i| !matches!(d.tok(sig[*i]), "pub")).collect::<Vec<_>>(),
                    );
                    fields.push(Field { name: fields.len().to_string(), ty, readonly: false, property: false });
                } else if w.iter().any(|x| *x == "val" || *x == "var") {
                    fields.extend(parse_member(&d, fam, &sig, &g));
                }
            }
            o = (c + 1..sig.len()).find(|i| matches!(d.tok(sig[*i]), "{" | ";")).unwrap_or(c);
            if d.tok(sig[o]) != "{" {
                body_close = Some(sig[c].end);
                return Ok(Class { name, fields, body_open: None, body_close, line, end_line });
            }
        }
        if d.tok(sig[o]) == "{" {
            let c = match_close(&sig, &d, o).ok_or("unbalanced braces")?;
            body_open = Some(sig[o].end);
            body_close = Some(sig[c].start);
            let inner: Vec<usize> = ((o + 1)..c).collect();
            let seps: &[&str] = if fam == Family::Rust { &[",", ";"] } else { &[";"] };
            let by_line = !fam.semicolons() || fam == Family::Ts || fam == Family::Js;
            let stmts: Vec<Vec<usize>> = split_top(&d, &sig, &inner, seps, by_line)
                .into_iter()
                .filter(|st| {
                    let w: Vec<&str> = st.iter().map(|i| d.tok(sig[*i])).collect();
                    match w.iter().position(|x| *x == "{") {
                        Some(b) => {
                            w.get(b + 1).is_some_and(|x| {
                                matches!(*x, "get" | "set" | "init" | "private" | "protected" | "internal")
                            }) || w[..b].contains(&"=")
                        }
                        None => true,
                    }
                })
                .collect();
            for s in stmts {
                fields.extend(parse_member(&d, fam, &sig, &s));
            }
        }
    }
    fields.retain(|f| !f.name.is_empty() && f.name != name);
    let mut seen = std::collections::HashSet::new();
    fields.retain(|f| seen.insert(f.name.clone()));
    Ok(Class { name, fields, body_open, body_close, line, end_line })
}

fn upper_first(s: &str) -> String {
    let mut c = s.chars();
    c.next().map_or(String::new(), |f| f.to_uppercase().collect::<String>() + c.as_str())
}

fn lower_first(s: &str) -> String {
    let mut c = s.chars();
    c.next().map_or(String::new(), |f| f.to_lowercase().collect::<String>() + c.as_str())
}

fn bare(name: &str) -> String {
    let n = name.trim_start_matches("m_").trim_start_matches('_').trim_start_matches('#');
    if n.is_empty() { name.to_string() } else { n.to_string() }
}

fn snake(name: &str) -> String {
    let mut out = String::new();
    for (i, c) in bare(name).chars().enumerate() {
        if c.is_uppercase() && i > 0 {
            out.push('_');
        }
        out.extend(c.to_lowercase());
    }
    out
}

fn ty_or(f: &Field) -> &str {
    if f.ty.is_empty() { "TYPE" } else { &f.ty }
}

fn is_bool(f: &Field) -> bool {
    matches!(f.ty.as_str(), "boolean" | "bool" | "Boolean" | "Bool")
}

fn is_copy(ty: &str) -> bool {
    matches!(
        ty,
        "i8" | "i16"
            | "i32"
            | "i64"
            | "i128"
            | "isize"
            | "u8"
            | "u16"
            | "u32"
            | "u64"
            | "u128"
            | "usize"
            | "f32"
            | "f64"
            | "bool"
            | "char"
    ) || ty.starts_with('&') && !ty.starts_with("&mut")
}

struct Ctx<'a> {
    c: &'a Class,
    fields: Vec<&'a Field>,
    unit: String,
    indent: String,
}

impl Ctx<'_> {
    fn m(&self, lines: &[String]) -> String {
        lines
            .iter()
            .map(|l| if l.is_empty() { String::new() } else { format!("{}{l}", self.indent) })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn u(&self, n: usize) -> String {
        self.unit.repeat(n)
    }
}

fn members(fam: Family, g: Gen, x: &Ctx, warnings: &mut Vec<String>) -> Result<Vec<String>, String> {
    let name = &x.c.name;
    let f = &x.fields;
    let u1 = x.u(1);
    let u2 = x.u(2);
    let mut out: Vec<String> = Vec::new();
    let getters = matches!(g, Gen::Getters | Gen::GettersAndSetters);
    let setters = matches!(g, Gen::Setters | Gen::GettersAndSetters);
    let settable: Vec<&&Field> = f.iter().filter(|f| !f.readonly && !f.property).collect();
    if setters && settable.is_empty() && !getters {
        return Err("every selected field is read-only".into());
    }
    let block = |head: String, body: Vec<String>, tail: &str| -> String {
        let mut v = vec![head];
        v.extend(body.into_iter().map(|b| format!("{u1}{b}")));
        v.push(tail.to_string());
        x.m(&v)
    };
    match fam {
        Family::Java | Family::CSharp | Family::Dart | Family::Cpp => {
            let cs = fam == Family::CSharp;
            let this = if fam == Family::Cpp { "this->" } else { "this." };
            match g {
                Gen::Constructor => {
                    if fam == Family::Dart {
                        out.push(x.m(&[format!(
                            "{name}({});",
                            f.iter().map(|f| format!("this.{}", f.name)).collect::<Vec<_>>().join(", ")
                        )]));
                    } else if fam == Family::Cpp {
                        let ps =
                            f.iter().map(|f| format!("{} {}", ty_or(f), bare(&f.name))).collect::<Vec<_>>().join(", ");
                        let init =
                            f.iter().map(|f| format!("{}({})", f.name, bare(&f.name))).collect::<Vec<_>>().join(", ");
                        out.push(x.m(&[format!(
                            "{name}({ps}){} {{}}",
                            if init.is_empty() { String::new() } else { format!(" : {init}") }
                        )]));
                    } else {
                        let ps = f
                            .iter()
                            .map(|f| format!("{} {}", ty_or(f), lower_first(&bare(&f.name))))
                            .collect::<Vec<_>>()
                            .join(", ");
                        let body =
                            f.iter().map(|f| format!("{this}{} = {};", f.name, lower_first(&bare(&f.name)))).collect();
                        out.push(block(format!("public {name}({ps}) {{"), body, "}"));
                    }
                }
                Gen::Getters | Gen::Setters | Gen::GettersAndSetters => {
                    for fl in f.iter().filter(|f| !f.property) {
                        let b = bare(&fl.name);
                        let t = ty_or(fl);
                        if cs {
                            let acc = if setters && !fl.readonly {
                                format!(" set => {} = value;", fl.name)
                            } else {
                                String::new()
                            };
                            out.push(x.m(&[format!("public {t} {} {{ get => {};{acc} }}", upper_first(&b), fl.name)]));
                            continue;
                        }
                        if fam == Family::Dart {
                            if !fl.name.starts_with('_') {
                                warnings
                                    .push(format!("`{}` is public; Dart does not need an accessor for it", fl.name));
                                continue;
                            }
                            if getters {
                                out.push(x.m(&[format!("{t} get {b} => {};", fl.name)]));
                            }
                            if setters && !fl.readonly {
                                out.push(x.m(&[format!("set {b}({t} value) => {} = value;", fl.name)]));
                            }
                            continue;
                        }
                        if getters {
                            let prefix = if is_bool(fl) { "is" } else { "get" };
                            if fam == Family::Cpp {
                                out.push(x.m(&[format!(
                                    "{t} {prefix}{}() const {{ return {}; }}",
                                    upper_first(&b),
                                    fl.name
                                )]));
                            } else {
                                out.push(block(
                                    format!("public {t} {prefix}{}() {{", upper_first(&b)),
                                    vec![format!("return {};", fl.name)],
                                    "}",
                                ));
                            }
                        }
                        if setters && !fl.readonly {
                            if fam == Family::Cpp {
                                out.push(x.m(&[format!(
                                    "void set{}(const {t}& value) {{ {} = value; }}",
                                    upper_first(&b),
                                    fl.name
                                )]));
                            } else {
                                let p = lower_first(&b);
                                out.push(block(
                                    format!("public void set{}({t} {p}) {{", upper_first(&b)),
                                    vec![format!("{this}{} = {p};", fl.name)],
                                    "}",
                                ));
                            }
                        }
                    }
                }
                Gen::ToString => match fam {
                    Family::Java => {
                        let mut parts = vec![format!("\"{name}{{\" +")];
                        for (i, fl) in f.iter().enumerate() {
                            let q = if fl.ty == "String" { "'\\''" } else { "" };
                            let sep = if i == 0 { "" } else { ", " };
                            let open = if q.is_empty() {
                                format!("\"{sep}{}=\"", fl.name)
                            } else {
                                format!("\"{sep}{}='\"", fl.name)
                            };
                            let close = if q.is_empty() { String::new() } else { " + '\\''".into() };
                            parts.push(format!("{u1}{open} + {}{close} +", fl.name));
                        }
                        parts.push(format!("{u1}'}}';"));
                        let mut body = vec![format!("return {}", parts[0])];
                        body.extend(parts[1..].iter().cloned());
                        out.push(block(
                            "@Override\n".to_string() + &x.indent + "public String toString() {",
                            body,
                            "}",
                        ));
                    }
                    Family::CSharp => {
                        let inner =
                            f.iter().map(|fl| format!("{} = {{{}}}", fl.name, fl.name)).collect::<Vec<_>>().join(", ");
                        out.push(
                            x.m(&[format!("public override string ToString() => $\"{name} {{{{ {inner} }}}}\";")]),
                        );
                    }
                    Family::Dart => {
                        let inner = f
                            .iter()
                            .map(|fl| {
                                format!(
                                    "{}: ${}",
                                    fl.name,
                                    if fl.name.starts_with('_') { format!("{{{}}}", fl.name) } else { fl.name.clone() }
                                )
                            })
                            .collect::<Vec<_>>()
                            .join(", ");
                        out.push(x.m(&["@override".into(), format!("String toString() => '{name}({inner})';")]));
                    }
                    _ => {
                        let mut s = format!("os << \"{name}{{\"");
                        for (i, fl) in f.iter().enumerate() {
                            s += &format!(" << \"{}{}=\" << v.{}", if i == 0 { "" } else { ", " }, fl.name, fl.name);
                        }
                        s += " << \"}\"";
                        out.push(block(
                            format!("friend std::ostream& operator<<(std::ostream& os, const {name}& v) {{"),
                            vec![format!("return {s};")],
                            "}",
                        ));
                        warnings.push("needs #include <ostream>".into());
                    }
                },
                Gen::EqualsHashCode => match fam {
                    Family::Java => {
                        let cmp = f
                            .iter()
                            .map(|fl| {
                                if matches!(fl.ty.as_str(), "int" | "long" | "short" | "byte" | "char" | "boolean") {
                                    format!("{} == that.{}", fl.name, fl.name)
                                } else if matches!(fl.ty.as_str(), "double" | "float") {
                                    format!("{}.compare(that.{}, {}) == 0", upper_first(&fl.ty), fl.name, fl.name)
                                } else {
                                    format!("Objects.equals({}, that.{})", fl.name, fl.name)
                                }
                            })
                            .collect::<Vec<_>>();
                        let ret = if cmp.is_empty() { "true".to_string() } else { cmp.join(" && ") };
                        out.push(block(
                            "@Override\n".to_string() + &x.indent + "public boolean equals(Object o) {",
                            vec![
                                "if (this == o) return true;".into(),
                                "if (o == null || getClass() != o.getClass()) return false;".into(),
                                format!("{name} that = ({name}) o;"),
                                format!("return {ret};"),
                            ],
                            "}",
                        ));
                        out.push(block(
                            "@Override\n".to_string() + &x.indent + "public int hashCode() {",
                            vec![format!(
                                "return Objects.hash({});",
                                f.iter().map(|f| f.name.clone()).collect::<Vec<_>>().join(", ")
                            )],
                            "}",
                        ));
                    }
                    Family::CSharp => {
                        let cmp =
                            f.iter().map(|fl| format!("Equals({}, other.{})", fl.name, fl.name)).collect::<Vec<_>>();
                        let ret = if cmp.is_empty() { "true".to_string() } else { cmp.join(" && ") };
                        out.push(block(
                            "public override bool Equals(object? obj) {".to_string(),
                            vec![
                                format!("if (obj is not {name} other) return false;"),
                                "if (ReferenceEquals(this, other)) return true;".into(),
                                format!("return {ret};"),
                            ],
                            "}",
                        ));
                        let mut body = vec!["var hash = new HashCode();".to_string()];
                        body.extend(f.iter().map(|fl| format!("hash.Add({});", fl.name)));
                        body.push("return hash.ToHashCode();".into());
                        out.push(block("public override int GetHashCode() {".into(), body, "}"));
                    }
                    Family::Dart => {
                        let cmp: Vec<String> = f.iter().map(|fl| format!("other.{} == {}", fl.name, fl.name)).collect();
                        out.push(x.m(&[
                            "@override".into(),
                            "bool operator ==(Object other) =>".to_string(),
                            format!("{u2}identical(this, other) ||"),
                            format!(
                                "{u2}other is {name} && runtimeType == other.runtimeType{}{};",
                                if cmp.is_empty() { "" } else { " && " },
                                cmp.join(" && ")
                            ),
                        ]));
                        let hash = match f.len() {
                            0 => "0".to_string(),
                            1 => format!("{}.hashCode", f[0].name),
                            n if n <= 20 => format!(
                                "Object.hash({})",
                                f.iter().map(|f| f.name.clone()).collect::<Vec<_>>().join(", ")
                            ),
                            _ => format!(
                                "Object.hashAll([{}])",
                                f.iter().map(|f| f.name.clone()).collect::<Vec<_>>().join(", ")
                            ),
                        };
                        out.push(x.m(&["@override".into(), format!("int get hashCode => {hash};")]));
                    }
                    _ => {
                        let cmp: Vec<String> = f.iter().map(|fl| format!("{} == o.{}", fl.name, fl.name)).collect();
                        out.push(x.m(&[
                            format!(
                                "bool operator==(const {name}& o) const {{ return {}; }}",
                                if cmp.is_empty() { "true".into() } else { cmp.join(" && ") }
                            ),
                            format!("bool operator!=(const {name}& o) const {{ return !(*this == o); }}"),
                        ]));
                    }
                },
            }
        }
        Family::Ts | Family::Js => {
            let ts = fam == Family::Ts;
            let typed = |f: &Field| {
                if ts && !f.ty.is_empty() {
                    format!("{}: {}", bare(&f.name), f.ty.trim_end_matches(" | undefined"))
                } else {
                    bare(&f.name)
                }
            };
            let rt = |t: &str| if ts { format!(": {t}") } else { String::new() };
            match g {
                Gen::Constructor => {
                    let ps = f.iter().map(|fl| typed(fl)).collect::<Vec<_>>().join(", ");
                    out.push(block(
                        format!("constructor({ps}) {{"),
                        f.iter().map(|fl| format!("this.{} = {};", fl.name, bare(&fl.name))).collect(),
                        "}",
                    ));
                }
                Gen::Getters | Gen::Setters | Gen::GettersAndSetters => {
                    for fl in f {
                        let b = bare(&fl.name);
                        let accessor = fl.name != b;
                        let t = fl.ty.trim_end_matches(" | undefined");
                        if getters {
                            if accessor {
                                out.push(block(
                                    format!("get {b}(){} {{", rt(t)),
                                    vec![format!("return this.{};", fl.name)],
                                    "}",
                                ));
                            } else {
                                out.push(block(
                                    format!("get{}(){} {{", upper_first(&b), rt(t)),
                                    vec![format!("return this.{};", fl.name)],
                                    "}",
                                ));
                            }
                        }
                        if setters && !fl.readonly {
                            let head = if accessor {
                                format!("set {b}({}) {{", typed(fl))
                            } else {
                                format!("set{}({}){} {{", upper_first(&b), typed(fl), rt("void"))
                            };
                            out.push(block(head, vec![format!("this.{} = {};", fl.name, b)], "}"));
                        }
                    }
                }
                Gen::ToString => {
                    let inner =
                        f.iter().map(|fl| format!("{}=${{this.{}}}", fl.name, fl.name)).collect::<Vec<_>>().join(", ");
                    out.push(block(
                        format!("toString(){} {{", rt("string")),
                        vec![format!("return `{name}({inner})`;")],
                        "}",
                    ));
                }
                Gen::EqualsHashCode => {
                    let cmp: Vec<String> =
                        f.iter().map(|fl| format!("this.{} === other.{}", fl.name, fl.name)).collect();
                    let p = if ts { format!("other: {name}") } else { "other".into() };
                    out.push(block(
                        format!("equals({p}){} {{", rt("boolean")),
                        vec![format!("return {};", if cmp.is_empty() { "true".to_string() } else { cmp.join(" && ") })],
                        "}",
                    ));
                }
            }
        }
        Family::Python => match g {
            Gen::Constructor => {
                let ps = f
                    .iter()
                    .map(|fl| if fl.ty.is_empty() { bare(&fl.name) } else { format!("{}: {}", bare(&fl.name), fl.ty) })
                    .collect::<Vec<_>>();
                let mut all = vec!["self".to_string()];
                all.extend(ps);
                let mut body: Vec<String> =
                    f.iter().map(|fl| format!("self.{} = {}", fl.name, bare(&fl.name))).collect();
                if body.is_empty() {
                    body.push("pass".into());
                }
                out.push(block(format!("def __init__({}) -> None:", all.join(", ")), body, ""));
            }
            Gen::Getters | Gen::Setters | Gen::GettersAndSetters => {
                for fl in f {
                    let b = bare(&fl.name);
                    let rt = if fl.ty.is_empty() { String::new() } else { format!(" -> {}", fl.ty) };
                    let pt = if fl.ty.is_empty() { String::new() } else { format!(": {}", fl.ty) };
                    if fl.name == b {
                        if getters {
                            out.push(block(
                                format!("def get_{}(self){rt}:", snake(&b)),
                                vec![format!("return self.{}", fl.name)],
                                "",
                            ));
                        }
                        if setters {
                            out.push(block(
                                format!("def set_{}(self, value{pt}) -> None:", snake(&b)),
                                vec![format!("self.{} = value", fl.name)],
                                "",
                            ));
                        }
                        continue;
                    }
                    if getters {
                        out.push(
                            x.m(&["@property".into()])
                                + "\n"
                                + &block(format!("def {b}(self){rt}:"), vec![format!("return self.{}", fl.name)], ""),
                        );
                    }
                    if setters {
                        out.push(
                            x.m(&[format!("@{b}.setter")])
                                + "\n"
                                + &block(
                                    format!("def {b}(self, value{pt}) -> None:"),
                                    vec![format!("self.{} = value", fl.name)],
                                    "",
                                ),
                        );
                    }
                }
            }
            Gen::ToString => {
                let inner =
                    f.iter().map(|fl| format!("{}={{self.{}!r}}", fl.name, fl.name)).collect::<Vec<_>>().join(", ");
                out.push(block("def __repr__(self) -> str:".into(), vec![format!("return f\"{name}({inner})\"")], ""));
            }
            Gen::EqualsHashCode => {
                let tuple = |p: &str| {
                    let items: Vec<String> = f.iter().map(|fl| format!("{p}.{}", fl.name)).collect();
                    if items.len() == 1 { format!("({},)", items[0]) } else { format!("({})", items.join(", ")) }
                };
                out.push(block(
                    "def __eq__(self, other: object) -> bool:".into(),
                    vec![
                        format!("if not isinstance(other, {name}):"),
                        format!("{u1}return NotImplemented"),
                        format!("return {} == {}", tuple("self"), tuple("other")),
                    ],
                    "",
                ));
                out.push(block(
                    "def __hash__(self) -> int:".into(),
                    vec![format!("return hash({})", tuple("self"))],
                    "",
                ));
            }
        },
        Family::Kotlin | Family::Swift | Family::Scala => match g {
            Gen::Getters | Gen::Setters | Gen::GettersAndSetters => {
                return Err("properties already have accessors in this language".into());
            }
            Gen::Constructor => {
                if fam == Family::Swift {
                    let ps =
                        f.iter().map(|fl| format!("{}: {}", bare(&fl.name), ty_or(fl))).collect::<Vec<_>>().join(", ");
                    out.push(block(
                        format!("init({ps}) {{"),
                        f.iter().map(|fl| format!("self.{} = {}", fl.name, bare(&fl.name))).collect(),
                        "}",
                    ));
                } else {
                    let ps =
                        f.iter().map(|fl| format!("{}: {}", bare(&fl.name), ty_or(fl))).collect::<Vec<_>>().join(", ");
                    let kw = if fam == Family::Kotlin { "constructor" } else { "def this" };
                    let body: Vec<String> =
                        f.iter().map(|fl| format!("this.{} = {}", fl.name, bare(&fl.name))).collect();
                    if fam == Family::Scala {
                        warnings.push(
                            "Scala auxiliary constructors must call this(...) first; prefer constructor parameters"
                                .into(),
                        );
                    }
                    out.push(block(format!("{kw}({ps}) {{"), body, "}"));
                    if f.iter().any(|fl| fl.readonly) {
                        warnings.push("read-only properties cannot be assigned in a secondary constructor".into());
                    }
                }
            }
            Gen::ToString => {
                if fam == Family::Swift {
                    let inner =
                        f.iter().map(|fl| format!("{}: \\({})", fl.name, fl.name)).collect::<Vec<_>>().join(", ");
                    out.push(x.m(&[format!("var description: String {{ \"{name}({inner})\" }}")]));
                    warnings.push(format!("add CustomStringConvertible to {name}'s conformances"));
                } else {
                    let inner = f.iter().map(|fl| format!("{}=${}", fl.name, fl.name)).collect::<Vec<_>>().join(", ");
                    let kw = if fam == Family::Kotlin {
                        "override fun toString(): String ="
                    } else {
                        "override def toString: String ="
                    };
                    out.push(
                        x.m(&[format!("{kw} {}\"{name}({inner})\"", if fam == Family::Scala { "s" } else { "" })]),
                    );
                }
            }
            Gen::EqualsHashCode => match fam {
                Family::Swift => {
                    let cmp: Vec<String> = f.iter().map(|fl| format!("lhs.{} == rhs.{}", fl.name, fl.name)).collect();
                    out.push(block(
                        format!("static func == (lhs: {name}, rhs: {name}) -> Bool {{"),
                        vec![if cmp.is_empty() { "true".into() } else { cmp.join(" && ") }],
                        "}",
                    ));
                    out.push(block(
                        "func hash(into hasher: inout Hasher) {".into(),
                        f.iter().map(|fl| format!("hasher.combine({})", fl.name)).collect(),
                        "}",
                    ));
                    warnings.push(format!("add Hashable to {name}'s conformances"));
                }
                Family::Kotlin => {
                    let cmp: Vec<String> = f.iter().map(|fl| format!("{} == other.{}", fl.name, fl.name)).collect();
                    out.push(block(
                        "override fun equals(other: Any?): Boolean {".into(),
                        vec![
                            "if (this === other) return true".into(),
                            format!("if (other !is {name}) return false"),
                            format!("return {}", if cmp.is_empty() { "true".into() } else { cmp.join(" && ") }),
                        ],
                        "}",
                    ));
                    out.push(x.m(&[format!(
                        "override fun hashCode(): Int = listOf<Any?>({}).hashCode()",
                        f.iter().map(|f| f.name.clone()).collect::<Vec<_>>().join(", ")
                    )]));
                }
                _ => {
                    let cmp: Vec<String> = f.iter().map(|fl| format!("{} == o.{}", fl.name, fl.name)).collect();
                    out.push(block(
                        "override def equals(other: Any): Boolean = other match {".into(),
                        vec![
                            format!(
                                "case o: {name} => {}",
                                if cmp.is_empty() { "true".into() } else { cmp.join(" && ") }
                            ),
                            "case _ => false".into(),
                        ],
                        "}",
                    ));
                    out.push(x.m(&[format!(
                        "override def hashCode: Int = ({}).##",
                        f.iter().map(|f| f.name.clone()).collect::<Vec<_>>().join(", ")
                    )]));
                }
            },
        },
        Family::Php => match g {
            Gen::Constructor => {
                let ps = f
                    .iter()
                    .map(|fl| {
                        format!("{}${}", if fl.ty.is_empty() { String::new() } else { format!("{} ", fl.ty) }, fl.name)
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                out.push(
                    block(format!("public function __construct({ps})"), vec![], "")
                        .replace(&format!("{ps})\n"), &format!("{ps})\n{}{{\n", x.indent))
                        .trim_end()
                        .to_string()
                        + "\n"
                        + &x.m(&f
                            .iter()
                            .map(|fl| format!("{u1}$this->{} = ${};", fl.name, fl.name))
                            .chain(std::iter::once("}".to_string()))
                            .collect::<Vec<_>>()),
                );
            }
            Gen::Getters | Gen::Setters | Gen::GettersAndSetters => {
                for fl in f {
                    let rt = if fl.ty.is_empty() { String::new() } else { format!(": {}", fl.ty) };
                    let pt = if fl.ty.is_empty() { String::new() } else { format!("{} ", fl.ty) };
                    let b = upper_first(&bare(&fl.name));
                    if getters {
                        out.push(block(
                            format!("public function {}{b}(){rt} {{", if is_bool(fl) { "is" } else { "get" }),
                            vec![format!("return $this->{};", fl.name)],
                            "}",
                        ));
                    }
                    if setters && !fl.readonly {
                        out.push(block(
                            format!("public function set{b}({pt}${}): void {{", fl.name),
                            vec![format!("$this->{} = ${};", fl.name, fl.name)],
                            "}",
                        ));
                    }
                }
            }
            Gen::ToString => {
                let parts = f
                    .iter()
                    .map(|fl| format!("'{}=' . var_export($this->{}, true)", fl.name, fl.name))
                    .collect::<Vec<_>>()
                    .join(" . ', ' . ");
                out.push(block(
                    "public function __toString(): string {".into(),
                    vec![format!("return '{name}(' . {} . ')';", if parts.is_empty() { "''".into() } else { parts })],
                    "}",
                ));
            }
            Gen::EqualsHashCode => {
                let cmp: Vec<String> =
                    f.iter().map(|fl| format!("$this->{} === $other->{}", fl.name, fl.name)).collect();
                out.push(block(
                    "public function equals(self $other): bool {".into(),
                    vec![format!("return {};", if cmp.is_empty() { "true".into() } else { cmp.join(" && ") })],
                    "}",
                ));
            }
        },
        Family::Rust => {
            let tuple = f.iter().all(|fl| fl.name.chars().all(|c| c.is_ascii_digit()));
            match g {
                Gen::Constructor => {
                    let ps = f
                        .iter()
                        .map(|fl| {
                            if tuple {
                                format!("f{}: {}", fl.name, ty_or(fl))
                            } else {
                                format!("{}: {}", fl.name, ty_or(fl))
                            }
                        })
                        .collect::<Vec<_>>()
                        .join(", ");
                    let init = if tuple {
                        format!("Self({})", f.iter().map(|fl| format!("f{}", fl.name)).collect::<Vec<_>>().join(", "))
                    } else if f.is_empty() {
                        "Self {}".into()
                    } else {
                        format!("Self {{ {} }}", f.iter().map(|fl| fl.name.clone()).collect::<Vec<_>>().join(", "))
                    };
                    out.push(block(format!("pub fn new({ps}) -> Self {{"), vec![init], "}"));
                }
                Gen::Getters | Gen::Setters | Gen::GettersAndSetters => {
                    for fl in f {
                        let t = ty_or(fl);
                        let n = if tuple { format!("field{}", fl.name) } else { fl.name.clone() };
                        if getters {
                            if is_copy(t) {
                                out.push(block(
                                    format!("pub fn {n}(&self) -> {t} {{"),
                                    vec![format!("self.{}", fl.name)],
                                    "}",
                                ));
                            } else if t == "String" {
                                out.push(block(
                                    format!("pub fn {n}(&self) -> &str {{"),
                                    vec![format!("&self.{}", fl.name)],
                                    "}",
                                ));
                            } else if let Some(inner) = t.strip_prefix("Vec<").and_then(|s| s.strip_suffix('>')) {
                                out.push(block(
                                    format!("pub fn {n}(&self) -> &[{inner}] {{"),
                                    vec![format!("&self.{}", fl.name)],
                                    "}",
                                ));
                            } else {
                                out.push(block(
                                    format!("pub fn {n}(&self) -> &{t} {{"),
                                    vec![format!("&self.{}", fl.name)],
                                    "}",
                                ));
                            }
                        }
                        if setters {
                            out.push(block(
                                format!("pub fn set_{n}(&mut self, {n}: {t}) {{"),
                                vec![format!("self.{} = {n};", fl.name)],
                                "}",
                            ));
                        }
                    }
                }
                Gen::ToString | Gen::EqualsHashCode => {}
            }
        }
        Family::Go => {
            let r = name.chars().next().map_or("r".into(), |c| c.to_lowercase().to_string());
            match g {
                Gen::Constructor => {
                    let ps = f
                        .iter()
                        .map(|fl| format!("{} {}", lower_first(&fl.name), ty_or(fl)))
                        .collect::<Vec<_>>()
                        .join(", ");
                    let init = f
                        .iter()
                        .map(|fl| format!("{}: {}", fl.name, lower_first(&fl.name)))
                        .collect::<Vec<_>>()
                        .join(", ");
                    out.push(block(
                        format!("func New{}({ps}) *{name} {{", upper_first(name)),
                        vec![format!("return &{name}{{{init}}}")],
                        "}",
                    ));
                }
                Gen::Getters | Gen::Setters | Gen::GettersAndSetters => {
                    for fl in f {
                        let exported = fl.name.chars().next().is_some_and(char::is_uppercase);
                        let g = if exported { format!("Get{}", fl.name) } else { upper_first(&fl.name) };
                        if getters {
                            out.push(block(
                                format!("func ({r} *{name}) {g}() {} {{", ty_or(fl)),
                                vec![format!("return {r}.{}", fl.name)],
                                "}",
                            ));
                        }
                        if setters {
                            out.push(block(
                                format!("func ({r} *{name}) Set{}(v {}) {{", upper_first(&fl.name), ty_or(fl)),
                                vec![format!("{r}.{} = v", fl.name)],
                                "}",
                            ));
                        }
                    }
                }
                Gen::ToString => {
                    let fmt = f.iter().map(|fl| format!("{}: %v", fl.name)).collect::<Vec<_>>().join(", ");
                    let args = f.iter().map(|fl| format!(", {r}.{}", fl.name)).collect::<String>();
                    out.push(block(
                        format!("func ({r} {name}) String() string {{"),
                        vec![format!("return fmt.Sprintf(\"{name}{{{fmt}}}\"{args})")],
                        "}",
                    ));
                }
                Gen::EqualsHashCode => {
                    let cmp: Vec<String> = f.iter().map(|fl| format!("{r}.{} == o.{}", fl.name, fl.name)).collect();
                    out.push(block(
                        format!("func ({r} {name}) Equal(o {name}) bool {{"),
                        vec![format!("return {}", if cmp.is_empty() { "true".into() } else { cmp.join(" && ") })],
                        "}",
                    ));
                }
            }
        }
        _ => return Err("code generation is not available for this language".into()),
    }
    Ok(out)
}

fn ensure_import(d: &Doc, fam: Family, module: &str) -> Option<Edit> {
    let text = d.text;
    let (line, check) = match fam {
        Family::Java => (format!("import {module};"), format!("import {module};")),
        Family::Go => (format!("import \"{module}\""), format!("\"{module}\"")),
        _ => return None,
    };
    if text.contains(&check)
        || fam == Family::Java && text.contains(&format!("import {}.*;", module.rsplit_once('.').map_or("", |x| x.0)))
    {
        return None;
    }
    if fam == Family::Go
        && let Some(p) = text.find("import (")
    {
        let at = p + "import (".len();
        return Some(Edit { start: at, end: at, text: format!("\n\t\"{module}\"") });
    }
    let mut after = 0;
    let mut had_import = false;
    for (i, l) in text.lines().enumerate() {
        let t = l.trim_start();
        if t.starts_with("package ") || t.starts_with("import ") {
            after = d.line_end(i + 1) + 1;
            had_import = t.starts_with("import ");
        }
    }
    if after == 0 {
        return Some(Edit { start: 0, end: 0, text: format!("{line}\n\n") });
    }
    let after = after.min(text.len());
    Some(Edit { start: after, end: after, text: format!("{}{line}\n", if had_import { "" } else { "\n" }) })
}

fn indent_unit(d: &Doc) -> String {
    if d.fam == Family::Go {
        return "\t".into();
    }
    let mut best: Option<usize> = None;
    for l in d.text.lines() {
        if l.starts_with('\t') {
            return "\t".into();
        }
        let n = l.len() - l.trim_start_matches(' ').len();
        if n > 0 && !l.trim().is_empty() && !l.trim_start().starts_with('*') {
            best = Some(best.map_or(n, |b| b.min(n)));
        }
    }
    " ".repeat(best.unwrap_or(4).clamp(2, 8))
}

fn rust_derive(d: &Doc, c: &Class, wanted: &[&str]) -> Option<Edit> {
    let mut l = c.line;
    while l > 1 {
        let prev = d.text[d.line_start(l - 1)..d.line_end(l - 1)].trim();
        if !(prev.starts_with("#[") || prev.starts_with("///") || prev.starts_with("//")) {
            break;
        }
        l -= 1;
        if let Some(inner) = prev.strip_prefix("#[derive(").and_then(|s| s.strip_suffix(")]")) {
            let have: Vec<&str> = inner.split(',').map(str::trim).filter(|s| !s.is_empty()).collect();
            let missing: Vec<&str> = wanted.iter().copied().filter(|w| !have.contains(w)).collect();
            if missing.is_empty() {
                return None;
            }
            let s = d.line_start(l);
            let ind = d.indent_of(l);
            let all: Vec<&str> = have.into_iter().chain(missing).collect();
            return Some(Edit { start: s, end: d.line_end(l), text: format!("{ind}#[derive({})]", all.join(", ")) });
        }
    }
    let s = d.line_start(c.line);
    Some(Edit { start: s, end: s, text: format!("{}#[derive({})]\n", d.indent_of(c.line), wanted.join(", ")) })
}

fn find_inherent_impl(d: &Doc, name: &str) -> Option<usize> {
    let sig = d.sig();
    for i in 0..sig.len() {
        if d.tok(sig[i]) != "impl" {
            continue;
        }
        let mut j = i + 1;
        if sig.get(j).is_some_and(|t| d.tok(t) == "<") {
            let mut depth = 0;
            while j < sig.len() {
                match d.tok(sig[j]) {
                    "<" => depth += 1,
                    ">" => {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    _ => {}
                }
                j += 1;
            }
            j += 1;
        }
        if sig.get(j).is_none_or(|t| d.tok(t) != name) {
            continue;
        }
        let open = (j..sig.len()).find(|k| matches!(d.tok(sig[*k]), "{" | "for" | ";"))?;
        if d.tok(sig[open]) != "{" {
            continue;
        }
        return match_close(&sig, d, open).map(|c| sig[c].start);
    }
    None
}

pub fn generate(
    lang: &Language,
    text: &str,
    offset: usize,
    g: Gen,
    only: Option<&[String]>,
) -> Result<Refactoring, String> {
    let c = class_at(lang, text, offset)?;
    let d = Doc::new(lang, text);
    let fam = d.fam;
    let fields: Vec<&Field> = c.fields.iter().filter(|f| only.is_none_or(|o| o.contains(&f.name))).collect();
    if fields.is_empty() && !matches!(g, Gen::Constructor | Gen::ToString) {
        return Err(format!("`{}` has no fields to use", c.name));
    }
    let unit = indent_unit(&d);
    let class_indent = d.indent_of(c.line);
    let mut warnings = Vec::new();
    let mut edits = Vec::new();
    if fam == Family::Rust {
        match g {
            Gen::ToString => {
                if let Some(e) = rust_derive(&d, &c, &["Debug"]) {
                    edits.push(e);
                }
                let end = (d.line_end(c.end_line) + 1).min(text.len());
                let names: Vec<&Field> = fields.clone();
                let tuple = names.iter().all(|f| f.name.chars().all(|ch| ch.is_ascii_digit()));
                let fmt = if tuple {
                    format!("{}({})", c.name, names.iter().map(|_| "{}").collect::<Vec<_>>().join(", "))
                } else {
                    format!(
                        "{} {{{{ {} }}}}",
                        c.name,
                        names.iter().map(|f| format!("{}: {{}}", f.name)).collect::<Vec<_>>().join(", ")
                    )
                };
                let args: String = names.iter().map(|f| format!(", self.{}", f.name)).collect();
                let ci = &class_indent;
                let body = format!(
                    "\n{ci}impl std::fmt::Display for {} {{\n{ci}{unit}fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {{\n{ci}{unit}{unit}write!(f, \"{fmt}\"{args})\n{ci}{unit}}}\n{ci}}}\n",
                    c.name
                );
                edits.push(Edit { start: end, end, text: body });
                warnings
                    .push("every field must implement Display; use {:?} for the ones that only implement Debug".into());
                return Ok(Refactoring { edits, cursor: None, warnings });
            }
            Gen::EqualsHashCode => {
                let e = rust_derive(&d, &c, &["PartialEq", "Eq", "Hash"])
                    .ok_or("PartialEq, Eq and Hash are already derived")?;
                warnings.push("floating-point fields cannot derive Eq or Hash".into());
                return Ok(Refactoring { edits: vec![e], cursor: None, warnings });
            }
            _ => {}
        }
    }
    let (member_indent, insert_at, wrap) = match fam {
        Family::Rust => match find_inherent_impl(&d, &c.name) {
            Some(close) => {
                let l = d.line_of(close);
                (format!("{}{unit}", d.indent_of(l)), d.line_start(l), None)
            }
            None => (
                format!("{class_indent}{unit}"),
                (d.line_end(c.end_line) + 1).min(text.len()),
                Some(format!("impl {} {{", c.name)),
            ),
        },
        Family::Go => (class_indent.clone(), (d.line_end(c.end_line) + 1).min(text.len()), Some(String::new())),
        Family::Python => {
            let mut last = c.end_line;
            while last > c.line && d.text[d.line_start(last)..d.line_end(last)].trim().is_empty() {
                last -= 1;
            }
            (format!("{class_indent}{unit}"), (d.line_end(last) + 1).min(text.len()), None)
        }
        _ => {
            let close = c.body_close.ok_or("this class has no body to add members to")?;
            if c.body_open.is_none() {
                return Err("this class has no body to add members to".into());
            }
            let l = d.line_of(close);
            let before = &text[d.line_start(l)..close];
            if before.trim().is_empty() {
                (format!("{}{unit}", d.indent_of(l)), d.line_start(l), None)
            } else {
                (format!("{class_indent}{unit}"), close, Some("\n".into()))
            }
        }
    };
    let x = Ctx { c: &c, fields: fields.clone(), unit: unit.clone(), indent: member_indent.clone() };
    let mut ms = members(fam, g, &x, &mut warnings)?;
    for m in ms.iter_mut() {
        *m = m.lines().map(str::trim_end).collect::<Vec<_>>().join("\n").trim_end().to_string();
    }
    if ms.is_empty() {
        return Err("nothing to generate".into());
    }
    let joined = ms.join("\n\n");
    let prev_text = text[..insert_at].trim_end();
    let needs_gap = !(prev_text.ends_with('{') || prev_text.ends_with(':') && fam == Family::Python);
    let text_out = match (&wrap, fam) {
        (Some(head), Family::Rust) => format!("\n{class_indent}{head}\n{joined}\n{class_indent}}}\n"),
        (Some(_), Family::Go) => format!("\n{joined}\n"),
        (Some(_), _) => format!("\n\n{joined}\n{class_indent}"),
        (None, _) => format!("{}{joined}\n", if needs_gap { "\n" } else { "" }),
    };
    if fam == Family::Java
        && g == Gen::EqualsHashCode
        && let Some(e) = ensure_import(&d, fam, "java.util.Objects")
    {
        edits.push(e);
    }
    if fam == Family::Go
        && g == Gen::ToString
        && let Some(e) = ensure_import(&d, fam, "fmt")
    {
        edits.push(e);
    }
    if fields.iter().any(|f| f.ty.is_empty()) && !matches!(fam, Family::Python | Family::Js | Family::Php) {
        warnings.push("some field types could not be read; replace TYPE".into());
    }
    let cursor = insert_at + text_out.len() - text_out.trim_start_matches('\n').len();
    edits.push(Edit { start: insert_at, end: insert_at, text: text_out });
    let shift: usize = edits.iter().filter(|e| e.start < insert_at).map(|e| e.text.len() - (e.end - e.start)).sum();
    Ok(Refactoring { edits, cursor: Some(cursor + shift), warnings })
}

#[cfg(test)]
mod tests {
    use super::super::refactor::apply;
    use super::*;

    fn lang(id: &str) -> &'static Language {
        crate::lang::by_id(id).unwrap()
    }

    fn names(c: &Class) -> Vec<(&str, &str)> {
        c.fields.iter().map(|f| (f.name.as_str(), f.ty.as_str())).collect()
    }

    #[test]
    fn reads_fields() {
        let java = "package a;\n\npublic class Point {\n    private static final int MAX = 3;\n    private final int x;\n    private List<String> tags = new ArrayList<>();\n    @Nullable private String label;\n\n    public int x() { return x; }\n}\n";
        let c = class_at(lang("java"), java, java.find("tags").unwrap()).unwrap();
        assert_eq!(names(&c), vec![("x", "int"), ("tags", "List<String>"), ("label", "String")]);
        assert!(c.fields[0].readonly);
        let rs = "#[derive(Clone)]\npub struct User {\n    pub name: String,\n    pub(crate) age: u32,\n    tags: Vec<String>,\n}\n";
        let c = class_at(lang("rust"), rs, rs.find("age").unwrap()).unwrap();
        assert_eq!(names(&c), vec![("name", "String"), ("age", "u32"), ("tags", "Vec<String>")]);
        let ts = "export class Cart {\n  private items: Item[] = [];\n  readonly owner: string;\n  total?: number;\n  static count = 0;\n  add(i: Item): void { this.items.push(i); }\n}\n";
        let c = class_at(lang("typescript"), ts, 10).unwrap();
        assert_eq!(names(&c), vec![("items", "Item[]"), ("owner", "string"), ("total", "number | undefined")]);
        let go = "type Server struct {\n\tHost string\n\tport, retries int\n\tlog *Logger `json:\"-\"`\n}\n";
        let c = class_at(lang("go"), go, 5).unwrap();
        assert_eq!(names(&c), vec![("Host", "string"), ("port", "int"), ("retries", "int"), ("log", "*Logger")]);
        let py = "class Account:\n    owner: str\n    limit: int = 5\n\n    def __init__(self, owner):\n        self.owner = owner\n        self._balance = 0\n";
        let c = class_at(lang("python"), py, 20).unwrap();
        assert_eq!(names(&c), vec![("owner", "str"), ("limit", "int"), ("_balance", "")]);
        let kt = "data class Money(val amount: Long, var currency: String) {\n    var note: String? = null\n}\n";
        let c = class_at(lang("kotlin"), kt, 5).unwrap();
        assert_eq!(names(&c), vec![("amount", "Long"), ("currency", "String"), ("note", "String?")]);
        let cs = "public class Order {\n    private readonly int _id;\n    public string Name { get; set; }\n}\n";
        let c = class_at(lang("csharp"), cs, 5).unwrap();
        assert_eq!(names(&c), vec![("_id", "int"), ("Name", "string")]);
        assert!(c.fields[1].property);
    }

    #[test]
    fn generates_members() {
        let java = "package a;\n\nimport java.util.List;\n\npublic class Point {\n    private final int x;\n    private String label;\n}\n";
        let r = generate(lang("java"), java, java.find("label").unwrap(), Gen::Constructor, None).unwrap();
        let out = apply(java, &r.edits);
        assert!(out.contains("    private String label;\n\n    public Point(int x, String label) {\n        this.x = x;\n        this.label = label;\n    }\n}\n"), "{out}");
        let r = generate(lang("java"), java, java.find("label").unwrap(), Gen::GettersAndSetters, None).unwrap();
        let out = apply(java, &r.edits);
        assert!(
            out.contains("public int getX() {")
                && out.contains("public void setLabel(String label) {")
                && !out.contains("setX"),
            "{out}"
        );
        let r = generate(lang("java"), java, java.find("label").unwrap(), Gen::EqualsHashCode, None).unwrap();
        let out = apply(java, &r.edits);
        assert!(
            out.contains("import java.util.List;\nimport java.util.Objects;\n")
                && out.contains("return x == that.x && Objects.equals(label, that.label);")
                && out.contains("return Objects.hash(x, label);"),
            "{out}"
        );
        let rs = "#[derive(Clone)]\npub struct User {\n    name: String,\n    age: u32,\n}\n";
        let r = generate(lang("rust"), rs, rs.find("age").unwrap(), Gen::GettersAndSetters, None).unwrap();
        let out = apply(rs, &r.edits);
        assert!(out.contains("\nimpl User {\n    pub fn name(&self) -> &str {\n        &self.name\n    }\n\n    pub fn set_name(&mut self, name: String) {"), "{out}");
        assert!(out.contains("pub fn age(&self) -> u32 {"), "{out}");
        let r = generate(lang("rust"), &out, out.find("age").unwrap(), Gen::Constructor, None).unwrap();
        let out2 = apply(&out, &r.edits);
        assert!(
            out2.contains(
                "    }\n\n    pub fn new(name: String, age: u32) -> Self {\n        Self { name, age }\n    }\n}\n"
            ),
            "{out2}"
        );
        let r = generate(lang("rust"), rs, 30, Gen::EqualsHashCode, None).unwrap();
        assert!(apply(rs, &r.edits).starts_with("#[derive(Clone, PartialEq, Eq, Hash)]\npub struct User"));
        let py =
            "class Account:\n    def __init__(self, owner):\n        self.owner = owner\n        self._balance = 0\n";
        let r = generate(lang("python"), py, 20, Gen::ToString, None).unwrap();
        let out = apply(py, &r.edits);
        assert!(out.ends_with("        self._balance = 0\n\n    def __repr__(self) -> str:\n        return f\"Account(owner={self.owner!r}, _balance={self._balance!r})\"\n"), "{out}");
        let r = generate(lang("python"), py, 20, Gen::Getters, Some(&["_balance".to_string()])).unwrap();
        assert!(apply(py, &r.edits).contains("    @property\n    def balance(self):\n        return self._balance\n"));
        let go = "package main\n\ntype Server struct {\n\tHost string\n\tport int\n}\n";
        let r = generate(lang("go"), go, go.find("port").unwrap(), Gen::ToString, None).unwrap();
        let out = apply(go, &r.edits);
        assert!(out.contains("package main\n\nimport \"fmt\"\n") && out.contains("func (s Server) String() string {\n\treturn fmt.Sprintf(\"Server{Host: %v, port: %v}\", s.Host, s.port)\n}\n"), "{out}");
        let ts = "class Cart {\n  private _items: Item[] = [];\n}\n";
        let r = generate(lang("typescript"), ts, 15, Gen::Getters, None).unwrap();
        assert!(
            apply(ts, &r.edits).contains("  get items(): Item[] {\n    return this._items;\n  }\n}"),
            "{}",
            apply(ts, &r.edits)
        );
        let kt = "class P(val a: Int)\n";
        assert!(generate(lang("kotlin"), kt, 3, Gen::Getters, None).is_err());
    }
}
