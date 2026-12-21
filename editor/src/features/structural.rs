//! Structural search: patterns with typed placeholders matched against code instead of text.

use crate::lang::Language;
use crate::lang::lexer::{Tok, Token, lex};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
#[serde(default)]
pub struct Constraint {
    pub regex: String,
    pub min: Option<usize>,
    pub max: Option<usize>,
    pub list: bool,
    pub invert: bool,
}

#[derive(Debug, Clone)]
enum Pat {
    Lit(String),
    Var(String),
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Found {
    pub start: usize,
    pub end: usize,
    pub vars: Vec<(String, String)>,
}

fn compile(lang: &Language, pattern: &str) -> Result<Vec<Pat>, String> {
    let var = Regex::new(r"\$([A-Za-z_][A-Za-z0-9_]*)\$").unwrap();
    let mut names = Vec::new();
    let replaced = var
        .replace_all(pattern, |c: &regex::Captures| {
            names.push(c[1].to_string());
            format!(" __ssrvar{}__ ", names.len() - 1)
        })
        .into_owned();
    let toks = lex(lang, &replaced).tokens;
    let out: Vec<Pat> = toks
        .iter()
        .filter(|t| t.is_significant())
        .map(|t| {
            let s = t.text(&replaced);
            match s.strip_prefix("__ssrvar").and_then(|r| r.strip_suffix("__")).and_then(|n| n.parse::<usize>().ok()) {
                Some(i) => Pat::Var(names[i].clone()),
                None => Pat::Lit(s.to_string()),
            }
        })
        .collect();
    if out.is_empty() {
        return Err("the pattern is empty".into());
    }
    Ok(out)
}

struct Ctx<'a> {
    text: &'a str,
    toks: Vec<&'a Token>,
    pats: &'a [Pat],
    cons: &'a HashMap<String, Constraint>,
    regexes: HashMap<String, Regex>,
}

impl Ctx<'_> {
    fn tok(&self, i: usize) -> &str {
        self.toks[i].text(self.text)
    }

    fn balanced_end(&self, from: usize, list: bool) -> Vec<usize> {
        let mut ends = Vec::new();
        let mut depth = 0i32;
        let mut i = from;
        while i < self.toks.len() {
            let t = self.tok(i);
            match t {
                "(" | "[" | "{" => depth += 1,
                ")" | "]" | "}" => {
                    if depth == 0 {
                        break;
                    }
                    depth -= 1;
                }
                ";" if depth == 0 => break,
                "," if depth == 0 && !list => break,
                _ => {}
            }
            i += 1;
            if depth == 0 {
                ends.push(i);
            }
            if ends.len() > 400 {
                break;
            }
        }
        ends
    }

    fn check(&self, name: &str, s: usize, e: usize) -> bool {
        let Some(c) = self.cons.get(name) else { return e > s };
        let count = if e == s { 0 } else { 1 + (s..e).filter(|&i| self.tok(i) == ",").count() };
        if count < c.min.unwrap_or(1) || c.max.is_some_and(|m| count > m) {
            return false;
        }
        if let Some(re) = self.regexes.get(name) {
            let text = if e > s { &self.text[self.toks[s].start..self.toks[e - 1].end] } else { "" };
            if re.is_match(text) == c.invert {
                return false;
            }
        }
        true
    }

    fn m(&self, pi: usize, ti: usize, vars: &mut Vec<(String, usize, usize)>) -> Option<usize> {
        if pi == self.pats.len() {
            return Some(ti);
        }
        match &self.pats[pi] {
            Pat::Lit(l) => {
                if ti < self.toks.len() && self.tok(ti) == l {
                    self.m(pi + 1, ti + 1, vars)
                } else {
                    None
                }
            }
            Pat::Var(name) => {
                if let Some(&(_, s, e)) = vars.iter().find(|(n, _, _)| n == name) {
                    let len = e - s;
                    if ti + len > self.toks.len() || (0..len).any(|k| self.tok(s + k) != self.tok(ti + k)) {
                        return None;
                    }
                    return self.m(pi + 1, ti + len, vars);
                }
                let list = self.cons.get(name).is_some_and(|c| c.list);
                let mut cands = vec![];
                if self.cons.get(name).is_some_and(|c| c.min == Some(0)) {
                    cands.push(ti);
                }
                cands.extend(self.balanced_end(ti, list));
                for e in cands {
                    if !self.check(name, ti, e) {
                        continue;
                    }
                    vars.push((name.clone(), ti, e));
                    if let Some(end) = self.m(pi + 1, e, vars) {
                        return Some(end);
                    }
                    vars.pop();
                }
                None
            }
        }
    }
}

