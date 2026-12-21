//! Statement-level refactorings (extract variable, inline variable, extract method, safe delete) and the edit and
//! document types the member and delegation refactorings share.

use super::syntax::{Family, MethodCtx, family};
use crate::lang::analyze::{Analysis, Symbol, analyze};
use crate::lang::lexer::{Tok, Token};
use crate::lang::{Language, SymKind};
use serde::Serialize;

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Edit {
    pub start: usize,
    pub end: usize,
    pub text: String,
}

#[derive(Clone, Debug, Serialize, Default)]
pub struct Refactoring {
    pub edits: Vec<Edit>,
    pub cursor: Option<usize>,
    pub warnings: Vec<String>,
}

pub fn apply(text: &str, edits: &[Edit]) -> String {
    let mut sorted = edits.to_vec();
    sorted.sort_by(|a, b| b.start.cmp(&a.start).then(b.end.cmp(&a.end)));
    let mut out = text.to_string();
    for e in sorted {
        out.replace_range(e.start..e.end, &e.text);
    }
    out
}

pub struct Doc<'a> {
    pub text: &'a str,
    pub fam: Family,
    pub a: Analysis,
    pub starts: Vec<usize>,
}

impl<'a> Doc<'a> {
    pub fn new(lang: &'a Language, text: &'a str) -> Doc<'a> {
        let mut starts = vec![0];
        for (i, b) in text.bytes().enumerate() {
            if b == b'\n' {
                starts.push(i + 1);
            }
        }
        Doc { text, fam: family(&lang.id), a: analyze(lang, text), starts }
    }

    pub fn line_of(&self, pos: usize) -> usize {
        self.starts.partition_point(|&s| s <= pos)
    }

    pub fn line_start(&self, line: usize) -> usize {
        self.starts[(line.max(1) - 1).min(self.starts.len() - 1)]
    }

    pub fn line_end(&self, line: usize) -> usize {
        self.starts.get(line).map_or(self.text.len(), |s| s - 1)
    }

    pub fn indent_of(&self, line: usize) -> String {
        let s = self.line_start(line);
        self.text[s..self.line_end(line)].chars().take_while(|c| *c == ' ' || *c == '\t').collect()
    }

    pub fn sig(&self) -> Vec<&Token> {
        self.a.tokens.iter().filter(|t| t.is_significant()).collect()
    }

    pub fn tok(&self, t: &Token) -> &'a str {
        t.text(self.text)
    }

    pub fn statement_start_line(&self, line: usize) -> usize {
        if self.fam.indent_blocks() || !self.fam.semicolons() {
            let parens = self.paren_depths();
            let mut l = line;
            while l > 1 && parens.get(l).is_some_and(|d| *d > 0) {
                l -= 1;
            }
            return l;
        }
        let mut l = line;
        loop {
            if l <= 1 {
                return 1;
            }
            let prev_end = self.line_end(l - 1);
            let prev = self.text[self.line_start(l - 1)..prev_end].trim_end();
            let prev_code = prev.trim();
            if prev_code.is_empty()
                || prev_code.ends_with(';')
                || prev_code.ends_with('{')
                || prev_code.ends_with('}')
                || prev_code.starts_with("//")
                || prev_code.ends_with(':') && !prev_code.ends_with("::")
            {
                return l;
            }
            l -= 1;
        }
    }

    fn paren_depths(&self) -> Vec<i32> {
        let mut depth = vec![0i32; self.starts.len() + 2];
        let mut d = 0i32;
        let mut line = 1usize;
        for t in &self.a.tokens {
            while line < t.line as usize {
                line += 1;
                if line < depth.len() {
                    depth[line] = d;
                }
            }
            if t.kind == Tok::Punct {
                match self.tok(t) {
                    "(" | "[" => d += 1,
                    ")" | "]" => d = (d - 1).max(0),
                    _ => {}
                }
            }
        }
        depth
    }

    pub fn enclosing(&self, line: usize, kinds: &[SymKind]) -> Option<(usize, &Symbol)> {
        self.a
            .symbols
            .iter()
            .enumerate()
            .filter(|(_, s)| kinds.contains(&s.kind) && (s.line as usize) <= line && (s.end_line as usize) >= line)
            .max_by_key(|(_, s)| s.line)
    }
}

