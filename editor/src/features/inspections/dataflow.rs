//! Data-flow inspections: values that may be null where they are used, stores that are never read and conditions
//! that are always true or false.

use super::{Ctx, Finding, function_ranges};
use crate::features::syntax::Family;
use crate::lang::analyze::Analysis;
use crate::lang::lexer::Tok;

struct Flow<'a, 'b> {
    c: &'b Ctx<'a>,
    open: Vec<char>,
    indent: Vec<u32>,
}

impl Flow<'_, '_> {
    fn t(&self, i: usize) -> &str {
        self.c.t(i)
    }

    fn line_indent(&self, i: usize) -> u32 {
        self.indent[i]
    }

    fn stmt_start(&self, i: usize, lo: usize) -> bool {
        i == lo || self.c.first_on_line(i) || matches!(self.t(i - 1), ";" | "{" | "}")
    }

    fn in_block(&self, i: usize) -> bool {
        matches!(self.open[i], '{' | ' ')
    }

    fn assign_at(&self, i: usize, lo: usize, hi: usize) -> Option<usize> {
        if !self.c.is_name(i) || i + 2 >= hi || self.t(i + 1) != "=" || self.t(i + 2) == "=" || !self.in_block(i) {
            return None;
        }
        if i > lo && matches!(self.t(i - 1), "." | "->" | "::" | "," | "*" | "&" | "[") {
            return None;
        }
        if self.stmt_start(i, lo) {
            return Some(i);
        }
        let decl = matches!(self.t(i - 1), "let" | "var" | "const" | "val" | "auto" | "mut")
            || self.c.sig[i - 1].kind == Tok::Type;
        (decl
            && i > lo
            && (self.stmt_start(i - 1, lo)
                || i >= lo + 2 && matches!(self.t(i - 2), "let" | "const") && self.stmt_start(i - 2, lo)))
        .then_some(i)
    }

    fn stmt_end(&self, from: usize, hi: usize) -> usize {
        let d = self.c.depth[from];
        let line = self.c.sig[from].line;
        let mut j = from;
        while j + 1 < hi {
            let n = j + 1;
            if self.c.depth[n] < d
                || self.c.depth[n] == d
                    && (self.t(n) == ";"
                        || self.c.sig[n].line != line
                            && !matches!(
                                self.t(j),
                                "," | "("
                                    | "["
                                    | "{"
                                    | "+"
                                    | "-"
                                    | "*"
                                    | "/"
                                    | "="
                                    | "\\"
                                    | "&&"
                                    | "||"
                                    | "and"
                                    | "or"
                                    | "."
                            ))
            {
                break;
            }
            j = n;
        }
        j
    }

    fn same_block(&self, a: usize, b: usize) -> bool {
        if self.c.depth[a] != self.c.depth[b] || self.open[a] != self.open[b] {
            return false;
        }
        if self.c.fam == Family::Python {
            let ia = self.line_indent(a);
            return self.line_indent(b) == ia
                && (a..=b).all(|k| !self.c.first_on_line(k) || self.line_indent(k) >= ia)
                && !(a..b).any(|k| matches!(self.t(k), "return" | "break" | "continue" | "raise" | "yield"));
        }
        let d = self.c.depth[a];
        (a..=b).all(|k| self.c.depth[k] >= d)
            && !(a..b).any(|k| {
                self.c.depth[k] == d
                    && matches!(
                        self.t(k),
                        "case"
                            | "default"
                            | "else"
                            | "catch"
                            | "finally"
                            | "return"
                            | "break"
                            | "continue"
                            | "throw"
                            | "yield"
                    )
            })
    }
}

fn nullable_source(c: &Ctx, i: usize, fam: Family) -> Option<&'static str> {
    let w = c.t(i);
    let prev = if i > 0 { c.t(i - 1) } else { "" };
    let recv = if i > 1 { c.t(i - 2) } else { "" };
    if c.t(i + 1) != "(" {
        return None;
    }
    match fam {
        Family::Python => match (recv, prev, w) {
            ("re", ".", "match" | "search" | "fullmatch") => Some("re.match/search returns None when nothing matches"),
            (_, ".", "match" | "search" | "fullmatch")
                if recv.ends_with("_re") || recv.ends_with("pattern") || recv.ends_with("regex") || recv == "pat" =>
            {
                Some("a regex match returns None when nothing matches")
            }
            ("os", ".", "getenv") | ("environ", ".", "get") => Some("the variable may be unset"),
            ("shutil", ".", "which") => Some("shutil.which returns None when the program is not found"),
            _ => None,
        },
        Family::Js | Family::Ts => match (prev, w) {
            (".", "querySelector" | "getElementById" | "closest") => Some("returns null when nothing matches"),
            (".", "find" | "findLast") => Some("returns undefined when no element matches"),
            (".", "exec")
                if recv.ends_with("re")
                    || recv.ends_with("RE")
                    || recv.ends_with("Regex")
                    || recv.ends_with("regex")
                    || recv.ends_with("pattern") =>
            {
                Some("returns null when nothing matches")
            }
            (".", "getItem") if recv == "localStorage" || recv == "sessionStorage" => {
                Some("returns null when the key is missing")
            }
            (".", "getAttribute") => Some("returns null when the attribute is missing"),
            _ => None,
        },
        Family::CSharp => matches!(w, "FirstOrDefault" | "SingleOrDefault" | "LastOrDefault" | "ElementAtOrDefault")
            .then_some("returns null (default) when nothing matches"),
        Family::Java => match (recv, prev, w) {
            ("System", ".", "getenv" | "getProperty") => Some("returns null when it is not set"),
            _ => None,
        },
        _ => None,
    }
}

