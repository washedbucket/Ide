//! Live analysis while typing: symbols for the outline and problems such as unclosed brackets, strings and comments
//! and mixed indentation.

use std::collections::{HashMap, HashSet};

use super::lexer::{self, Tok, Token};
use super::{Language, SymKind};
use crate::diagnostics::Severity;

#[derive(Clone, Debug, serde::Serialize)]
pub struct Symbol {
    pub name: String,
    pub kind: SymKind,
    pub line: u32,
    pub col: u32,
    pub depth: u16,
    pub container: Option<usize>,
    pub end_line: u32,

    pub signature: String,

    pub doc: String,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct Problem {
    pub line: u32,
    pub col: u32,
    pub severity: Severity,
    pub message: String,
}

pub struct Analysis {
    pub tokens: Vec<Token>,
    pub symbols: Vec<Symbol>,
    pub problems: Vec<Problem>,

    pub members: Vec<String>,
}

const MODIFIERS: &[&str] = &[
    "mut",
    "async",
    "unsafe",
    "static",
    "inline",
    "extern",
    "override",
    "open",
    "abstract",
    "final",
    "sealed",
    "data",
    "inner",
    "private",
    "public",
    "protected",
    "internal",
    "export",
    "default",
    "virtual",
    "partial",
    "readonly",
    "declare",
    "pub",
    "rec",
    "local",
    "lazy",
    "mutable",
    "suspend",
    "operator",
    "infix",
];

const NOT_BEFORE_DEF: &[&str] = &[
    "return", "new", "else", "case", "throw", "if", "while", "for", "switch", "catch", "sizeof", "typeof", "await",
    "yield", "in", "of", "delete", "do", "goto", "when", "and", "or", "not", "is", "as",
];

struct Ctx<'a> {
    src: &'a str,
    lines: Vec<&'a str>,
    lang: &'a Language,
    sig: Vec<Token>,
    first_on_line: Vec<bool>,
}

impl Ctx<'_> {
    fn text(&self, i: usize) -> &str {
        self.sig.get(i).map_or("", |t| t.text(self.src))
    }
    fn is(&self, i: usize, s: &str) -> bool {
        self.sig.get(i).is_some_and(|t| t.kind == Tok::Punct && t.text(self.src) == s)
    }
    fn kind(&self, i: usize) -> Option<Tok> {
        self.sig.get(i).map(|t| t.kind)
    }
    fn is_name(&self, i: usize) -> bool {
        matches!(self.kind(i), Some(Tok::Ident | Tok::Type))
    }

    fn glued(&self, i: usize) -> bool {
        match (self.sig.get(i), self.sig.get(i + 1)) {
            (Some(a), Some(b)) => a.end == b.start,
            _ => false,
        }
    }

    fn skip_group(&self, i: usize) -> usize {
        let open = self.text(i).to_string();
        let close = match open.as_str() {
            "(" => ")",
            "[" => "]",
            "{" => "}",
            "<" => ">",
            _ => return i + 1,
        };
        let mut depth = 0;
        let mut j = i;
        while j < self.sig.len() && j < i + 400 {
            if self.is(j, &open) {
                depth += 1;
            } else if self.is(j, close) {
                depth -= 1;
                if depth == 0 {
                    return j + 1;
                }
            }
            j += 1;
        }
        j
    }
    fn line_text(&self, line: u32) -> &str {
        self.lines.get(line as usize - 1).copied().unwrap_or("")
    }

    fn body_follows(&self, from: usize, limit: usize) -> bool {
        let mut j = from;
        while j < self.sig.len() && j < from + limit {
            match self.text(j) {
                "{" if self.kind(j) == Some(Tok::Punct) => return true,
                ";" | "}" if self.kind(j) == Some(Tok::Punct) => return false,
                "(" | "[" if self.kind(j) == Some(Tok::Punct) => {
                    j = self.skip_group(j);
                    continue;
                }
                _ => {}
            }
            j += 1;
        }
        false
    }
}