const FUNCS: &[SymKind] = &[SymKind::Function, SymKind::Method];

fn is_name(t: &Token) -> bool {
    matches!(t.kind, Tok::Ident | Tok::Type)
}

pub fn extract_variable(
    lang: &Language,
    text: &str,
    start: usize,
    end: usize,
    name: &str,
    all: bool,
) -> Result<Refactoring, String> {
    let d = Doc::new(lang, text);
    if !crate::lang::index::is_valid_identifier(lang, name.trim_start_matches('$')) {
        return Err(format!("`{name}` is not a valid name"));
    }
    let raw = &text[start.min(text.len())..end.min(text.len())];
    let lead = raw.len() - raw.trim_start().len();
    let (start, end) = (start + lead, start + lead + raw.trim().len());
    if start >= end {
        return Err("select an expression first".into());
    }
    let sig = d.sig();
    let inside: Vec<&Token> = sig.iter().copied().filter(|t| t.start >= start && t.end <= end).collect();
    if inside.is_empty() || inside[0].start != start || inside.last().expect("nonempty").end != end {
        return Err("the selection must cover whole tokens".into());
    }
    let mut depth = 0i32;
    for t in &inside {
        match d.tok(t) {
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" => {
                depth -= 1;
                if depth < 0 {
                    return Err("the selection is not a complete expression".into());
                }
            }
            ";" if depth == 0 => return Err("select an expression, not a statement".into()),
            _ => {}
        }
    }
    if depth != 0 {
        return Err("the selection is not a complete expression".into());
    }
    let expr = &text[start..end];
    let line = d.line_of(start);
    let sl = d.statement_start_line(line);
    let insert_at = d.line_start(sl);
    let indent = d.indent_of(sl);
    let var = if d.fam == Family::Php { format!("${}", name.trim_start_matches('$')) } else { name.to_string() };
    let decl = d.fam.declare(name, expr);
    let mut edits = vec![Edit { start: insert_at, end: insert_at, text: format!("{indent}{decl}\n") }];
    let mut count = 0;
    if all {
        let scope_end = d.enclosing(line, FUNCS).map_or(text.len(), |(_, s)| d.line_end(s.end_line as usize));
        let pattern: Vec<&str> = inside.iter().map(|t| d.tok(t)).collect();
        let mut i = 0;
        while i < sig.len() {
            if sig[i].start < insert_at || sig[i].start > scope_end {
                i += 1;
                continue;
            }
            if i + pattern.len() <= sig.len() && (0..pattern.len()).all(|k| d.tok(sig[i + k]) == pattern[k]) {
                let s = sig[i].start;
                let e = sig[i + pattern.len() - 1].end;
                let before_is_member = i > 0 && d.tok(sig[i - 1]) == ".";
                if !before_is_member {
                    edits.push(Edit { start: s, end: e, text: var.clone() });
                    count += 1;
                }
                i += pattern.len();
                continue;
            }
            i += 1;
        }
    } else {
        edits.push(Edit { start, end, text: var.clone() });
        count = 1;
    }
    let mut r =
        Refactoring { cursor: Some(insert_at + indent.len() + decl.find(name).unwrap_or(0)), ..Default::default() };
    if count > 1 {
        r.warnings.push(format!("replaced {count} occurrences"));
    }
    r.edits = edits;
    Ok(r)
}