fn close_paren(c: &Ctx, open: usize, hi: usize) -> Option<usize> {
    let d = c.depth[open];
    (open + 1..hi).find(|&k| c.depth[k] == d && c.t(k) == ")")
}

fn is_deref(c: &Ctx, k: usize, fam: Family) -> bool {
    match c.t(k) {
        "." => !(fam == Family::Python && c.t(k + 1).chars().next().is_some_and(|ch| ch.is_ascii_digit())),
        "[" => true,
        "->" => fam == Family::Php,
        _ => false,
    }
}

fn null_literal(s: &str) -> bool {
    matches!(s, "None" | "null" | "undefined" | "nil")
}

pub fn check(c: &Ctx, a: &Analysis) -> Vec<Finding> {
    let fam = c.fam;
    if matches!(fam, Family::Rust | Family::Kotlin | Family::Swift) {
        return Vec::new();
    }
    let n = c.sig.len();
    let mut open = Vec::with_capacity(n);
    let mut stack: Vec<char> = Vec::new();
    for k in 0..n {
        let s = c.t(k);
        if c.sig[k].kind == Tok::Punct && matches!(s, ")" | "]" | "}") {
            stack.pop();
        }
        open.push(*stack.last().unwrap_or(&' '));
        if c.sig[k].kind == Tok::Punct && matches!(s, "(" | "[" | "{") {
            stack.push(s.chars().next().unwrap_or(' '));
        }
    }
    let mut indent = Vec::with_capacity(n);
    let mut cur = 0;
    for k in 0..n {
        if c.first_on_line(k) {
            cur = c.sig[k].col;
        }
        indent.push(cur);
    }
    let f = Flow { c, open, indent };
    let mut out = Vec::new();
    let fns = function_ranges(a);
    let mut seen_fn = std::collections::HashSet::new();
    for (l0, l1) in fns {
        let lo = c.sig.iter().position(|t| t.line >= l0).unwrap_or(n);
        let hi = c.sig.iter().position(|t| t.line > l1).unwrap_or(n);
        if lo >= hi || !seen_fn.insert((lo, hi)) {
            continue;
        }
        if (lo..hi).any(|k| {
            matches!(c.t(k), "global" | "nonlocal" | "eval" | "goto" | "locals" | "vars" | "extract" | "compact")
        }) {
            continue;
        }
        null_checks(&f, lo, hi, &mut out);
        dead_stores(&f, lo, hi, &mut out);
        constant_conditions(&f, lo, hi, &mut out);
    }
    out.sort_by_key(|x| x.start);
    out.dedup_by_key(|x| x.start);
    out
}

fn finding(c: &Ctx, kind: &'static str, name: &str, at: usize, end_tok: usize, message: String) -> Finding {
    let t = c.sig[at];
    Finding { kind, name: name.to_string(), line: t.line, col: t.col, start: t.start, end: c.sig[end_tok].end, message }
}

fn null_checks(f: &Flow, lo: usize, hi: usize, out: &mut Vec<Finding>) {
    let c = f.c;
    let fam = c.fam;
    for i in lo..hi {
        let Some(why) = nullable_source(c, i, fam) else { continue };
        let kind = if matches!(c.t(i), "querySelector" | "getElementById" | "closest" | "getAttribute") {
            "possible_null"
        } else {
            "null_deref"
        };
        let none = if fam == Family::Python {
            "None"
        } else if matches!(c.t(i), "find" | "findLast") {
            "undefined"
        } else {
            "null"
        };
        let Some(close) = close_paren(c, i + 1, hi) else { continue };
        if close + 1 < hi && is_deref(c, close + 1, fam) && c.t(close + 1) != "?." {
            let call = format!("{}(…)", c.t(i));
            out.push(finding(
                c,
                kind,
                c.t(i),
                close + 1,
                (close + 2).min(hi - 1),
                format!("`{call}` may be {none}: it {why}"),
            ));
            continue;
        }
        let Some(target) = (i.saturating_sub(5)..i).rev().find_map(|k| {
            f.assign_at(k, lo, hi).filter(|&k| k + 2 <= i && (k + 2 == i || k + 4 == i && c.t(k + 3) == "."))
        }) else {
            continue;
        };
        if f.stmt_end(target + 2, hi) != close
            && !(close + 1 < hi && c.t(close + 1) == ";" && f.stmt_end(target + 2, hi) == close + 1)
        {
            continue;
        }
        let name = c.t(target);
        for k in close + 1..hi {
            if c.t(k) != name || !c.is_name(k) || k > 0 && matches!(c.t(k - 1), "." | "->") {
                continue;
            }
            if k + 1 < hi && is_deref(c, k + 1, fam) && c.t(k + 1) != "?." {
                out.push(finding(
                    c,
                    kind,
                    name,
                    k,
                    (k + 2).min(hi - 1),
                    format!("`{name}` may be {none} here: `{}(…)` {why}", c.t(i)),
                ));
            }
            break;
        }
    }
}