pub fn analyze(lang: &Language, src: &str) -> Analysis {
    let lexed = lexer::lex(lang, src);
    let k = lang.k;

    let mut sig = Vec::with_capacity(lexed.tokens.len());
    let mut first_on_line = Vec::with_capacity(lexed.tokens.len());
    let mut last_line = 0;
    let mut doc_lines: HashMap<u32, String> = HashMap::new();
    for t in &lexed.tokens {
        if t.kind == Tok::Comment {
            if t.line != last_line {
                let body = t.text(src).lines().next().unwrap_or("").to_string();
                doc_lines.insert(t.line, body);
            }
            continue;
        }
        if t.kind == Tok::Newline {
            continue;
        }
        first_on_line.push(t.line != last_line);
        last_line = t.line;
        sig.push(*t);
    }
    let cx = Ctx { src, lines: src.split('\n').collect(), lang, sig, first_on_line };

    let mut symbols: Vec<Symbol> = Vec::new();
    let mut seen_assign: HashSet<(Option<usize>, String)> = HashSet::new();
    let mut members: HashSet<String> = HashSet::new();

    let mut braces: Vec<Option<usize>> = Vec::new();
    let mut pending_container: Option<usize> = None;
    let mut indents: Vec<(usize, usize)> = Vec::new();

    let indent_of = |line: u32| -> usize {
        cx.line_text(line).chars().take_while(|c| c.is_whitespace()).map(|c| if c == '\t' { 4 } else { 1 }).sum()
    };

    let mut named: HashSet<usize> = HashSet::new();
    let mut i = 0;
    while i < cx.sig.len() {
        let t = cx.sig[i];
        let text = t.text(src);
        let already_named = named.contains(&i);

        if k.indent_scopes && cx.first_on_line[i] {
            let w = indent_of(t.line);
            while indents.last().is_some_and(|(iw, _)| *iw >= w) {
                if let Some((_, s)) = indents.pop() {
                    symbols[s].end_line = t.line.saturating_sub(1).max(symbols[s].line);
                }
            }
        }
        let container =
            if k.indent_scopes { indents.last().map(|(_, s)| *s) } else { braces.iter().rev().find_map(|c| *c) };

        if t.kind == Tok::Punct {
            match text {
                "{" => {
                    braces.push(pending_container.take());
                }
                "}" => {
                    if let Some(Some(c)) = braces.pop() {
                        symbols[c].end_line = t.line;
                    }
                }
                ";" => pending_container = None,
                "." | ":" | ">" => {
                    let member_access = text == "."
                        || (text == ":" && cx.is(i.wrapping_sub(1), ":"))
                        || (text == ">" && cx.is(i.wrapping_sub(1), "-"));
                    if member_access && cx.is_name(i + 1) {
                        members.insert(cx.text(i + 1).to_string());
                    }
                }
                _ => {}
            }
        }

        let mut add = |symbols: &mut Vec<Symbol>, name_idx: usize, kind: SymKind, container: Option<usize>| -> usize {
            named.insert(name_idx);
            let nt = cx.sig[name_idx];
            let mut doc = Vec::new();
            let mut l = t.line.saturating_sub(1);
            while let Some(d) = doc_lines.get(&l) {
                doc.push(d.trim().to_string());
                l = l.saturating_sub(1);
            }
            doc.reverse();
            let depth = std::iter::successors(container, |c| symbols[*c].container).count() as u16;
            let line = cx.line_text(t.line).trim();
            symbols.push(Symbol {
                name: nt.text(src).to_string(),
                kind,
                line: nt.line,
                col: nt.col,
                depth,
                container,
                end_line: nt.line,
                signature: line.chars().take(160).collect(),
                doc: doc.join("\n"),
            });
            symbols.len() - 1
        };

        let mut defined: Option<usize> = None;

        if t.kind == Tok::Keyword
            && let Some(mut kind) = lang.def_kind(text)
        {
            let mut j = i + 1;
            while MODIFIERS.contains(&cx.text(j)) {
                j += 1;
            }
            if lang.def_kind(cx.text(j)).is_some() && cx.kind(j) == Some(Tok::Keyword) {
            } else if kind == SymKind::Impl {
                let mut parts = Vec::new();
                if cx.is(j, "<") {
                    j = cx.skip_group(j);
                }
                while j < cx.sig.len() && !cx.is(j, "{") && cx.text(j) != "where" && parts.len() < 12 {
                    if cx.is(j, "<") {
                        j = cx.skip_group(j);
                        continue;
                    }
                    if cx.is_name(j) || cx.text(j) == "for" {
                        parts.push(cx.text(j).to_string());
                    }
                    j += 1;
                }
                if !parts.is_empty() {
                    let idx = add(&mut symbols, i, kind, container);
                    symbols[idx].name = parts.join(" ");
                    defined = Some(idx);
                }
            } else if kind == SymKind::Type && text == "typedef" && k.c_style {
                let mut j2 = j;
                let mut last_name = None;
                while j2 < cx.sig.len() && !cx.is(j2, ";") && j2 < j + 200 {
                    if cx.is(j2, "{") || cx.is(j2, "(") {
                        j2 = cx.skip_group(j2);
                        continue;
                    }
                    if cx.is_name(j2) {
                        last_name = Some(j2);
                    }
                    j2 += 1;
                }
                if let Some(n) = last_name {
                    defined = Some(add(&mut symbols, n, kind, container));
                }
            } else if matches!(kind, SymKind::Variable | SymKind::Constant)
                && (cx.is(j, "{") || cx.is(j, "[") || cx.is(j, "("))
            {
                let end = cx.skip_group(j);
                for n in j + 1..end.saturating_sub(1) {
                    let next = cx.text(n + 1);
                    if cx.kind(n) == Some(Tok::Ident) && matches!(next, "," | "}" | "]" | ")" | "=") {
                        add(&mut symbols, n, SymKind::Variable, container);
                    }
                }
            } else {
                let mut receiver = false;
                if kind == SymKind::Function && cx.is(j, "(") {
                    j = cx.skip_group(j);
                    receiver = true;
                }
                if cx.is(j, "<") {
                    j = cx.skip_group(j);
                }
                if cx.is(j, "*") {
                    j += 1;
                }
                if cx.is_name(j) {
                    while (cx.is(j + 1, ".") || cx.is(j + 1, ":") && lang.id == "lua") && cx.is_name(j + 2) {
                        j += 2;
                    }
                    let type_def =
                        matches!(kind, SymKind::Struct | SymKind::Class | SymKind::Enum | SymKind::Interface);
                    let is_forward_decl = k.c_style && type_def && !cx.body_follows(j + 1, 60);
                    if !is_forward_decl {
                        if matches!(kind, SymKind::Variable | SymKind::Constant)
                            && cx.is(j + 1, "=")
                            && (matches!(cx.text(j + 2), "function" | "async")
                                || (cx.is(j + 2, "(") && cx.is(cx.skip_group(j + 2), "=")))
                        {
                            kind = SymKind::Function;
                        }
                        if kind == SymKind::Function
                            && (receiver
                                || container.is_some_and(|c| {
                                    symbols[c].kind.is_type_like() || symbols[c].kind == SymKind::Impl
                                }))
                        {
                            kind = SymKind::Method;
                        }
                        if kind == SymKind::Type {
                            match cx.text(j + 1) {
                                "struct" => kind = SymKind::Struct,
                                "interface" => kind = SymKind::Interface,
                                _ => {}
                            }
                        }
                        defined = Some(add(&mut symbols, j, kind, container));
                    }
                }
            }
        }

        let shorthand_keyword = k.method_shorthand
            && t.kind == Tok::Keyword
            && matches!(text, "get" | "set" | "static" | "constructor")
            && cx.is(i + 1, "(");
        if defined.is_none()
            && !already_named
            && (t.kind == Tok::Ident || shorthand_keyword)
            && cx.is(i + 1, "(")
            && (k.c_style || k.method_shorthand)
        {
            let prev_ok = if i == 0 {
                k.method_shorthand
            } else {
                let p = cx.sig[i - 1];
                let pt = p.text(src);
                match p.kind {
                    Tok::Type | Tok::Ident => k.c_style,
                    Tok::Keyword => !NOT_BEFORE_DEF.contains(&pt),
                    Tok::Punct => {
                        (k.c_style && matches!(pt, "*" | "&" | ">" | "]" | "?" | ":" | "~"))
                            || (k.method_shorthand && matches!(pt, "{" | "}" | ";") && cx.first_on_line[i])
                    }
                    _ => false,
                }
            };
            let after = cx.skip_group(i + 1);
            let arrow_body =
                cx.is(after, "=") && cx.is(after + 1, ">") && matches!(lang.id.as_str(), "csharp" | "dart");
            if prev_ok && (cx.body_follows(after, 40) || arrow_body) && !cx.is(i.wrapping_sub(1), ".") {
                let kind = if container.is_some_and(|c| symbols[c].kind.is_type_like()) {
                    SymKind::Method
                } else {
                    SymKind::Function
                };
                defined = Some(add(&mut symbols, i, kind, container));
            }
        }

        if defined.is_none() && !already_named && k.c_style && t.kind == Tok::Ident && i > 0 {
            let p = cx.sig[i - 1];
            let pt = p.text(src);
            let typed = match p.kind {
                Tok::Type | Tok::Ident => !cx.is(i.wrapping_sub(2), ".") && !cx.is(i.wrapping_sub(2), "->"),
                Tok::Punct => matches!(pt, ">" | "]" | "*" | "&" | "?") && cx.is_name(i.wrapping_sub(2)) || pt == ">",
                _ => false,
            };
            let next = cx.text(i + 1);
            let assign = next == "=" && !cx.is(i + 2, "=") && !cx.is(i + 2, ">");
            if typed && (assign || matches!(next, ";" | "," | ")")) && cx.kind(i + 1) == Some(Tok::Punct) {
                defined = Some(add(&mut symbols, i, SymKind::Variable, container));
            }
        }

        if defined.is_none() && !already_named && k.assign_defs && cx.first_on_line[i] {
            let (name_idx, is_field) = if matches!(text, "self" | "this") && cx.is(i + 1, ".") && cx.is_name(i + 2) {
                (i + 2, true)
            } else {
                (i, false)
            };
            let n = name_idx + 1;
            let op = cx.text(n);
            let is_assign = (op == "=" && !(cx.glued(n) && matches!(cx.text(n + 1), "=" | ">" | "~")))
                || (matches!(op, ":" | "?" | "+") && cx.is(n + 1, "=") && cx.glued(n) && op != "+")
                || (op == "<" && cx.is(n + 1, "-") && cx.glued(n));
            if cx.kind(name_idx) == Some(Tok::Ident) && is_assign {
                let name = cx.text(name_idx).to_string();
                let owner = if is_field {
                    std::iter::successors(container, |c| symbols[*c].container)
                        .find(|c| symbols[*c].kind == SymKind::Class)
                } else {
                    container
                };
                if seen_assign.insert((owner, name.clone())) {
                    let kind = if is_field || name.starts_with('@') {
                        SymKind::Field
                    } else if name.len() > 1 && name.chars().all(|c| c.is_uppercase() || c == '_' || c.is_ascii_digit())
                    {
                        SymKind::Constant
                    } else {
                        SymKind::Variable
                    };
                    defined = Some(add(&mut symbols, name_idx, kind, owner));
                }
            }
        }

        if defined.is_none() && !already_named && !k.indent_scopes && t.kind == Tok::Ident {
            let owner = braces.last().copied().flatten();
            if let Some(o) = owner {
                let prev = if i > 0 { cx.text(i - 1) } else { "" };
                let after_modifier = i > 0
                    && MODIFIERS.contains(&prev)
                    && (cx.first_on_line[i - 1] || matches!(cx.text(i.wrapping_sub(2)), "{" | ","));
                let starts = cx.first_on_line[i] || after_modifier || matches!(prev, "{" | ",");
                match symbols[o].kind {
                    SymKind::Enum if starts && !cx.is(i + 1, ".") => {
                        let ends_line = cx.first_on_line.get(i + 1).copied().unwrap_or(true);
                        if ends_line || matches!(cx.text(i + 1), "," | "(" | "{" | "=" | "}" | ";") {
                            defined = Some(add(&mut symbols, i, SymKind::EnumMember, Some(o)));
                        }
                    }
                    SymKind::Struct | SymKind::Class | SymKind::Interface | SymKind::Trait if starts => {
                        let colon =
                            (cx.is(i + 1, ":") && !cx.is(i + 2, ":")) || (cx.is(i + 1, "?") && cx.is(i + 2, ":"));
                        let go_field = lang.id == "go" && (cx.is_name(i + 1) || cx.is(i + 1, "*") || cx.is(i + 1, "["));
                        if colon || go_field {
                            defined = Some(add(&mut symbols, i, SymKind::Field, Some(o)));
                        }
                    }
                    _ => {}
                }
            }
        }

        if let Some(d) = defined
            && symbols[d].kind.is_container()
        {
            if k.indent_scopes {
                indents.push((indent_of(t.line), d));
            } else {
                pending_container = Some(d);
            }
        }
        i += 1;
    }

    let last_line = cx.sig.last().map_or(1, |t| t.line);
    for c in braces.into_iter().flatten().chain(indents.into_iter().map(|(_, s)| s)) {
        symbols[c].end_line = last_line;
    }

    let mut problems: Vec<Problem> = lexed
        .errors
        .iter()
        .map(|e| Problem { line: e.line, col: e.col, severity: Severity::Error, message: e.message.clone() })
        .collect();
    if k.check_brackets {
        problems.extend(check_brackets(&cx));
    }
    if k.indent_scopes {
        problems.extend(check_indentation(src));
    }
    problems.sort_by_key(|p| (p.line, p.col));

    let mut members: Vec<String> = members.into_iter().collect();
    members.sort();
    Analysis { tokens: lexed.tokens, symbols, problems, members }
}