fn statement_end(d: &Doc, from_idx: usize, sig: &[&Token]) -> usize {
    let mut depth = 0i32;
    for (k, t) in sig.iter().enumerate().skip(from_idx) {
        match d.tok(t) {
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" => {
                if depth == 0 {
                    return sig[k - 1].end;
                }
                depth -= 1;
            }
            ";" if depth == 0 && d.fam.semicolons() => return t.end,
            _ => {}
        }
        if depth == 0
            && !d.fam.semicolons()
            && sig.get(k + 1).is_some_and(|n| n.line != t.line)
            && !matches!(d.tok(t), "+" | "-" | "*" | "/" | "," | "." | "&" | "|" | "\\" | "=")
        {
            return t.end;
        }
    }
    sig.last().map_or(0, |t| t.end)
}

pub fn inline_variable(lang: &Language, text: &str, offset: usize) -> Result<Refactoring, String> {
    let d = Doc::new(lang, text);
    let sig = d.sig();
    let at = sig
        .iter()
        .position(|t| is_name(t) && t.start <= offset && offset <= t.end)
        .ok_or("put the cursor on a variable")?;
    let name = d.tok(sig[at]).to_string();
    let kws = d.fam.var_keywords();
    let mut decl: Option<(usize, usize)> = None;
    for (i, t) in sig.iter().enumerate() {
        if t.start > sig[at].end && decl.is_some() {
            break;
        }
        if !is_name(t) || d.tok(t) != name {
            continue;
        }
        let prev = i.checked_sub(1).map(|p| d.tok(sig[p]));
        let prev2 = i.checked_sub(2).map(|p| d.tok(sig[p]));
        let keyword_decl =
            prev.is_some_and(|p| kws.contains(&p)) || prev == Some("mut") && prev2.is_some_and(|p| kws.contains(&p));
        let first_on_line = i == 0 || sig[i - 1].line != t.line;
        let mut j = i + 1;
        if sig.get(j).is_some_and(|x| d.tok(x) == ":") && !d.fam.indent_blocks() && d.fam != Family::Go {
            while j < sig.len() && d.tok(sig[j]) != "=" && sig[j].line == t.line {
                j += 1;
            }
        }
        let assign = match (sig.get(j), sig.get(j + 1)) {
            (Some(a), Some(b)) if d.tok(a) == ":" && d.tok(b) == "=" && d.fam == Family::Go => Some(j + 1),
            (Some(a), next) if d.tok(a) == "=" && next.is_none_or(|n| d.tok(n) != "=" || n.start != a.end) => Some(j),
            _ => None,
        };
        let plain_assign_decl = (kws.is_empty() || d.fam == Family::Go) && first_on_line;
        if let Some(eq) = assign
            && (keyword_decl || plain_assign_decl)
        {
            let stmt_start =
                if keyword_decl { sig[i - if prev == Some("mut") { 2 } else { 1 }].start } else { t.start };
            if t.start <= sig[at].end && sig.get(eq + 1).is_some() {
                decl = Some((i, stmt_start));
            }
        }
    }
    let (di, stmt_start) =
        decl.ok_or_else(|| format!("no declaration of `{name}` with a value was found before the cursor"))?;
    let eq = sig
        .iter()
        .skip(di + 1)
        .position(|t| d.tok(t) == "=")
        .map(|p| p + di + 1)
        .ok_or("the declaration has no value")?;
    let expr_start = sig[eq + 1].start;
    let stmt_end = statement_end(&d, eq + 1, &sig);
    let expr_end = if d.fam.semicolons() && text[..stmt_end].ends_with(';') { stmt_end - 1 } else { stmt_end };
    let expr = text[expr_start..expr_end].trim().to_string();
    let decl_line = d.line_of(stmt_start);
    let scope_end = d.enclosing(decl_line, FUNCS).map_or(text.len(), |(_, s)| d.line_end(s.end_line as usize));
    let top_level_op = {
        let mut depth = 0;
        let mut found = false;
        for t in sig.iter().filter(|t| t.start >= expr_start && t.end <= expr_end) {
            match d.tok(t) {
                "(" | "[" | "{" => depth += 1,
                ")" | "]" | "}" => depth -= 1,
                "+" | "-" | "*" | "/" | "%" | "<" | ">" | "&" | "|" | "?" | "=" | "!" | "^" if depth == 0 => {
                    found = true
                }
                _ => {}
            }
            if depth == 0
                && t.kind == Tok::Keyword
                && matches!(d.tok(t), "and" | "or" | "not" | "if" | "else" | "as" | "in" | "is")
            {
                found = true;
            }
        }
        found
    };
    let replacement = if top_level_op { format!("({expr})") } else { expr.clone() };
    let mut edits = Vec::new();
    for (i, t) in sig.iter().enumerate() {
        if t.start < stmt_end || t.start > scope_end || !is_name(t) || d.tok(t) != name {
            continue;
        }
        if i > 0 && (d.tok(sig[i - 1]) == "." || d.tok(sig[i - 1]) == "->") {
            continue;
        }
        let prev = i.checked_sub(1).map(|p| d.tok(sig[p]));
        if prev.is_some_and(|p| d.fam.var_keywords().contains(&p)) {
            break;
        }
        if let Some(n) = sig.get(i + 1) {
            let nt = d.tok(n);
            let after = sig.get(i + 2).map(|x| (d.tok(x), x.start == n.end));
            let compound = matches!(nt, "+" | "-" | "*" | "/" | "%" | "|" | "&" | "^")
                && after.is_some_and(|(a, adj)| a == "=" && adj);
            let simple = nt == "=" && !after.is_some_and(|(a, adj)| a == "=" && adj);
            let incr = matches!(nt, "+" | "-") && after.is_some_and(|(a, adj)| a == nt && adj);
            if simple || compound || incr {
                return Err(format!("`{name}` is assigned again at line {}; it cannot be inlined", t.line));
            }
        }
        let before = i.checked_sub(1).map(|p| sig[p]);
        let lone_prev = match before {
            None => true,
            Some(b) => {
                let bt = d.tok(b);
                let glued_op = i >= 2 && sig[i - 2].end == b.start && sig[i - 2].kind == Tok::Punct;
                matches!(bt, "return" | "(" | "," | "[" | "{") || bt == "=" && !glued_op || b.line != t.line
            }
        };
        let lone_next = match sig.get(i + 1) {
            None => true,
            Some(n) => matches!(d.tok(n), ";" | ")" | "," | "]" | "}") || n.line != t.line,
        };
        let text_for = if lone_prev && lone_next { expr.clone() } else { replacement.clone() };
        edits.push(Edit { start: t.start, end: t.end, text: text_for });
    }
    let dl = d.line_of(stmt_start);
    let el = d.line_of(stmt_end.saturating_sub(1).max(stmt_start));
    let whole_lines =
        text[d.line_start(dl)..stmt_start].trim().is_empty() && text[stmt_end..d.line_end(el)].trim().is_empty();
    if whole_lines {
        let end = (d.line_end(el) + 1).min(text.len());
        edits.push(Edit { start: d.line_start(dl), end, text: String::new() });
    } else {
        edits.push(Edit { start: stmt_start, end: stmt_end, text: String::new() });
    }
    let n = edits.len() - 1;
    Ok(Refactoring {
        edits,
        cursor: None,
        warnings: if n == 0 {
            vec![format!("`{name}` is never used; the declaration was removed")]
        } else {
            vec![format!("inlined {n} usage(s)")]
        },
    })
}

