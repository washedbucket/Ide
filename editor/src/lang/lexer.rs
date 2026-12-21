//! The tokenizer of the language engine, driven by each language's rules.

use super::Language;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tok {
    Keyword,
    Type,
    Ident,
    Number,
    Str,
    Comment,
    Punct,
    Directive,
    Newline,
}

#[derive(Clone, Copy, Debug)]
pub struct Token {
    pub kind: Tok,
    pub start: usize,
    pub end: usize,

    pub line: u32,
    pub col: u32,
}

impl Token {
    pub fn text<'a>(&self, src: &'a str) -> &'a str {
        &src[self.start..self.end]
    }
    pub fn is_significant(&self) -> bool {
        !matches!(self.kind, Tok::Comment | Tok::Newline)
    }
}

#[derive(Clone, Debug)]
pub struct LexError {
    pub line: u32,
    pub col: u32,
    pub message: String,
}

pub struct Lexed {
    pub tokens: Vec<Token>,
    pub errors: Vec<LexError>,
}

struct Cur<'a> {
    src: &'a str,
    i: usize,
    line: u32,
    col: u32,
}

impl<'a> Cur<'a> {
    fn rest(&self) -> &'a str {
        &self.src[self.i..]
    }
    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }
    fn peek_at(&self, n: usize) -> Option<char> {
        self.rest().chars().nth(n)
    }
    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.i += c.len_utf8();
        if c == '\n' {
            self.line += 1;
            self.col = 1;
        } else {
            self.col += 1;
        }
        Some(c)
    }
    fn bump_str(&mut self, s: &str) {
        for _ in s.chars() {
            self.bump();
        }
    }
    fn prev_char(&self) -> Option<char> {
        self.src[..self.i].chars().next_back()
    }
    fn at_line_start(&self) -> bool {
        self.src[..self.i].rsplit('\n').next().is_none_or(|l| l.trim().is_empty())
    }
}

const REGEX_AFTER_KEYWORDS: &[&str] = &[
    "return",
    "typeof",
    "case",
    "do",
    "else",
    "in",
    "of",
    "yield",
    "await",
    "void",
    "delete",
    "instanceof",
    "new",
    "throw",
    "when",
    "if",
    "unless",
    "and",
    "or",
    "not",
];

