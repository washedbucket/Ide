//! Call and type hierarchies: who calls a function, what it calls, and the supertypes and subtypes of a type.

use super::syntax::{Family, family};
use crate::lang::analyze::{Analysis, Symbol, analyze};
use crate::lang::lexer::{Tok, Token};
use crate::lang::{Language, SymKind};
use serde::Serialize;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Site {
    pub line: u32,
    pub col: u32,
    pub line_text: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct Caller {
    pub name: String,
    pub kind: String,
    pub path: PathBuf,
    pub line: u32,
    pub col: u32,
    pub calls: Vec<Site>,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Callee {
    pub name: String,
    pub count: usize,
    pub line: u32,
    pub col: u32,
    pub member: bool,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct TypeRef {
    pub name: String,
    pub kind: String,
    pub path: PathBuf,
    pub line: u32,
    pub col: u32,
}

struct Doc<'a> {
    text: &'a str,
    fam: Family,
    a: Analysis,
    sig: Vec<Token>,
}

impl<'a> Doc<'a> {
    fn new(lang: &Language, text: &'a str) -> Doc<'a> {
        let a = analyze(lang, text);
        let sig = a.tokens.iter().filter(|t| t.is_significant()).copied().collect();
        Doc { text, fam: family(&lang.id), a, sig }
    }
    fn t(&self, i: usize) -> &'a str {
        self.sig.get(i).map_or("", |t| t.text(self.text))
    }
    fn is_name(&self, i: usize) -> bool {
        self.sig.get(i).is_some_and(|t| matches!(t.kind, Tok::Ident | Tok::Type))
    }
    fn line_text(&self, line: u32) -> String {
        self.text.lines().nth(line as usize - 1).unwrap_or("").trim().chars().take(200).collect()
    }
    fn innermost(&self, line: u32, kinds: &[SymKind]) -> Option<&Symbol> {
        self.a
            .symbols
            .iter()
            .filter(|s| kinds.contains(&s.kind) && s.line <= line && s.end_line.max(s.line) >= line)
            .max_by_key(|s| s.line)
    }
}

const FUNCS: &[SymKind] = &[SymKind::Function, SymKind::Method];
const TYPES: &[SymKind] = &[SymKind::Class, SymKind::Struct, SymKind::Interface, SymKind::Trait, SymKind::Enum];
const DEF_KW: &[&str] = &["fn", "def", "func", "function", "fun", "sub", "proc", "macro_rules"];

fn is_call(d: &Doc, i: usize) -> bool {
    let next = d.t(i + 1);
    next == "(" || next == "!" && d.fam == Family::Rust && d.t(i + 2) == "(" || next == "::" && d.t(i + 2) == "<"
}

fn is_definition(d: &Doc, i: usize) -> bool {
    if i > 0 && DEF_KW.contains(&d.t(i - 1)) {
        return true;
    }
    let line = d.sig[i].line;
    let is_sym = d.a.symbols.iter().any(|s| s.line == line && s.name == d.t(i) && FUNCS.contains(&s.kind));
    if !is_sym {
        return false;
    }
    let mut depth = 0;
    let mut k = i + 1;
    while k < d.sig.len() {
        match d.t(k) {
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
    matches!(d.t(k + 1), "{" | ":" | "->" | "=>") || d.t(k + 1) == "throws"
}

pub fn function_at(lang: &Language, text: &str, offset: usize) -> Option<(String, u32)> {
    let d = Doc::new(lang, text);
    if let Some(i) =
        d.sig.iter().position(|t| t.start <= offset && offset <= t.end && matches!(t.kind, Tok::Ident | Tok::Type))
        && (is_call(&d, i) || d.a.symbols.iter().any(|s| s.name == d.t(i) && FUNCS.contains(&s.kind)))
    {
        let line = d.a.symbols.iter().find(|s| s.name == d.t(i) && FUNCS.contains(&s.kind)).map_or(0, |s| s.line);
        return Some((d.t(i).to_string(), line));
    }
    let line = text[..offset.min(text.len())].bytes().filter(|b| *b == b'\n').count() as u32 + 1;
    d.innermost(line, FUNCS).map(|s| (s.name.clone(), s.line))
}

pub fn callers_in(lang: &Language, text: &str, path: &Path, name: &str) -> Vec<Caller> {
    if !text.contains(name) {
        return Vec::new();
    }
    let d = Doc::new(lang, text);
    let mut out: Vec<Caller> = Vec::new();
    for i in 0..d.sig.len() {
        if d.t(i) != name || !d.is_name(i) || !is_call(&d, i) || is_definition(&d, i) {
            continue;
        }
        let t = d.sig[i];
        let site = Site { line: t.line, col: t.col, line_text: d.line_text(t.line) };
        let (cname, kind, line, col) = match d.innermost(t.line, FUNCS) {
            Some(s) => (s.name.clone(), s.kind.label().to_string(), s.line, s.col),
            None => ("(top level)".to_string(), "file".to_string(), 1, 1),
        };
        match out.iter_mut().find(|c| c.name == cname && c.line == line) {
            Some(c) => c.calls.push(site),
            None => out.push(Caller { name: cname, kind, path: path.to_path_buf(), line, col, calls: vec![site] }),
        }
    }
    out
}

pub fn callees_in(lang: &Language, text: &str, offset: usize) -> Result<(String, Vec<Callee>), String> {
    let d = Doc::new(lang, text);
    let line = text[..offset.min(text.len())].bytes().filter(|b| *b == b'\n').count() as u32 + 1;
    let f = d.innermost(line, FUNCS).ok_or("put the cursor inside a function")?;
    let (l0, l1) = (f.line, f.end_line.max(f.line));
    let fname = f.name.clone();
    let mut out: Vec<Callee> = Vec::new();
    for i in 0..d.sig.len() {
        let t = d.sig[i];
        if t.line < l0 || t.line > l1 || !d.is_name(i) || !is_call(&d, i) || is_definition(&d, i) {
            continue;
        }
        let n = d.t(i);
        let member = i > 0 && matches!(d.t(i - 1), "." | "->" | ":" | "?");
        match out.iter_mut().find(|c| c.name == n) {
            Some(c) => c.count += 1,
            None => out.push(Callee { name: n.to_string(), count: 1, line: t.line, col: t.col, member }),
        }
    }
    Ok((fname, out))
}

fn item_name(d: &Doc, a: usize, b: usize) -> Option<String> {
    let mut last = None;
    let mut depth = 0;
    for k in a..b {
        match d.t(k) {
            "<" | "(" | "[" => depth += 1,
            ">" | ")" | "]" => depth -= 1,
            _ if depth == 0
                && d.is_name(k)
                && !matches!(
                    d.t(k),
                    "public" | "private" | "protected" | "virtual" | "sealed" | "open" | "abstract"
                ) =>
            {
                last = Some(d.t(k).to_string())
            }
            _ => {}
        }
        if depth > 0 && last.is_some() {
            break;
        }
    }
    last
}

fn header_supers(d: &Doc, s: &Symbol) -> Vec<String> {
    let Some(start) = d.sig.iter().position(|t| t.line == s.line && t.text(d.text) == s.name) else {
        return Vec::new();
    };
    let mut k = start + 1;
    if d.t(k) == "<" || d.t(k) == "[" && d.fam != Family::Python {
        let open = d.t(k).to_string();
        let close = if open == "<" { ">" } else { "]" };
        let mut depth = 0;
        while k < d.sig.len() {
            if d.t(k) == open {
                depth += 1;
            } else if d.t(k) == close {
                depth -= 1;
                if depth == 0 {
                    k += 1;
                    break;
                }
            }
            k += 1;
        }
    }
    let mut out = Vec::new();
    let mut push_list = |from: usize, stops: &[&str], d: &Doc| -> usize {
        let mut depth = 0;
        let mut item = from;
        let mut j = from;
        while j < d.sig.len() && d.sig[j].line <= s.line + 4 {
            let w = d.t(j);
            if depth == 0 && (stops.contains(&w) || w == "{" || w == ";") {
                break;
            }
            match w {
                "<" | "(" | "[" => depth += 1,
                ">" | ")" | "]" => depth -= 1,
                "," | "+" if depth == 0 => {
                    out.extend(item_name(d, item, j));
                    item = j + 1;
                }
                _ => {}
            }
            j += 1;
        }
        out.extend(item_name(d, item, j));
        j
    };
    match d.fam {
        Family::Python => {
            if d.t(k) == "(" {
                let mut depth = 0;
                let mut item = k + 1;
                let mut j = k;
                while j < d.sig.len() {
                    match d.t(j) {
                        "(" | "[" => depth += 1,
                        ")" | "]" => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        "," if depth == 1 => {
                            if !(item..j).any(|x| d.t(x) == "=") {
                                out.extend(item_name(d, item, j));
                            }
                            item = j + 1;
                        }
                        _ => {}
                    }
                    j += 1;
                }
                if !(item..j).any(|x| d.t(x) == "=") {
                    out.extend(item_name(d, item, j));
                }
                out.retain(|n| n != "object");
            }
        }
        Family::Ruby => {
            if d.t(k) == "<" {
                push_list(k + 1, &[], d);
            }
        }
        _ => {
            if d.t(k) == "(" && matches!(d.fam, Family::Kotlin | Family::Scala | Family::CSharp | Family::Ts) {
                let mut depth = 0;
                while k < d.sig.len() {
                    match d.t(k) {
                        "(" => depth += 1,
                        ")" => {
                            depth -= 1;
                            if depth == 0 {
                                k += 1;
                                break;
                            }
                        }
                        _ => {}
                    }
                    k += 1;
                }
            }
            while k < d.sig.len() && d.sig[k].line <= s.line + 4 {
                match d.t(k) {
                    "extends" | "implements" | "with" => {
                        k = push_list(k + 1, &["implements", "with", "extends", "where", "permits"], d);
                    }
                    ":" if d.t(k + 1) != ":" => {
                        k = push_list(k + 1, &["where", "="], d);
                    }
                    "{" | ";" | "where" | "=" => break,
                    _ => k += 1,
                }
            }
        }
    }
    out.retain(|n| n != &s.name);
    out.dedup();
    out
}

fn rust_impls(d: &Doc) -> Vec<(String, String, u32, u32)> {
    let mut out = Vec::new();
    for i in 0..d.sig.len() {
        if d.t(i) != "impl" || d.sig[i].kind != Tok::Keyword {
            continue;
        }
        let Some(f) = (i + 1..d.sig.len().min(i + 60)).find(|k| matches!(d.t(*k), "for" | "{" | ";")) else { continue };
        if d.t(f) != "for" {
            continue;
        }
        let Some(trait_name) = item_name(d, i + 1, f) else { continue };
        let end = (f + 1..d.sig.len().min(f + 60)).find(|k| matches!(d.t(*k), "{" | "where" | ";")).unwrap_or(f + 1);
        let Some(ty) = item_name(d, f + 1, end) else { continue };
        let t = d.sig[i];
        out.push((trait_name, ty, t.line, t.col));
    }
    out
}

pub fn type_at(lang: &Language, text: &str, offset: usize) -> Option<(String, String, u32)> {
    let d = Doc::new(lang, text);
    if let Some(i) =
        d.sig.iter().position(|t| t.start <= offset && offset <= t.end && matches!(t.kind, Tok::Ident | Tok::Type))
        && let Some(s) = d.a.symbols.iter().find(|s| s.name == d.t(i) && TYPES.contains(&s.kind))
    {
        return Some((s.name.clone(), s.kind.label().to_string(), s.line));
    }
    if let Some(i) = d.sig.iter().position(|t| t.start <= offset && offset <= t.end && t.kind == Tok::Type) {
        return Some((d.t(i).to_string(), "type".into(), 0));
    }
    let line = text[..offset.min(text.len())].bytes().filter(|b| *b == b'\n').count() as u32 + 1;
    d.innermost(line, TYPES).map(|s| (s.name.clone(), s.kind.label().to_string(), s.line))
}

pub fn supertypes_in(lang: &Language, text: &str, name: &str) -> Vec<String> {
    let d = Doc::new(lang, text);
    let mut out = Vec::new();
    for s in d.a.symbols.iter().filter(|s| s.name == name && TYPES.contains(&s.kind)) {
        out.extend(header_supers(&d, s));
    }
    if d.fam == Family::Rust {
        out.extend(rust_impls(&d).into_iter().filter(|(_, ty, _, _)| ty == name).map(|(tr, _, _, _)| tr));
    }
    let mut seen = std::collections::HashSet::new();
    out.retain(|n| seen.insert(n.clone()));
    out
}

pub fn subtypes_in(lang: &Language, text: &str, path: &Path, name: &str) -> Vec<TypeRef> {
    if !text.contains(name) {
        return Vec::new();
    }
    let d = Doc::new(lang, text);
    let mut out = Vec::new();
    for s in d.a.symbols.iter().filter(|s| TYPES.contains(&s.kind) && s.name != name) {
        if header_supers(&d, s).iter().any(|n| n == name) {
            out.push(TypeRef {
                name: s.name.clone(),
                kind: s.kind.label().to_string(),
                path: path.to_path_buf(),
                line: s.line,
                col: s.col,
            });
        }
    }
    if d.fam == Family::Rust {
        for (tr, ty, line, col) in rust_impls(&d) {
            if tr == name && !out.iter().any(|o| o.name == ty) {
                out.push(TypeRef { name: ty, kind: "impl".into(), path: path.to_path_buf(), line, col });
            }
        }
    }
    out
}

pub fn method_in_type(lang: &Language, text: &str, type_name: &str, method: &str) -> Option<(u32, u32)> {
    if !text.contains(method) {
        return None;
    }
    let d = Doc::new(lang, text);
    let syms = &d.a.symbols;
    let owner = |c: Option<usize>| {
        c.and_then(|i| syms.get(i))
            .map(|o| o.name.split(|ch: char| !(ch.is_alphanumeric() || ch == '_')).any(|w| w == type_name))
            .unwrap_or(false)
    };
    if let Some(s) = syms.iter().find(|s| s.name == method && owner(s.container)) {
        return Some((s.line, s.col));
    }
    if d.fam == Family::Rust {
        for (tr, ty, line, _) in rust_impls(&d) {
            if ty == type_name || tr == type_name {
                let end =
                    syms.iter().filter(|s| s.line >= line).map(|s| s.end_line).find(|e| *e > line).unwrap_or(u32::MAX);
                if let Some(s) = syms.iter().find(|s| s.name == method && s.line > line && s.line <= end) {
                    return Some((s.line, s.col));
                }
            }
        }
    }
    let t = syms.iter().find(|s| s.name == type_name && TYPES.contains(&s.kind))?;
    syms.iter().find(|s| s.name == method && s.line > t.line && s.line <= t.end_line).map(|s| (s.line, s.col))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lang(id: &str) -> &'static Language {
        crate::lang::by_id(id).unwrap()
    }

    #[test]
    fn calls() {
        let src = "function total(a) {\n  return helper(a) + helper(1);\n}\n\nfunction helper(x) { return Math.max(x, 0); }\n\nclass Cart {\n  sum() { return total(this.items); }\n}\nhelper(3);\n";
        let callers = callers_in(lang("javascript"), src, Path::new("a.js"), "helper");
        let names: Vec<(&str, usize)> = callers.iter().map(|c| (c.name.as_str(), c.calls.len())).collect();
        assert_eq!(names, vec![("total", 2), ("(top level)", 1)], "{callers:?}");
        let (f, callees) = callees_in(lang("javascript"), src, src.find("helper(a)").unwrap()).unwrap();
        assert_eq!(f, "total");
        assert_eq!(callees.iter().map(|c| (c.name.as_str(), c.count)).collect::<Vec<_>>(), vec![("helper", 2)]);
        let (_, c2) = callees_in(lang("javascript"), src, src.find("Math").unwrap()).unwrap();
        assert!(c2.iter().any(|c| c.name == "max" && c.member));
        assert_eq!(function_at(lang("javascript"), src, src.find("helper(1)").unwrap() + 2).unwrap().0, "helper");
        let py =
            "def a():\n    b()\n\ndef b():\n    pass\n\nclass K:\n    def m(self):\n        b()\n        self.m()\n";
        let c = callers_in(lang("python"), py, Path::new("a.py"), "b");
        assert_eq!(c.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), vec!["a", "m"]);
        let rs = "fn run() { let v = parse(1); log!(\"x\"); }\nfn parse(x: u8) -> u8 { x }\nmacro_rules! log { ($e:expr) => {} }\n";
        let (_, c) = callees_in(lang("rust"), rs, 5).unwrap();
        assert_eq!(c.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), vec!["parse", "log"]);
    }

    #[test]
    fn types() {
        let java =
            "public class Dog extends Animal implements Pet, Comparable<Dog> {\n}\ninterface Pet extends Named {}\n";
        assert_eq!(supertypes_in(lang("java"), java, "Dog"), vec!["Animal", "Pet", "Comparable"]);
        assert_eq!(supertypes_in(lang("java"), java, "Pet"), vec!["Named"]);
        let subs = subtypes_in(lang("java"), java, Path::new("A.java"), "Pet");
        assert_eq!(subs.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), vec!["Dog"]);
        let py =
            "class Base: pass\nclass Child(Base, Mixin, metaclass=Meta):\n    pass\nclass G(Generic[T]):\n    pass\n";
        assert_eq!(supertypes_in(lang("python"), py, "Child"), vec!["Base", "Mixin"]);
        assert_eq!(supertypes_in(lang("python"), py, "G"), vec!["Generic"]);
        let kt = "class Repo(val db: Db) : Base(db), Closeable {\n}\n";
        assert_eq!(supertypes_in(lang("kotlin"), kt, "Repo"), vec!["Base", "Closeable"]);
        let ts = "export class Store<T> extends Base<T> implements IStore {}\ninterface IStore extends A, B {}\n";
        assert_eq!(supertypes_in(lang("typescript"), ts, "Store"), vec!["Base", "IStore"]);
        let cs = "public class Svc : BaseSvc, IDisposable\n{\n}\n";
        assert_eq!(supertypes_in(lang("csharp"), cs, "Svc"), vec!["BaseSvc", "IDisposable"]);
        let cpp = "class Win : public Widget, private Noncopyable {\n};\n";
        assert_eq!(supertypes_in(lang("cpp"), cpp, "Win"), vec!["Widget", "Noncopyable"]);
        let rs = "pub trait Shape: Debug + Clone {}\nstruct Sq;\nimpl Shape for Sq {}\nimpl<T: Copy> fmt::Display for Wrap<T> {}\n";
        assert_eq!(supertypes_in(lang("rust"), rs, "Shape"), vec!["Debug", "Clone"]);
        assert_eq!(supertypes_in(lang("rust"), rs, "Sq"), vec!["Shape"]);
        let subs = subtypes_in(lang("rust"), rs, Path::new("a.rs"), "Display");
        assert_eq!(subs.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), vec!["Wrap"]);
        assert_eq!(type_at(lang("java"), java, java.find("Pet,").unwrap()).unwrap().0, "Pet");
    }

    #[test]
    fn finds_method_in_type() {
        let java = "class A {\n  void run() {}\n}\nclass B extends A {\n  void stop() {}\n}\n";
        assert_eq!(method_in_type(lang("java"), java, "A", "run"), Some((2, 8)));
        assert_eq!(method_in_type(lang("java"), java, "B", "run"), None);
        let rs = "struct S;\ntrait T { fn go(&self); }\nimpl T for S {\n    fn go(&self) {}\n}\n";
        assert!(method_in_type(lang("rust"), rs, "S", "go").is_some_and(|(l, _)| l == 4));
    }
}
