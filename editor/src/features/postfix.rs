//! Postfix completion: templates such as `.if`, `.not` and `.var` that wrap the expression before the dot.

pub struct Template {
    pub key: &'static str,
    pub detail: &'static str,
    pub body: &'static str,
}

const fn t(key: &'static str, detail: &'static str, body: &'static str) -> Template {
    Template { key, detail, body }
}

const RUST: &[Template] = &[
    t("if", "if expr {}", "if $EXPR {\n\t$0\n}"),
    t("else", "if !expr {}", "if !$EXPR {\n\t$0\n}"),
    t("not", "!expr", "!$EXPR$0"),
    t("match", "match expr {}", "match $EXPR {\n\t${1:_} => $0,\n}"),
    t("let", "let name = expr;", "let ${1:value} = $EXPR;$0"),
    t("letm", "let mut name = expr;", "let mut ${1:value} = $EXPR;$0"),
    t("for", "for item in expr {}", "for ${1:item} in $EXPR {\n\t$0\n}"),
    t("while", "while expr {}", "while $EXPR {\n\t$0\n}"),
    t("iflet", "if let Some(x) = expr {}", "if let Some(${1:value}) = $EXPR {\n\t$0\n}"),
    t("some", "Some(expr)", "Some($EXPR)$0"),
    t("ok", "Ok(expr)", "Ok($EXPR)$0"),
    t("err", "Err(expr)", "Err($EXPR)$0"),
    t("ref", "&expr", "&$EXPR$0"),
    t("refm", "&mut expr", "&mut $EXPR$0"),
    t("box", "Box::new(expr)", "Box::new($EXPR)$0"),
    t("dbg", "dbg!(expr)", "dbg!($EXPR)$0"),
    t("print", "println!(\"{:?}\", expr)", "println!(\"{:?}\", $EXPR);$0"),
    t("return", "return expr;", "return $EXPR;$0"),
    t("par", "(expr)", "($EXPR)$0"),
];

const PYTHON: &[Template] = &[
    t("if", "if expr:", "if $EXPR:\n\t$0"),
    t("ifn", "if expr is None:", "if $EXPR is None:\n\t$0"),
    t("ifnn", "if expr is not None:", "if $EXPR is not None:\n\t$0"),
    t("not", "not expr", "not $EXPR$0"),
    t("for", "for item in expr:", "for ${1:item} in $EXPR:\n\t$0"),
    t("enum", "for i, item in enumerate(expr):", "for ${1:i}, ${2:item} in enumerate($EXPR):\n\t$0"),
    t("while", "while expr:", "while $EXPR:\n\t$0"),
    t("var", "name = expr", "${1:value} = $EXPR$0"),
    t("print", "print(expr)", "print($EXPR)$0"),
    t("len", "len(expr)", "len($EXPR)$0"),
    t("return", "return expr", "return $EXPR$0"),
    t("with", "with expr as name:", "with $EXPR as ${1:value}:\n\t$0"),
    t("par", "(expr)", "($EXPR)$0"),
];

const JS: &[Template] = &[
    t("if", "if (expr) {}", "if ($EXPR) {\n\t$0\n}"),
    t("else", "if (!expr) {}", "if (!$EXPR) {\n\t$0\n}"),
    t("not", "!expr", "!$EXPR$0"),
    t("null", "if (expr == null) {}", "if ($EXPR == null) {\n\t$0\n}"),
    t("notnull", "if (expr != null) {}", "if ($EXPR != null) {\n\t$0\n}"),
    t("for", "for (const item of expr) {}", "for (const ${1:item} of $EXPR) {\n\t$0\n}"),
    t("forin", "for (const key in expr) {}", "for (const ${1:key} in $EXPR) {\n\t$0\n}"),
    t("const", "const name = expr;", "const ${1:value} = $EXPR;$0"),
    t("let", "let name = expr;", "let ${1:value} = $EXPR;$0"),
    t("log", "console.log(expr)", "console.log($EXPR);$0"),
    t("await", "await expr", "await $EXPR$0"),
    t("return", "return expr;", "return $EXPR;$0"),
    t("par", "(expr)", "($EXPR)$0"),
];

const JAVA: &[Template] = &[
    t("if", "if (expr) {}", "if ($EXPR) {\n\t$0\n}"),
    t("else", "if (!expr) {}", "if (!$EXPR) {\n\t$0\n}"),
    t("not", "!expr", "!$EXPR$0"),
    t("null", "if (expr == null) {}", "if ($EXPR == null) {\n\t$0\n}"),
    t("nn", "if (expr != null) {}", "if ($EXPR != null) {\n\t$0\n}"),
    t("for", "for (var item : expr) {}", "for (var ${1:item} : $EXPR) {\n\t$0\n}"),
    t("var", "var name = expr;", "var ${1:value} = $EXPR;$0"),
    t("sout", "System.out.println(expr)", "System.out.println($EXPR);$0"),
    t("return", "return expr;", "return $EXPR;$0"),
    t("throw", "throw expr;", "throw $EXPR;$0"),
    t("par", "(expr)", "($EXPR)$0"),
];