pub fn lex(lang: &Language, src: &str) -> Lexed {
    let k = lang.k;
    let mut c = Cur { src, i: 0, line: 1, col: 1 };
    let mut tokens: Vec<Token> = Vec::with_capacity(src.len() / 4);
    let mut errors = Vec::new();
    let hash_needs_space =
        matches!(lang.id.as_str(), "shellscript" | "perl" | "makefile" | "dockerfile" | "powershell");
    let mut prefixes: Vec<&str> = k.string_prefixes.to_vec();
    prefixes.sort_by_key(|p| std::cmp::Reverse(p.len()));

    while let Some(ch) = c.peek() {
        let (start, line, col) = (c.i, c.line, c.col);
        macro_rules! push {
            ($kind:expr) => {
                tokens.push(Token { kind: $kind, start, end: c.i, line, col })
            };
        }

        if ch == '\n' {
            c.bump();
            push!(Tok::Newline);
            continue;
        }
        if ch.is_whitespace() {
            c.bump();
            continue;
        }

        if let Some((open, close)) = &lang.block_comment
            && c.rest().starts_with(open.as_str())
        {
            c.bump_str(open);
            let mut depth = 1;
            loop {
                if c.rest().is_empty() {
                    errors.push(LexError {
                        line,
                        col,
                        message: format!("comment starting here is never closed with `{close}`"),
                    });
                    break;
                }
                if c.rest().starts_with(close.as_str()) {
                    c.bump_str(close);
                    depth -= 1;
                    if depth == 0 || !k.nested_comments {
                        break;
                    }
                } else if k.nested_comments && c.rest().starts_with(open.as_str()) {
                    c.bump_str(open);
                    depth += 1;
                } else {
                    c.bump();
                }
            }
            push!(Tok::Comment);
            continue;
        }

        let line_comment = lang.line_comments.iter().find(|p| {
            c.rest().starts_with(p.as_str())
                && !(hash_needs_space && p.as_str() == "#" && c.prev_char().is_some_and(|p| !p.is_whitespace()))
        });
        if line_comment.is_some() {
            while c.peek().is_some_and(|x| x != '\n') {
                c.bump();
            }
            push!(Tok::Comment);
            continue;
        }

        if k.rust_raw_strings {
            let rest = c.rest();
            let after_prefix =
                rest.strip_prefix("br").or_else(|| rest.strip_prefix("cr")).or_else(|| rest.strip_prefix('r'));
            if let Some(after) = after_prefix {
                let hashes = after.chars().take_while(|x| *x == '#').count();
                if after[hashes..].starts_with('"') {
                    let prefix_len = rest.len() - after.len() + hashes + 1;
                    let closing = format!("\"{}", "#".repeat(hashes));
                    for _ in 0..rest[..prefix_len].chars().count() {
                        c.bump();
                    }
                    loop {
                        if c.rest().is_empty() {
                            errors.push(LexError { line, col, message: "raw string is never closed".into() });
                            break;
                        }
                        if c.rest().starts_with(&closing) {
                            c.bump_str(&closing);
                            break;
                        }
                        c.bump();
                    }
                    push!(Tok::Str);
                    continue;
                }
            }
        }

        if k.preprocessor && ch == '#' && c.at_line_start() {
            c.bump();
            while c.peek().is_some_and(|x| x == ' ') {
                c.bump();
            }
            while c.peek().is_some_and(|x| x.is_alphanumeric() || x == '_') {
                c.bump();
            }
            push!(Tok::Directive);
            continue;
        }

        let prefix_len = prefixes
            .iter()
            .find(|p| {
                let rest = c.rest();
                let matches = if k.case_insensitive || lang.id == "python" {
                    rest.len() >= p.len() && rest.is_char_boundary(p.len()) && rest[..p.len()].eq_ignore_ascii_case(p)
                } else {
                    rest.starts_with(*p)
                };
                matches && k.strings.iter().any(|s| rest[p.len()..].starts_with(s.open))
            })
            .map_or(0, |p| p.len());
        if let Some(s) = k.strings.iter().find(|s| c.rest()[prefix_len..].starts_with(s.open)) {
            for _ in 0..c.rest()[..prefix_len].chars().count() {
                c.bump();
            }
            c.bump_str(s.open);
            loop {
                let Some(x) = c.peek() else {
                    errors.push(LexError {
                        line,
                        col,
                        message: format!("string is never closed (missing `{}`)", s.close),
                    });
                    break;
                };
                if c.rest().starts_with(s.close) {
                    c.bump_str(s.close);
                    break;
                }
                if x == '\n' && !s.multiline {
                    errors.push(LexError {
                        line,
                        col,
                        message: format!("string is not closed on this line (missing `{}`)", s.close),
                    });
                    break;
                }
                if s.escape && x == '\\' {
                    c.bump();
                }
                c.bump();
            }
            push!(Tok::Str);
            continue;
        }

        if k.char_literals && ch == '\'' {
            let rest = c.rest();
            let mut chars = rest.char_indices().skip(1);
            let lit_len = match chars.next() {
                Some((_, '\\')) => {
                    rest[1..].char_indices().take(12).skip(1).find(|(_, x)| *x == '\'').map(|(j, _)| j + 2)
                }
                Some((j, x)) if x != '\'' && x != '\n' => {
                    let after = j + x.len_utf8();
                    rest[after..].starts_with('\'').then_some(after + 1)
                }
                _ => None,
            };
            if let Some(len) = lit_len {
                for _ in 0..rest[..len].chars().count() {
                    c.bump();
                }
                push!(Tok::Str);
                continue;
            }
            c.bump();
            if c.peek().is_some_and(|x| lang.is_ident_start(x)) {
                while c.peek().is_some_and(|x| lang.is_ident_char(x)) {
                    c.bump();
                }
                push!(Tok::Type);
            } else {
                push!(Tok::Punct);
            }
            continue;
        }

        if k.regex_literals && ch == '/' {
            let prev = tokens.iter().rev().find(|t| t.is_significant());
            let allowed = match prev {
                None => true,
                Some(t) if t.kind == Tok::Punct => "(,=:[!&|?{};+-*%<>~^".contains(&src[t.start..t.end]),
                Some(t) if t.kind == Tok::Keyword => REGEX_AFTER_KEYWORDS.contains(&&src[t.start..t.end]),
                _ => false,
            };
            if allowed {
                let body = &c.rest()[1..];
                let mut in_class = false;
                let mut escaped = false;
                let mut end = None;
                for (j, x) in body.char_indices() {
                    if x == '\n' {
                        break;
                    }
                    if escaped {
                        escaped = false;
                    } else if x == '\\' {
                        escaped = true;
                    } else if x == '[' {
                        in_class = true;
                    } else if x == ']' {
                        in_class = false;
                    } else if x == '/' && !in_class {
                        end = Some(j);
                        break;
                    }
                }
                if let Some(j) = end.filter(|j| *j > 0) {
                    let n = body[..=j].chars().count() + 1;
                    for _ in 0..n {
                        c.bump();
                    }
                    while c.peek().is_some_and(|x| x.is_ascii_alphabetic()) {
                        c.bump();
                    }
                    push!(Tok::Str);
                    continue;
                }
            }
        }

        let starts_number = ch.is_ascii_digit()
            || (ch == '.'
                && c.peek_at(1).is_some_and(|x| x.is_ascii_digit())
                && !c.prev_char().is_some_and(|p| lang.is_ident_char(p)));
        if starts_number {
            let hex = c.rest().starts_with("0x") || c.rest().starts_with("0X");
            let mut last = ch;
            c.bump();
            while let Some(x) = c.peek() {
                let exp_sign = (x == '+' || x == '-') && !hex && (last == 'e' || last == 'E');
                if x == '.' && c.peek_at(1) == Some('.') {
                    break;
                }
                if x == '.' && !c.peek_at(1).is_some_and(|y| y.is_ascii_digit()) {
                    break;
                }
                if !(x.is_ascii_alphanumeric()
                    || x == '_'
                    || x == '.'
                    || x == '\'' && lang.id.starts_with("cpp")
                    || exp_sign)
                {
                    break;
                }
                last = x;
                c.bump();
            }
            push!(Tok::Number);
            continue;
        }

        if lang.is_ident_start(ch) {
            c.bump();
            while c.peek().is_some_and(|x| lang.is_ident_char(x)) {
                c.bump();
            }
            let word = &src[start..c.i];
            let kind = if !word.chars().any(|x| x.is_alphanumeric() || x == '_') {
                Tok::Punct
            } else if lang.is_keyword(word) || lang.def_kind(word).is_some() {
                Tok::Keyword
            } else if lang.is_type(word) {
                Tok::Type
            } else {
                Tok::Ident
            };
            push!(kind);
            continue;
        }

        c.bump();
        push!(Tok::Punct);
    }
    Lexed { tokens, errors }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lang::by_id;

    fn kinds(id: &str, src: &str) -> Vec<(Tok, String)> {
        lex(by_id(id).unwrap(), src)
            .tokens
            .iter()
            .filter(|t| t.kind != Tok::Newline)
            .map(|t| (t.kind, t.text(src).to_string()))
            .collect()
    }

    #[test]
    fn rust_tokens() {
        let t = kinds("rust", "fn f<'a>(x: &'a str) -> char { 'x' } // hi\nlet s = r#\"a\"b\"#; /* a /* b */ c */");
        assert!(t.contains(&(Tok::Keyword, "fn".into())));
        assert!(t.contains(&(Tok::Type, "'a".into())));
        assert!(t.contains(&(Tok::Str, "'x'".into())));
        assert!(t.contains(&(Tok::Comment, "// hi".into())));
        assert!(t.contains(&(Tok::Str, "r#\"a\"b\"#".into())));
        assert!(t.contains(&(Tok::Comment, "/* a /* b */ c */".into())));
    }

    #[test]
    fn python_strings_and_errors() {
        let t = kinds("python", "x = f'{a}' + \"\"\"doc\nmore\"\"\"  # c");
        assert!(t.contains(&(Tok::Str, "f'{a}'".into())));
        assert!(t.contains(&(Tok::Str, "\"\"\"doc\nmore\"\"\"".into())));
        assert!(t.contains(&(Tok::Comment, "# c".into())));
        let lexed = lex(by_id("python").unwrap(), "s = 'oops\nx = 1");
        assert_eq!(lexed.errors.len(), 1);
        assert_eq!(lexed.errors[0].line, 1);
    }

    #[test]
    fn js_regex_vs_division() {
        let t = kinds("javascript", "const r = /[(]+/g; const d = a / b / c;");
        assert!(t.contains(&(Tok::Str, "/[(]+/g".into())));
        assert_eq!(t.iter().filter(|(k, s)| *k == Tok::Punct && s == "/").count(), 2);
    }

    #[test]
    fn c_preprocessor_and_numbers() {
        let t = kinds("c", "#include <stdio.h>\nint x = 0x1F + 1.5e-3;");
        assert_eq!(t[0], (Tok::Directive, "#include".into()));
        assert!(t.contains(&(Tok::Number, "0x1F".into())));
        assert!(t.contains(&(Tok::Number, "1.5e-3".into())));
        assert!(t.contains(&(Tok::Type, "int".into())));
    }
}