fn reads_between(c: &Ctx, name: &str, from: usize, to: usize) -> bool {
    (from..to).any(|k| c.t(k) == name && c.is_name(k) && !(k > 0 && matches!(c.t(k - 1), "." | "->" | "::")))
}

fn dead_stores(f: &Flow, lo: usize, hi: usize, out: &mut Vec<Finding>) {
    let c = f.c;
    if matches!(c.fam, Family::Go) {
        return;
    }
    let mut i = lo;
    while i < hi {
        let Some(t) = f.assign_at(i, lo, hi) else {
            i += 1;
            continue;
        };
        let name = c.t(t);
        if name == "_"
            || name.starts_with('_') && name.len() > 1 && c.fam == Family::Python
            || name == "self"
            || name == "this"
        {
            i += 1;
            continue;
        }
        let end = f.stmt_end(t + 2, hi);
        let mut k = end + 1;
        while k < hi {
            if c.t(k) != name || !c.is_name(k) || matches!(c.t(k - 1), "." | "->" | "::") {
                k += 1;
                continue;
            }
            if f.assign_at(k, lo, hi) != Some(k) {
                break;
            }
            let rhs_end = f.stmt_end(k + 2, hi);
            if reads_between(c, name, k + 2, rhs_end + 1) {
                break;
            }
            if f.same_block(t, k) {
                out.push(finding(
                    c,
                    "dead_store",
                    name,
                    t,
                    end,
                    format!(
                        "The value assigned to `{name}` here is never used: it is overwritten on line {}",
                        c.sig[k].line
                    ),
                ));
                break;
            }
            k = rhs_end + 1;
        }
        i = end + 1;
    }
}

fn constant_conditions(f: &Flow, lo: usize, hi: usize, out: &mut Vec<Finding>) {
    let c = f.c;
    for i in lo..hi {
        if !matches!(c.t(i), "if" | "elif" | "while") || c.sig[i].kind != Tok::Keyword {
            continue;
        }
        let s = if c.t(i + 1) == "(" { i + 2 } else { i + 1 };
        if s + 2 >= hi || !c.is_name(s) {
            continue;
        }
        let name = c.t(s);
        let (is_null_test, len) = match (c.t(s + 1), c.t(s + 2), c.t(s + 3)) {
            ("is", "not", w) if null_literal(w) => (false, 4),
            ("is", w, _) if null_literal(w) => (true, 3),
            ("==" | "===", w, _) if null_literal(w) => (true, 3),
            ("!=" | "!==", w, _) if null_literal(w) => (false, 3),
            _ => continue,
        };
        let after = c.t(s + len);
        if !matches!(after, ":" | ")" | "{") {
            continue;
        }
        let Some(prev) =
            (lo..s).rev().find(|&k| c.t(k) == name && c.is_name(k) && !(k > 0 && matches!(c.t(k - 1), "." | "->")))
        else {
            continue;
        };
        if f.assign_at(prev, lo, hi) != Some(prev) || !f.same_block(prev, i) {
            continue;
        }
        let end = f.stmt_end(prev + 2, hi);
        let rhs: Vec<&str> = (prev + 2..=end).map(|k| c.t(k)).filter(|w| *w != ";").collect();
        let value_null = match rhs.as_slice() {
            [w] if null_literal(w) => true,
            [w] if c.sig[prev + 2].kind == Tok::Number
                || c.sig[prev + 2].kind == Tok::Str
                || matches!(*w, "true" | "false" | "True" | "False") =>
            {
                false
            }
            ["new", ..] | ["[", "]"] | ["{", "}"] | ["(", ")"] => false,
            _ => continue,
        };
        if (prev..i).any(|k| matches!(c.t(k), "for" | "while" | "loop" | "do")) {
            continue;
        }
        let truth = is_null_test == value_null;
        let cond: Vec<&str> = (s..s + len).map(|k| c.t(k)).collect();
        out.push(finding(
            c,
            "constant_condition",
            name,
            s,
            s + len - 1,
            format!(
                "Condition `{}` is always {}: `{name}` was just set on line {}",
                cond.join(" "),
                if truth { "true" } else { "false" },
                c.sig[prev].line
            ),
        ));
    }
}