pub fn search(
    lang: &Language,
    text: &str,
    pattern: &str,
    cons: &HashMap<String, Constraint>,
) -> Result<Vec<Found>, String> {
    let pats = compile(lang, pattern)?;
    let mut regexes = HashMap::new();
    for (k, c) in cons {
        if !c.regex.is_empty() {
            regexes.insert(k.clone(), Regex::new(&c.regex).map_err(|e| format!("${k}$: {e}"))?);
        }
    }
    let lexed = lex(lang, text);
    let toks: Vec<&Token> = lexed.tokens.iter().filter(|t| t.is_significant() && t.kind != Tok::Newline).collect();
    let ctx = Ctx { text, toks, pats: &pats, cons, regexes };
    let mut out = Vec::new();
    let mut i = 0;
    let first_lit = match &pats[0] {
        Pat::Lit(l) => Some(l.as_str()),
        Pat::Var(_) => None,
    };
    while i < ctx.toks.len() {
        if first_lit.is_some_and(|l| ctx.tok(i) != l) {
            i += 1;
            continue;
        }
        let mut vars = Vec::new();
        if let Some(end) = ctx.m(0, i, &mut vars).filter(|&e| e > i) {
            out.push(Found {
                start: ctx.toks[i].start,
                end: ctx.toks[end - 1].end,
                vars: vars
                    .into_iter()
                    .map(|(n, s, e)| {
                        (
                            n,
                            if e > s {
                                text[ctx.toks[s].start..ctx.toks[e - 1].end].to_string()
                            } else {
                                String::new()
                            },
                        )
                    })
                    .collect(),
            });
            i = end;
        } else {
            i += 1;
        }
    }
    Ok(out)
}

pub fn render(template: &str, vars: &[(String, String)]) -> String {
    let var = Regex::new(r"\$([A-Za-z_][A-Za-z0-9_]*)\$").unwrap();
    var.replace_all(template, |c: &regex::Captures| {
        vars.iter().find(|(n, _)| n == &c[1]).map(|(_, v)| v.clone()).unwrap_or_default()
    })
    .into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lang::for_path;
    use std::path::Path;

    #[test]
    fn matches_structure() {
        let l = for_path(Path::new("A.java")).unwrap();
        let src = "if (a.equals(b)) x(); if (foo(1, 2).equals( \"s\" )) {} a.equals(b, c);";
        let r = search(l, src, "$x$.equals($y$)", &HashMap::new()).unwrap();
        assert_eq!(r.len(), 2);
        assert_eq!(r[1].vars, vec![("x".to_string(), "foo(1, 2)".to_string()), ("y".to_string(), "\"s\"".to_string())]);
        assert_eq!(render("Objects.equals($x$, $y$)", &r[0].vars), "Objects.equals(a, b)");
        let js = "console.log(a); console.log(); console.log(a, b, c);";
        let l = for_path(Path::new("a.js")).unwrap();
        let mut cons = HashMap::new();
        cons.insert("args".to_string(), Constraint { list: true, min: Some(0), ..Default::default() });
        assert_eq!(search(l, js, "console.log($args$)", &cons).unwrap().len(), 3);
        cons.insert("args".to_string(), Constraint { list: true, min: Some(2), ..Default::default() });
        assert_eq!(search(l, js, "console.log($args$)", &cons).unwrap().len(), 1);
        let py = "x = foo(1)\ny = foo(bar)\nz = foo(x)\n";
        let l = for_path(Path::new("a.py")).unwrap();
        let mut cons = HashMap::new();
        cons.insert("v".to_string(), Constraint { regex: r"^\d+$".into(), ..Default::default() });
        let r = search(l, py, "foo($v$)", &cons).unwrap();
        assert_eq!(r.len(), 1);
        let same = search(l, "a == a\nb == c\n", "$x$ == $x$", &HashMap::new()).unwrap();
        assert_eq!(same.len(), 1);
    }
}