fn check_brackets(cx: &Ctx) -> Vec<Problem> {
    let mut out = Vec::new();
    let mut stack: Vec<(char, u32, u32)> = Vec::new();
    for t in &cx.sig {
        if t.kind != Tok::Punct {
            continue;
        }
        let Some(ch) = t.text(cx.src).chars().next() else {
            continue;
        };
        if let Some((open, _)) = cx.lang.brackets.iter().find(|(o, _)| *o == ch) {
            stack.push((*open, t.line, t.col));
        } else if let Some((open, close)) = cx.lang.brackets.iter().find(|(_, c)| *c == ch) {
            match stack.last() {
                Some((o, _, _)) if o == open => {
                    stack.pop();
                }
                Some(&(o, l, c)) => {
                    if let Some(pos) = stack.iter().rposition(|(x, _, _)| x == open) {
                        for (uo, ul, uc) in stack.drain(pos + 1..) {
                            out.push(Problem {
                                line: ul,
                                col: uc,
                                severity: Severity::Error,
                                message: format!("`{uo}` is never closed"),
                            });
                        }
                        stack.pop();
                    } else {
                        out.push(Problem {
                            line: t.line,
                            col: t.col,
                            severity: Severity::Error,
                            message: format!("`{close}` doesn't match `{o}` opened on line {l}, column {c}"),
                        });
                    }
                }
                None => out.push(Problem {
                    line: t.line,
                    col: t.col,
                    severity: Severity::Error,
                    message: format!("unexpected `{close}`: nothing to close here"),
                }),
            }
        }
    }
    for (o, l, c) in stack {
        out.push(Problem { line: l, col: c, severity: Severity::Error, message: format!("`{o}` is never closed") });
    }
    out
}