const KOTLIN: &[Template] = &[
    t("if", "if (expr) {}", "if ($EXPR) {\n\t$0\n}"),
    t("not", "!expr", "!$EXPR$0"),
    t("null", "if (expr == null) {}", "if ($EXPR == null) {\n\t$0\n}"),
    t("nn", "if (expr != null) {}", "if ($EXPR != null) {\n\t$0\n}"),
    t("for", "for (item in expr) {}", "for (${1:item} in $EXPR) {\n\t$0\n}"),
    t("val", "val name = expr", "val ${1:value} = $EXPR$0"),
    t("var", "var name = expr", "var ${1:value} = $EXPR$0"),
    t("when", "when (expr) {}", "when ($EXPR) {\n\t$0\n}"),
    t("print", "println(expr)", "println($EXPR)$0"),
    t("return", "return expr", "return $EXPR$0"),
    t("par", "(expr)", "($EXPR)$0"),
];

const CSHARP: &[Template] = &[
    t("if", "if (expr) {}", "if ($EXPR) {\n\t$0\n}"),
    t("not", "!expr", "!$EXPR$0"),
    t("null", "if (expr == null) {}", "if ($EXPR == null) {\n\t$0\n}"),
    t("nn", "if (expr != null) {}", "if ($EXPR != null) {\n\t$0\n}"),
    t("for", "foreach (var item in expr) {}", "foreach (var ${1:item} in $EXPR) {\n\t$0\n}"),
    t("var", "var name = expr;", "var ${1:value} = $EXPR;$0"),
    t("print", "Console.WriteLine(expr)", "Console.WriteLine($EXPR);$0"),
    t("await", "await expr", "await $EXPR$0"),
    t("return", "return expr;", "return $EXPR;$0"),
    t("par", "(expr)", "($EXPR)$0"),
];

const GO: &[Template] = &[
    t("if", "if expr {}", "if $EXPR {\n\t$0\n}"),
    t("not", "!expr", "!$EXPR$0"),
    t("nil", "if expr == nil {}", "if $EXPR == nil {\n\t$0\n}"),
    t("nn", "if expr != nil {}", "if $EXPR != nil {\n\t$0\n}"),
    t("for", "for _, v := range expr {}", "for ${1:_}, ${2:v} := range $EXPR {\n\t$0\n}"),
    t("var", "name := expr", "${1:value} := $EXPR$0"),
    t("err", "if err := expr; err != nil {}", "if err := $EXPR; err != nil {\n\treturn ${1:err}\n}$0"),
    t("print", "fmt.Println(expr)", "fmt.Println($EXPR)$0"),
    t("return", "return expr", "return $EXPR$0"),
    t("par", "(expr)", "($EXPR)$0"),
];

const C: &[Template] = &[
    t("if", "if (expr) {}", "if ($EXPR) {\n\t$0\n}"),
    t("not", "!expr", "!$EXPR$0"),
    t("null", "if (expr == NULL) {}", "if ($EXPR == NULL) {\n\t$0\n}"),
    t("nn", "if (expr != NULL) {}", "if ($EXPR != NULL) {\n\t$0\n}"),
    t("while", "while (expr) {}", "while ($EXPR) {\n\t$0\n}"),
    t("return", "return expr;", "return $EXPR;$0"),
    t("par", "(expr)", "($EXPR)$0"),
];

const CPP: &[Template] = &[
    t("if", "if (expr) {}", "if ($EXPR) {\n\t$0\n}"),
    t("not", "!expr", "!$EXPR$0"),
    t("nn", "if (expr != nullptr) {}", "if ($EXPR != nullptr) {\n\t$0\n}"),
    t("for", "for (auto& item : expr) {}", "for (auto& ${1:item} : $EXPR) {\n\t$0\n}"),
    t("auto", "auto name = expr;", "auto ${1:value} = $EXPR;$0"),
    t("cout", "std::cout << expr", "std::cout << $EXPR << std::endl;$0"),
    t("return", "return expr;", "return $EXPR;$0"),
    t("par", "(expr)", "($EXPR)$0"),
];

pub fn templates(lang: &str) -> &'static [Template] {
    match lang {
        "rust" => RUST,
        "python" => PYTHON,
        "javascript" | "javascriptreact" | "typescript" | "typescriptreact" => JS,
        "java" | "scala" | "groovy" => JAVA,
        "kotlin" => KOTLIN,
        "csharp" => CSHARP,
        "go" => GO,
        "c" => C,
        "cpp" | "objective-c" | "objective-cpp" => CPP,
        _ => &[],
    }
}