pub fn extract_method(
    lang: &Language,
    text: &str,
    start: usize,
    end: usize,
    name: &str,
) -> Result<Refactoring, String> {
    let d = Doc::new(lang, text);
    if !crate::lang::index::is_valid_identifier(lang, name) {
        return Err(format!("`{name}` is not a valid name"));
    }
    let first = d.line_of(start);
    let last = d.line_of(end.saturating_sub(1).max(start));
    let sel_start = d.line_start(first);
    let sel_end = d.line_end(last);
    let body_text = &text[sel_start..sel_end];
    if body_text.trim().is_empty() {
        return Err("select the statements to extract".into());
    }
    let sig = d.sig();
    let inside: Vec<&Token> = sig.iter().copied().filter(|t| t.start >= sel_start && t.end <= sel_end).collect();
    let mut depth = 0i32;
    for t in &inside {
        match d.tok(t) {
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" => depth -= 1,
            _ => {}
        }
        if depth < 0 {
            return Err("the selection must contain complete statements".into());
        }
    }
    if depth != 0 {
        return Err("the selection must contain complete statements".into());
    }
    if inside.iter().any(|t| matches!(d.tok(t), "return" | "break" | "continue" | "yield" | "goto")) {
        return Err("the selection contains return/break/continue; extract a smaller block".into());
    }
    let (_, func) = d.enclosing(first, FUNCS).ok_or("the selection must be inside a function")?;
    let func_line = func.line as usize;
    let func_end = func.end_line as usize;
    if last > func_end || first <= func_line {
        return Err("the selection must be inside a single function body".into());
    }
    let method =
        d.a.symbols
            .get(func.container.unwrap_or(usize::MAX))
            .is_some_and(|c| c.kind.is_type_like() || c.kind == SymKind::Module)
            || func.kind == SymKind::Method;
    let self_word = match d.fam {
        Family::Python | Family::Rust | Family::Ruby => "self",
        Family::Php => "$this",
        _ => "this",
    };
    let uses_self = inside.iter().any(|t| d.tok(t) == self_word || d.tok(t) == "self");
    let mutates_self = inside.windows(4).any(|w| d.tok(w[0]) == "self" && d.tok(w[1]) == "." && d.tok(w[3]) == "=");
    let mctx = method.then_some(MethodCtx { uses_self, mutates_self });

    let fn_tokens: Vec<&Token> =
        sig.iter().copied().filter(|t| t.line as usize >= func_line && t.line as usize <= func_end).collect();
    let params_decl = parameter_names(&d, &fn_tokens);
    let mut locals: Vec<(String, String, usize)> =
        params_decl.iter().map(|(n, ty)| (n.clone(), ty.clone(), func_line)).collect();
    for (k, t) in fn_tokens.iter().enumerate() {
        let line = t.line as usize;
        if line >= first || !is_name(t) {
            continue;
        }
        if let Some(ty) = declared_here(&d, &fn_tokens, k) {
            locals.push((d.tok(t).to_string(), ty, line));
        }
    }
    let mut params: Vec<(String, String)> = Vec::new();
    for (k, t) in inside.iter().enumerate() {
        if !is_name(t) || k > 0 && matches!(d.tok(inside[k - 1]), "." | "->") {
            continue;
        }
        let n = d.tok(t);
        if let Some((_, ty, _)) = locals.iter().rev().find(|(x, _, _)| x == n)
            && !params.iter().any(|(p, _)| p == n)
        {
            let declared_inside = inside
                .iter()
                .enumerate()
                .any(|(j, x)| j < k && is_name(x) && d.tok(x) == n && declared_here(&d, &inside, j).is_some());
            if !declared_inside {
                params.push((n.to_string(), ty.clone()));
            }
        }
    }
    let after: Vec<&Token> = fn_tokens.iter().copied().filter(|t| t.line as usize > last).collect();
    let mut outputs: Vec<(String, String)> = Vec::new();
    let mut declared_outputs = true;
    for (k, t) in inside.iter().enumerate() {
        if !is_name(t) {
            continue;
        }
        let n = d.tok(t);
        let compound =
            inside.get(k + 1).is_some_and(|x| matches!(d.tok(x), "+" | "-" | "*" | "/" | "%" | "|" | "&" | "^"))
                && inside.get(k + 2).is_some_and(|x| d.tok(x) == "=" && x.start == inside[k + 1].end);
        let assigned = compound
            || declared_here(&d, &inside, k).is_some()
            || inside.get(k + 1).is_some_and(|x| d.tok(x) == "=") && inside.get(k + 2).is_none_or(|x| d.tok(x) != "=");
        if assigned && after.iter().any(|a| is_name(a) && d.tok(a) == n) && !outputs.iter().any(|(o, _)| o == n) {
            let ty = declared_here(&d, &inside, k)
                .or_else(|| locals.iter().rev().find(|(x, _, _)| x == n).map(|(_, t, _)| t.clone()))
                .unwrap_or_default();
            if declared_here(&d, &inside, k).is_some() {
                declared_outputs = false;
            }
            outputs.push((n.to_string(), ty));
        }
    }
    let base_indent = d.indent_of(first);
    let body: String = body_text
        .lines()
        .map(|l| l.strip_prefix(base_indent.as_str()).unwrap_or(l.trim_start()).to_string())
        .collect::<Vec<_>>()
        .join("\n");
    let fn_indent = d.indent_of(func_line);
    let unit = if base_indent.starts_with('\t') {
        "\t".to_string()
    } else {
        " ".repeat(if matches!(d.fam, Family::Js | Family::Ts | Family::Ruby | Family::Dart) { 2 } else { 4 })
    };
    let out_names: Vec<String> = outputs.iter().map(|(n, _)| n.clone()).collect();
    let def = d.fam.function(name, &params, &body, &outputs, &fn_indent, &unit, mctx);
    let args: Vec<String> = params.iter().map(|(n, _)| n.clone()).collect();
    let call = d.fam.call(name, &args, &out_names, declared_outputs, mctx);
    let insert_after = d.line_end(func_end);
    let mut warnings = Vec::new();
    if def.contains("TYPE") {
        warnings.push("some parameter or return types could not be inferred; replace TYPE".into());
    }
    if outputs.len() > 1 && matches!(d.fam, Family::Java | Family::CSharp | Family::C | Family::Cpp) {
        warnings.push("several values flow out of the selection; review the generated return".into());
    }
    let edits = vec![
        Edit { start: sel_start, end: sel_end, text: format!("{base_indent}{call}") },
        Edit { start: insert_after, end: insert_after, text: format!("\n\n{def}") },
    ];
    Ok(Refactoring { edits, cursor: Some(sel_start + base_indent.len()), warnings })
}