fn check_indentation(src: &str) -> Vec<Problem> {
    let (mut tabs, mut spaces) = (None, None);
    for (n, line) in src.lines().enumerate() {
        let lead: String = line.chars().take_while(|c| *c == ' ' || *c == '\t').collect();
        if lead.is_empty() || line.trim().is_empty() {
            continue;
        }
        if lead.contains('\t') && lead.contains(' ') {
            return vec![Problem {
                line: n as u32 + 1,
                col: 1,
                severity: Severity::Warning,
                message: "indentation mixes tabs and spaces on this line".into(),
            }];
        }
        if lead.contains('\t') {
            tabs.get_or_insert(n);
        } else {
            spaces.get_or_insert(n);
        }
        if let (Some(_), Some(_)) = (tabs, spaces) {
            return vec![Problem {
                line: n as u32 + 1,
                col: 1,
                severity: Severity::Warning,
                message: "this file indents some lines with tabs and others with spaces".into(),
            }];
        }
    }
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lang::by_id;

    fn syms(id: &str, src: &str) -> Vec<(String, SymKind, u16)> {
        analyze(by_id(id).unwrap(), src).symbols.into_iter().map(|s| (s.name, s.kind, s.depth)).collect()
    }

    fn has(v: &[(String, SymKind, u16)], name: &str, kind: SymKind) -> bool {
        v.iter().any(|(n, k, _)| n == name && *k == kind)
    }

    #[test]
    fn rust_symbols() {
        let src = "/// A point\nstruct Point { x: f64, pub y: f64 }\nenum Color { Red, Green(u8) }\nimpl Point {\n    fn len(&self) -> f64 { let d = 1.0; d }\n}\nconst MAX: u32 = 3;\nfn main() {}\n";
        let s = syms("rust", src);
        assert!(has(&s, "Point", SymKind::Struct));
        assert!(has(&s, "x", SymKind::Field) && has(&s, "y", SymKind::Field));
        assert!(has(&s, "Red", SymKind::EnumMember) && has(&s, "Green", SymKind::EnumMember));
        assert!(has(&s, "len", SymKind::Method));
        assert!(has(&s, "MAX", SymKind::Constant) && has(&s, "main", SymKind::Function));
        assert!(has(&s, "d", SymKind::Variable));
        let a = analyze(by_id("rust").unwrap(), src);
        assert_eq!(a.symbols.iter().find(|x| x.name == "Point").unwrap().doc, "/// A point");
        assert!(a.problems.is_empty(), "{:?}", a.problems);
    }

    #[test]
    fn python_symbols_and_scopes() {
        let src = "import os\nLIMIT = 10\nclass Dog(Animal):\n    def __init__(self):\n        self.name = 'x'\n    def bark(self):\n        loud = True\n\ndef main():\n    pass\n";
        let s = syms("python", src);
        assert!(has(&s, "LIMIT", SymKind::Constant));
        assert!(has(&s, "Dog", SymKind::Class));
        assert!(s.iter().any(|(n, k, d)| n == "bark" && *k == SymKind::Method && *d == 1));
        assert!(has(&s, "name", SymKind::Field));
        assert!(s.iter().any(|(n, _, d)| n == "main" && *d == 0));
    }

    #[test]
    fn c_family_symbols() {
        let s = syms(
            "cpp",
            "struct Fwd;\nclass Shape {\npublic:\n  virtual double area() const { return 0; }\n};\nint add(int a, int b) {\n  int sum = a + b;\n  return sum;\n}\n",
        );
        assert!(!has(&s, "Fwd", SymKind::Struct), "forward declarations are not definitions");
        assert!(has(&s, "Shape", SymKind::Class));
        assert!(has(&s, "area", SymKind::Method));
        assert!(has(&s, "add", SymKind::Function));
        assert!(has(&s, "sum", SymKind::Variable));
        let s = syms(
            "java",
            "public class App {\n  private int count = 0;\n  public static void main(String[] args) {\n    if (x) { run(); }\n  }\n}\n",
        );
        assert!(
            has(&s, "App", SymKind::Class) && has(&s, "main", SymKind::Method) && has(&s, "count", SymKind::Variable)
        );
        assert!(!has(&s, "run", SymKind::Function));
        let s = syms(
            "go",
            "type Server struct {\n\tAddr string\n}\nfunc (s *Server) Start() error { return nil }\nfunc main() {}\n",
        );
        assert!(
            has(&s, "Server", SymKind::Struct) && has(&s, "Addr", SymKind::Field) && has(&s, "Start", SymKind::Method)
        );
    }

    #[test]
    fn javascript_symbols() {
        let s = syms(
            "typescript",
            "export class Api {\n  get(url: string) {\n    return fetch(url);\n  }\n}\nconst add = (a, b) => a + b;\nfunction main() {}\ninterface Props { title?: string }\n",
        );
        assert!(has(&s, "Api", SymKind::Class) && has(&s, "get", SymKind::Method));
        assert!(has(&s, "add", SymKind::Function) && has(&s, "main", SymKind::Function));
        assert!(has(&s, "Props", SymKind::Interface) && has(&s, "title", SymKind::Field));
        assert!(!has(&s, "fetch", SymKind::Function));
    }

    #[test]
    fn bracket_errors() {
        let a = analyze(by_id("rust").unwrap(), "fn main() {\n    let v = vec![1, 2;\n}\n");
        assert!(
            a.problems.iter().any(|p| p.message.contains("`[` is never closed") && p.line == 2),
            "{:?}",
            a.problems
        );
        let a = analyze(by_id("javascript").unwrap(), "f(a));");
        assert!(a.problems.iter().any(|p| p.message.contains("unexpected `)`")));
        let a = analyze(by_id("python").unwrap(), "if x:\n\tpass\nif y:\n    pass\n");
        assert!(a.problems.iter().any(|p| p.severity == Severity::Warning));
    }

    #[test]
    fn member_names_are_collected() {
        let a = analyze(by_id("rust").unwrap(), "fn f() { v.push(1); std::mem::swap(a, b); p->x; }");
        assert!(a.members.contains(&"push".to_string()));
        assert!(a.members.contains(&"swap".to_string()));
    }
}