fn expr_start(text: &str, dot: usize) -> Option<usize> {
    let b = text.as_bytes();
    let mut i = dot;
    let mut depth = 0i32;
    while i > 0 {
        let c = b[i - 1];
        match c {
            b')' | b']' | b'}' => depth += 1,
            b'(' | b'[' | b'{' => {
                if depth == 0 {
                    break;
                }
                depth -= 1;
            }
            b'"' | b'\'' | b'`' => {
                let q = c;
                let mut j = i - 1;
                loop {
                    if j == 0 {
                        return None;
                    }
                    j -= 1;
                    if b[j] == q && (j == 0 || b[j - 1] != b'\\') {
                        break;
                    }
                }
                i = j;
                continue;
            }
            _ if depth > 0 => {}
            b'.' | b'_' | b'$' | b'?' | b'!' | b'@' => {}
            b':' if i >= 2 && b[i - 2] == b':' => {
                i -= 2;
                continue;
            }
            b'>' if i >= 2 && b[i - 2] == b'-' => {
                i -= 2;
                continue;
            }
            _ if c.is_ascii_alphanumeric() || c >= 0x80 => {}
            _ => break,
        }
        i -= 1;
    }
    if depth != 0 {
        return None;
    }
    let expr = text[i..dot].trim_start();
    let start = dot - expr.len();
    let word: String = expr.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
    if expr.is_empty()
        || expr.chars().all(|c| c.is_ascii_digit())
        || matches!(word.as_str(), "return" | "await" | "new" | "throw" | "yield" | "not" | "in" | "is" | "and" | "or")
            && expr.len() > word.len()
    {
        return None;
    }
    Some(start)
}

pub struct Postfix {
    pub start: usize,
    pub prefix_start: usize,
    pub items: Vec<(String, String, String)>,
}

fn escape_snippet(s: &str) -> String {
    s.replace('\\', "\\\\").replace('$', "\\$").replace('}', "\\}")
}

pub fn complete(lang: &str, text: &str, cursor: usize) -> Option<Postfix> {
    let all = templates(lang);
    if all.is_empty() || cursor > text.len() || !text.is_char_boundary(cursor) {
        return None;
    }
    let before = &text[..cursor];
    let prefix_len =
        before.chars().rev().take_while(|c| c.is_alphanumeric() || *c == '_').map(char::len_utf8).sum::<usize>();
    let prefix_start = cursor - prefix_len;
    if prefix_start == 0 || text.as_bytes()[prefix_start - 1] != b'.' {
        return None;
    }
    let dot = prefix_start - 1;
    if dot > 0 && matches!(text.as_bytes()[dot - 1], b'.' | b' ' | b'\t' | b'\n') {
        return None;
    }
    let start = expr_start(text, dot)?;
    let line_start = text[..start].rfind('\n').map_or(0, |i| i + 1);
    let lead = text[line_start..start].trim_start();
    if lead.starts_with("//") || (lang == "python" && lead.starts_with('#')) {
        return None;
    }
    let expr = escape_snippet(&text[start..dot]);
    let prefix = &text[prefix_start..cursor];
    let items: Vec<(String, String, String)> = all
        .iter()
        .filter(|t| t.key.starts_with(prefix))
        .map(|t| (t.key.to_string(), t.detail.to_string(), t.body.replace("$EXPR", &expr)))
        .collect();
    if items.is_empty() {
        return None;
    }
    Some(Postfix { start, prefix_start, items })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(lang: &str, src: &str) -> Option<(String, Vec<String>)> {
        let cursor = src.find('|').unwrap();
        let text = src.replace('|', "");
        let p = complete(lang, &text, cursor)?;
        Some((text[p.start..p.prefix_start - 1].to_string(), p.items.into_iter().map(|i| i.2).collect()))
    }

    #[test]
    fn finds_expression_and_expands() {
        let (e, items) = run("rust", "fn f() {\n    let ok = foo(a, b).bar[0].is_empty().not|\n}").unwrap();
        assert_eq!(e, "foo(a, b).bar[0].is_empty()");
        assert_eq!(items, vec!["!foo(a, b).bar[0].is_empty()$0"]);
        let (e, items) = run("rust", "fn f() {\n    self.items.iter().next().if|\n}").unwrap();
        assert_eq!(e, "self.items.iter().next()");
        assert_eq!(
            items,
            vec![
                "if self.items.iter().next() {\n\t$0\n}".to_string(),
                "if let Some(${1:value}) = self.items.iter().next() {\n\t$0\n}".to_string()
            ]
        );
        assert!(run("rust", "    // see foo.if|").is_none());
        let (e, _) = run("python", "x = call(a, \"s.t\").strip().var|").unwrap();
        assert_eq!(e, "call(a, \"s.t\").strip()");
        let (e, items) = run("typescript", "  await api.get(`/x/${id}`).log|").unwrap();
        assert_eq!(e, "api.get(`/x/${id}`)");
        assert_eq!(items, vec!["console.log(api.get(`/x/\\${id\\}`));$0"]);
        let (e, _) = run("rust", "let x = std::env::args().for|").unwrap();
        assert_eq!(e, "std::env::args()");
        let (e, _) = run("cpp", "  node->next.nn|").unwrap();
        assert_eq!(e, "node->next");
        assert!(run("rust", "let x = 1..|").is_none());
        assert!(run("python", "x = 12.|").is_none());
        assert!(run("rust", "foo(.|").is_none());
        assert!(run("markdown", "a.if|").is_none());
        assert!(run("rust", "a.zzz|").is_none());
        let (_, items) = run("go", "\tos.Open(path).err|").unwrap();
        assert_eq!(items, vec!["if err := os.Open(path); err != nil {\n\treturn ${1:err}\n}$0"]);
    }
}