fn declared_here(d: &Doc, toks: &[&Token], k: usize) -> Option<String> {
    let t = toks[k];
    let prev = k.checked_sub(1).map(|p| d.tok(toks[p]));
    let kws = d.fam.var_keywords();
    let next = toks.get(k + 1).map(|x| d.tok(x));
    let first_on_line = k == 0 || toks[k - 1].line != t.line;
    if prev.is_some_and(|p| kws.contains(&p) || p == "mut") {
        if next == Some(":") {
            let ty: Vec<&str> = toks[k + 2..]
                .iter()
                .take_while(|x| d.tok(x) != "=" && x.line == t.line && d.tok(x) != ";")
                .map(|x| d.tok(x))
                .collect();
            return Some(ty.join(""));
        }
        return Some(String::new());
    }
    if d.fam == Family::Go && next == Some(":") && toks.get(k + 2).is_some_and(|x| d.tok(x) == "=") {
        return Some(String::new());
    }
    if d.fam.types_first()
        && matches!(next, Some("=") | Some(";"))
        && k > 0
        && (is_name(toks[k - 1])
            || toks[k - 1].kind == Tok::Keyword
            || matches!(prev, Some(">") | Some("]") | Some("*")))
        && prev != Some("return")
    {
        let mut j = k;
        while j > 0 && toks[j - 1].line == t.line && !matches!(d.tok(toks[j - 1]), ";" | "{" | "(" | ",") {
            j -= 1;
        }
        let ty: Vec<&str> =
            toks[j..k].iter().map(|x| d.tok(x)).filter(|x| !matches!(*x, "final" | "const" | "static")).collect();
        return Some(ty.join(" ").replace(" <", "<").replace("< ", "<").replace(" >", ">"));
    }
    if (d.fam.indent_blocks()
        || matches!(d.fam, Family::Ruby | Family::Julia | Family::R | Family::Elixir | Family::Other))
        && first_on_line
        && next == Some("=")
        && toks.get(k + 2).is_none_or(|x| d.tok(x) != "=")
    {
        return Some(String::new());
    }
    None
}

