//! Completion from the IDE's own language engine: file symbols, project index, members, keywords and snippets.

use std::collections::HashMap;

use super::analyze::Analysis;
use super::fuzzy::Scorer;
use super::index::Index;
use super::lexer::Tok;
use super::{Language, SymKind};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemKind {
    Symbol(SymKind),
    Member,
    Keyword,
    Snippet,
    Word,
}

impl ItemKind {
    fn rank(self) -> u8 {
        match self {
            ItemKind::Symbol(_) => 0,
            ItemKind::Member => 1,
            ItemKind::Snippet => 2,
            ItemKind::Keyword => 3,
            ItemKind::Word => 4,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Item {
    pub label: String,
    pub kind: ItemKind,
    pub detail: String,

    pub insert: String,
    pub score: i32,
}

pub struct Completions {
    pub items: Vec<Item>,

    pub replace: std::ops::Range<usize>,
}

const CASCADE_IDE_SNIPPETS: &[(&str, &str, &str, &str)] = &[
    ("rust", "fn", "fn ${1:name}(${2}) {\n\t$0\n}", "function"),
    ("rust", "main", "fn main() {\n\t$0\n}", "main function"),
    ("rust", "test", "#[test]\nfn ${1:name}() {\n\t$0\n}", "unit test"),
    ("rust", "struct", "struct ${1:Name} {\n\t$0\n}", "struct"),
    ("rust", "impl", "impl ${1:Type} {\n\t$0\n}", "impl block"),
    ("rust", "match", "match ${1:value} {\n\t${2:_} => $0,\n}", "match"),
    ("rust", "for", "for ${1:item} in ${2:iter} {\n\t$0\n}", "for loop"),
    ("python", "def", "def ${1:name}(${2}):\n\t${0:pass}", "function"),
    ("python", "class", "class ${1:Name}:\n\tdef __init__(self${2}):\n\t\t${0:pass}", "class"),
    ("python", "main", "if __name__ == \"__main__\":\n\t${0:main()}", "main guard"),
    ("python", "for", "for ${1:item} in ${2:items}:\n\t${0:pass}", "for loop"),
    ("python", "with", "with ${1:open(path)} as ${2:f}:\n\t${0:pass}", "with statement"),
    ("python", "try", "try:\n\t${1:pass}\nexcept ${2:Exception} as e:\n\t${0:raise}", "try/except"),
    ("go", "func", "func ${1:name}(${2}) ${3:error} {\n\t$0\n}", "function"),
    ("go", "main", "func main() {\n\t$0\n}", "main function"),
    ("go", "iferr", "if err != nil {\n\treturn ${1:err}\n}", "error check"),
    ("go", "for", "for ${1:i} := 0; $1 < ${2:n}; $1++ {\n\t$0\n}", "for loop"),
    ("kotlin", "fun", "fun ${1:name}(${2}) {\n\t$0\n}", "function"),
    ("kotlin", "main", "fun main() {\n\t$0\n}", "main function"),
    ("ruby", "def", "def ${1:name}\n\t$0\nend", "method"),
    ("lua", "function", "function ${1:name}(${2})\n\t$0\nend", "function"),
    ("shellscript", "if", "if [ ${1:condition} ]; then\n\t$0\nfi", "if"),
    ("java", "sout", "System.out.println(${1});", "print a line"),
    ("java", "main", "public static void main(String[] args) {\n\t$0\n}", "main method"),
    ("java", "psvm", "public static void main(String[] args) {\n\t$0\n}", "main method"),
    ("csharp", "cw", "Console.WriteLine(${1});", "print a line"),
    ("csharp", "main", "static void Main(string[] args)\n{\n\t$0\n}", "main method"),
    ("c", "main", "int main(void) {\n\t$0\n\treturn 0;\n}", "main function"),
    ("c", "printf", "printf(\"${1:%s}\\n\"${2});", "printf"),
    ("cpp", "main", "int main() {\n\t$0\n\treturn 0;\n}", "main function"),
    ("cpp", "cout", "std::cout << ${1} << std::endl;", "print a line"),
    ("zig", "fn", "fn ${1:name}(${2}) ${3:void} {\n\t$0\n}", "function"),
];

pub struct Request<'a> {
    pub lang: &'static Language,
    pub text: &'a str,

    pub cursor: usize,
    pub analysis: &'a Analysis,
    pub index: &'a Index,

    pub explicit: bool,
}

pub fn complete(req: &Request, scorer: &mut Scorer) -> Option<Completions> {
    let Request { lang, text, cursor, analysis, index, explicit } = *req;

    if let Some(t) = analysis.tokens.iter().find(|t| t.start < cursor && cursor <= t.end)
        && matches!(t.kind, Tok::Str | Tok::Comment)
        && !(t.kind == Tok::Str && cursor == t.end)
    {
        return None;
    }
    let before = &text[..cursor];
    let prefix_start = before
        .char_indices()
        .rev()
        .take_while(|(_, c)| lang.is_ident_char(*c) || lang.k.ident_start.contains(*c))
        .last()
        .map_or(cursor, |(i, _)| i);
    let prefix = &text[prefix_start..cursor];
    let head = &text[..prefix_start];
    let member = head.ends_with('.') && !head.ends_with("..")
        || head.ends_with("->")
        || head.ends_with("::")
        || (lang.id == "lua" && head.ends_with(':'));
    if prefix.is_empty() && !member && !explicit {
        return None;
    }
    if prefix.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        return None;
    }

    let mut best: HashMap<String, Item> = HashMap::new();
    let mut offer = |label: &str, kind: ItemKind, detail: String, insert: Option<(String, usize)>, bonus: i32| {
        if label.is_empty() || (label == prefix && kind != ItemKind::Snippet) {
            return;
        }
        let score = if prefix.is_empty() {
            0
        } else {
            match scorer.score(prefix, label) {
                Some(m) => m.score,
                None => return,
            }
        };
        let insert = insert.map_or_else(|| label.to_string(), |(i, _)| i);
        let item = Item { label: label.to_string(), kind, detail, insert, score: score + bonus };
        match best.get(label) {
            Some(old)
                if (old.score, std::cmp::Reverse(old.kind.rank()))
                    >= (item.score, std::cmp::Reverse(item.kind.rank())) => {}
            _ => {
                best.insert(label.to_string(), item);
            }
        }
    };

    if member {
        for s in analysis.symbols.iter().filter(|s| s.container.is_some()) {
            if matches!(
                s.kind,
                SymKind::Method | SymKind::Field | SymKind::EnumMember | SymKind::Function | SymKind::Constant
            ) {
                offer(&s.name, ItemKind::Symbol(s.kind), s.signature.clone(), None, 2);
            }
        }
        for (path, s) in index.symbols().filter(|(_, s)| s.container.is_some()) {
            if matches!(s.kind, SymKind::Method | SymKind::Field | SymKind::EnumMember) {
                let file = path.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default();
                offer(&s.name, ItemKind::Symbol(s.kind), format!("{}  —  {file}", s.signature), None, 0);
            }
        }
        for m in analysis.members.iter().map(String::as_str).chain(index.members()) {
            offer(m, ItemKind::Member, "used as a member in this project".into(), None, -1);
        }
    } else {
        for s in analysis.symbols.iter().filter(|s| s.kind != SymKind::Impl) {
            offer(&s.name, ItemKind::Symbol(s.kind), s.signature.clone(), None, 2);
        }
        for (path, s) in index.symbols().filter(|(_, s)| s.kind != SymKind::Impl && s.depth <= 1) {
            let file = path.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default();
            offer(&s.name, ItemKind::Symbol(s.kind), format!("{}  —  {file}", s.signature), None, 0);
        }
        for kw in lang.keywords() {
            offer(kw, ItemKind::Keyword, "keyword".into(), None, 0);
        }
        for sn in lang.snippets {
            for p in &sn.prefixes {
                let detail = if sn.description.is_empty() { sn.name.clone() } else { sn.description.clone() };
                offer(p, ItemKind::Snippet, detail, Some((sn.body.clone(), 0)), 1);
            }
        }
        for (id, p, body, desc) in CASCADE_IDE_SNIPPETS {
            if *id == lang.id {
                offer(p, ItemKind::Snippet, desc.to_string(), Some((body.to_string(), 0)), 1);
            }
        }
        for t in analysis.tokens.iter().filter(|t| t.kind == Tok::Ident && !(t.start <= cursor && cursor <= t.end)) {
            offer(t.text(text), ItemKind::Word, "word in this file".into(), None, -1);
        }
    }

    let mut items: Vec<Item> = best.into_values().collect();
    items.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then(a.kind.rank().cmp(&b.kind.rank()))
            .then(a.label.len().cmp(&b.label.len()))
            .then(a.label.cmp(&b.label))
    });
    items.truncate(80);
    (!items.is_empty()).then_some(Completions { items, replace: prefix_start..cursor })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lang::{analyze::analyze, by_id};

    fn run(id: &str, text: &str, explicit: bool) -> Vec<Item> {
        let lang = by_id(id).unwrap();
        let cursor = text.find('|').unwrap();
        let text = text.replacen('|', "", 1);
        let analysis = analyze(lang, &text);
        let index = Index::empty();
        let req = Request { lang, text: &text, cursor, analysis: &analysis, index: &index, explicit };
        complete(&req, &mut Scorer::default()).map(|c| c.items).unwrap_or_default()
    }

    #[test]
    fn suggests_symbols_keywords_and_snippets() {
        let items = run("rust", "fn calculate_total() {}\nfn main() { calc| }", false);
        assert_eq!(items[0].label, "calculate_total");
        let items = run("python", "def f():\n    ret|", false);
        assert!(items.iter().any(|i| i.label == "return" && i.kind == ItemKind::Keyword));
        let items = run("java", "class A { void m() { sout| } }", false);
        assert!(items.iter().any(|i| i.kind == ItemKind::Snippet && i.insert.contains("System.out.println")));
    }

    #[test]
    fn member_completion_and_no_suggestions_in_strings() {
        let items = run("rust", "struct P { x: i32 }\nfn f(p: P) { p.| }", false);
        assert!(items.iter().any(|i| i.label == "x"));
        assert!(run("rust", "fn f() { let s = \"cal|\"; }", false).is_empty());
        assert!(run("rust", "fn f() { | }", false).is_empty());
        assert!(!run("rust", "fn f() { | }", true).is_empty());
    }
}
