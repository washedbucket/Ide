//! Semantic tokens for highlighting from the language engine's symbols.

use crate::lang::SymKind;
use crate::lang::analyze::Analysis;
use crate::lang::lexer::Tok;
use serde::Serialize;
use std::collections::HashSet;

#[derive(Debug, Serialize, PartialEq)]
pub struct SemToken {
    pub start: usize,
    pub end: usize,
    pub kind: &'static str,
}

pub fn tokens(text: &str, a: &Analysis, from: usize, to: usize) -> Vec<SemToken> {
    let sig: Vec<_> = a.tokens.iter().filter(|t| t.is_significant()).collect();
    let mut params: Vec<(u32, u32, HashSet<String>)> = Vec::new();
    for s in a.symbols.iter().filter(|s| matches!(s.kind, SymKind::Function | SymKind::Method)) {
        let names: HashSet<String> = s
            .signature
            .split_once('(')
            .map(|(_, r)| r.rsplit_once(')').map(|x| x.0).unwrap_or(r))
            .unwrap_or("")
            .split(',')
            .filter_map(|p| {
                let head = p.split([':', '=']).next().unwrap_or(p);
                head.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
                    .rfind(|w| {
                        !w.is_empty()
                            && !matches!(
                                *w,
                                "mut" | "ref" | "self" | "this" | "final" | "const" | "readonly" | "var" | "val"
                            )
                    })
                    .map(|w| w.trim_start_matches('$').to_string())
            })
            .collect();
        if !names.is_empty() {
            params.push((s.line, s.end_line.max(s.line), names));
        }
    }
    let locals: HashSet<(&str, u32)> = a
        .symbols
        .iter()
        .filter(|s| s.kind == SymKind::Variable && s.depth > 0)
        .map(|s| (s.name.as_str(), s.line))
        .collect();
    let local_names: HashSet<&str> = locals.iter().map(|(n, _)| *n).collect();
    let mut out = Vec::new();
    for (i, t) in sig.iter().enumerate() {
        if t.end < from || t.start > to || !matches!(t.kind, Tok::Ident) {
            continue;
        }
        let w = t.text(text);
        let prev = if i > 0 { sig[i - 1].text(text) } else { "" };
        let next = sig.get(i + 1).map(|n| n.text(text)).unwrap_or("");
        let before_prev = if i > 1 { sig[i - 2].text(text) } else { "" };
        let kind = if matches!(prev, "." | "->") && matches!(before_prev, "self" | "this") && next != "(" {
            "field"
        } else if next == "("
            && !matches!(prev, "fn" | "def" | "function" | "func" | "fun" | "class" | "struct" | "new")
        {
            if matches!(prev, "." | "->" | "::") { "method-call" } else { "call" }
        } else if matches!(prev, "." | "->") {
            "property"
        } else if params.iter().any(|(s, e, n)| t.line >= *s && t.line <= *e && n.contains(w)) {
            "parameter"
        } else if w.len() > 1
            && w.chars().all(|c| c.is_ascii_uppercase() || c == '_' || c.is_ascii_digit())
            && w.chars().any(|c| c.is_ascii_uppercase())
        {
            "constant"
        } else if local_names.contains(w) {
            "local"
        } else {
            continue;
        };
        out.push(SemToken { start: t.start, end: t.end, kind });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lang::analyze::analyze;
    use crate::lang::for_path;
    use std::path::Path;

    #[test]
    fn classifies_identifiers() {
        let src = "const MAX = 3;\nfunction f(a, b) {\n  let x = a + MAX;\n  this.count = b;\n  return g(x).len;\n}\n";
        let a = analyze(for_path(Path::new("a.js")).unwrap(), src);
        let kinds: Vec<(&str, &str)> =
            tokens(src, &a, 0, src.len()).iter().map(|t| (&src[t.start..t.end], t.kind)).collect();
        assert!(kinds.contains(&("a", "parameter")) && kinds.contains(&("b", "parameter")));
        assert!(
            kinds.contains(&("MAX", "constant"))
                && kinds.contains(&("count", "field"))
                && kinds.contains(&("g", "call"))
                && kinds.contains(&("len", "property"))
        );
        assert!(kinds.contains(&("x", "local")), "{kinds:?}");
    }
}