fn parameter_names(d: &Doc, fn_tokens: &[&Token]) -> Vec<(String, String)> {
    let Some(open) = fn_tokens.iter().position(|t| d.tok(t) == "(") else { return Vec::new() };
    let mut depth = 0;
    let mut close = open;
    for (i, t) in fn_tokens.iter().enumerate().skip(open) {
        match d.tok(t) {
            "(" | "<" | "[" => depth += 1,
            ")" | ">" | "]" => {
                depth -= 1;
                if depth == 0 {
                    close = i;
                    break;
                }
            }
            _ => {}
        }
    }
    let inner = &fn_tokens[open + 1..close];
    let mut out = Vec::new();
    let mut part: Vec<&Token> = Vec::new();
    let mut depth = 0;
    let mut flush = |part: &mut Vec<&Token>| {
        let names: Vec<&&Token> = part.iter().filter(|t| is_name(t) || d.tok(t) == "self").collect();
        if names.is_empty() {
            part.clear();
            return;
        }
        let colon = part.iter().position(|t| d.tok(t) == ":");
        let (n, ty) = match (colon, d.fam.types_first()) {
            (Some(c), _) => {
                let name_tok = part[..c].iter().rev().find(|t| is_name(t) || d.tok(t) == "self");
                let ty: Vec<&str> = part[c + 1..].iter().take_while(|t| d.tok(t) != "=").map(|t| d.tok(t)).collect();
                (name_tok.map(|t| d.tok(t)).unwrap_or(""), ty.join(""))
            }
            (None, true) => {
                let eq = part.iter().position(|t| d.tok(t) == "=").unwrap_or(part.len());
                let name_tok = part[..eq].iter().rev().find(|t| is_name(t));
                let ty: Vec<&str> = part[..eq.saturating_sub(1)].iter().map(|t| d.tok(t)).collect();
                (name_tok.map(|t| d.tok(t)).unwrap_or(""), ty.join(" "))
            }
            (None, false) if d.fam == Family::Go => {
                let n = d.tok(names[0]);
                let ty: Vec<&str> = part.iter().skip(1).map(|t| d.tok(t)).collect();
                (n, ty.join(""))
            }
            (None, false) => (d.tok(names[0]), String::new()),
        };
        if !n.is_empty() && n != "self" && n != "this" {
            out.push((n.trim_start_matches('$').to_string(), ty));
        }
        part.clear();
    };
    for t in inner {
        match d.tok(t) {
            "(" | "<" | "[" | "{" => depth += 1,
            ")" | ">" | "]" | "}" => depth -= 1,
            "," if depth == 0 => {
                flush(&mut part);
                continue;
            }
            _ => {}
        }
        part.push(t);
    }
    flush(&mut part);
    out
}

pub fn safe_delete_plan(lang: &Language, text: &str, offset: usize) -> Result<(String, usize, usize), String> {
    let d = Doc::new(lang, text);
    let line = d.line_of(offset);
    let sym =
        d.a.symbols
            .iter()
            .filter(|s| {
                s.line as usize == line
                    || (s.line as usize) <= line && (s.end_line as usize) >= line && s.kind.is_container()
            })
            .max_by_key(|s| s.line)
            .ok_or("put the cursor on a declaration")?;
    let mut first = sym.line as usize;
    while first > 1 {
        let prev = d.text[d.line_start(first - 1)..d.line_end(first - 1)].trim();
        let is_doc = lang.line_comments.iter().any(|c| prev.starts_with(c.as_str()))
            || prev.starts_with('@')
            || prev.starts_with("#[")
            || prev.starts_with('*')
            || prev.starts_with("/**")
            || prev.starts_with("///");
        if !is_doc {
            break;
        }
        first -= 1;
    }
    let last = sym.end_line.max(sym.line) as usize;
    let start = d.line_start(first);
    let mut end = (d.line_end(last) + 1).min(text.len());
    if first > 1
        && d.text[d.line_start(first - 1)..d.line_end(first - 1)].trim().is_empty()
        && end < text.len()
        && d.text[end..d.line_end(d.line_of(end))].trim().is_empty()
    {
        end = (d.line_end(d.line_of(end)) + 1).min(text.len());
    }
    Ok((sym.name.clone(), start, end))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lang(id: &str) -> &'static Language {
        crate::lang::by_id(id).unwrap()
    }

    #[test]
    fn extract_and_inline_variable() {
        let src = "fn main() {\n    let a = 2;\n    println!(\"{}\", a * 3 + 1);\n    let b = a * 3 + 7;\n}\n";
        let s = src.find("a * 3").unwrap();
        let r = extract_variable(lang("rust"), src, s, s + 5, "tripled", true).unwrap();
        let out = apply(src, &r.edits);
        assert!(
            out.contains("    let tripled = a * 3;\n    println!(\"{}\", tripled + 1);\n    let b = tripled + 7;"),
            "{out}"
        );
        let py = "def f(x):\n    y = x + 1\n    return y * y\n";
        let r = inline_variable(lang("python"), py, py.find("y *").unwrap()).unwrap();
        assert_eq!(apply(py, &r.edits), "def f(x):\n    return (x + 1) * (x + 1)\n");
        let js = "function f() {\n  let n = compute();\n  n = 3;\n  return n;\n}\n";
        assert!(inline_variable(lang("javascript"), js, js.find("n;").unwrap()).is_err());
        let ts = "function f() {\n  const total: number = a.b(c);\n  use(total, total.x);\n}\n";
        let r = inline_variable(lang("typescript"), ts, ts.find("total,").unwrap()).unwrap();
        assert_eq!(apply(ts, &r.edits), "function f() {\n  use(a.b(c), a.b(c).x);\n}\n");
        let ret = "function g(a) {\n  const x = a * 2 + 1;\n  return x;\n}\n";
        let r = inline_variable(lang("javascript"), ret, ret.find("x;").unwrap()).unwrap();
        assert_eq!(apply(ret, &r.edits), "function g(a) {\n  return a * 2 + 1;\n}\n");
    }

    #[test]
    fn extract_method_python_and_rust() {
        let py = "def run(items, factor):\n    total = 0\n    for it in items:\n        total += it * factor\n    print(total)\n";
        let s = py.find("    for").unwrap();
        let e = py.find("    print").unwrap();
        let r = extract_method(lang("python"), py, s, e, "accumulate").unwrap();
        let out = apply(py, &r.edits);
        assert!(out.contains("    total = accumulate(items, total, factor)\n    print(total)"), "{out}");
        assert!(
            out.contains("def accumulate(") && out.contains("        total += it * factor\n    return total"),
            "{out}"
        );
        let rs = "fn area(w: f64, h: f64) -> f64 {\n    let base = w * h;\n    let extra: f64 = base / 2.0;\n    base + extra\n}\n";
        let s = rs.find("    let extra").unwrap();
        let e = rs.find("    base + extra").unwrap();
        let r = extract_method(lang("rust"), rs, s, e, "half").unwrap();
        let out = apply(rs, &r.edits);
        assert!(out.contains("    let extra = half(base);"), "{out}");
        assert!(
            out.contains("fn half(base: TYPE) -> f64 {\n    let extra: f64 = base / 2.0;\n    extra\n}")
                || out.contains("fn half(base: f64)"),
            "{out}"
        );
    }

    #[test]
    fn safe_delete_range() {
        let src = "fn keep() {}\n\n/// docs\nfn unused() {\n    1;\n}\n\nfn other() {}\n";
        let (name, s, e) = safe_delete_plan(lang("rust"), src, src.find("unused").unwrap()).unwrap();
        assert_eq!(name, "unused");
        let out = apply(src, &[Edit { start: s, end: e, text: String::new() }]);
        assert_eq!(out, "fn keep() {}\n\nfn other() {}\n");
    }
}
