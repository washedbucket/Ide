//! Delegation refactorings: extract delegate, replace inheritance with delegation, and type migration.

use super::refactor::{Doc, Edit, Refactoring};
use super::refactor_members::{ClassInfo, class_at};
use super::syntax::Family;
use crate::lang::{Language, SymKind};

fn param_list(header: &str) -> &str {
    let Some(open) = header.find('(') else { return "" };
    let mut depth = 0;
    for (i, c) in header[open..].char_indices() {
        match c {
            '(' | '<' | '[' | '{' => depth += 1,
            ')' | '>' | ']' | '}' => {
                depth -= 1;
                if depth == 0 && c == ')' {
                    return &header[open + 1..open + i];
                }
            }
            _ => {}
        }
    }
    ""
}

fn split_params(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut depth = 0;
    let mut cur = String::new();
    for c in s.chars() {
        match c {
            '(' | '<' | '[' | '{' => depth += 1,
            ')' | '>' | ']' | '}' => depth -= 1,
            ',' if depth == 0 => {
                out.push(std::mem::take(&mut cur));
                continue;
            }
            _ => {}
        }
        cur.push(c);
    }
    out.push(cur);
    out.into_iter().map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect()
}

pub fn call_args(fam: Family, header: &str) -> Vec<String> {
    let mut kw_only = false;
    split_params(param_list(header))
        .into_iter()
        .filter_map(|p| {
            let p = p.split('=').next().unwrap_or("").trim().to_string();
            match fam {
                Family::Python => {
                    let name = p.split(':').next().unwrap_or("").trim().to_string();
                    if name == "self" || name == "cls" || name == "/" {
                        return None;
                    }
                    if name == "*" {
                        kw_only = true;
                        return None;
                    }
                    if name.starts_with('*') {
                        if !name.starts_with("**") {
                            kw_only = true;
                        }
                        return Some(name);
                    }
                    Some(if kw_only { format!("{name}={name}") } else { name })
                }
                Family::Ts | Family::Js => {
                    let name = p.split([':', '?']).next().unwrap_or("").trim();
                    let name = name.split_whitespace().last().unwrap_or("");
                    (!name.is_empty() && name != "this").then(|| name.to_string())
                }
                Family::Kotlin | Family::Scala | Family::Swift => {
                    let before = p.split(':').next().unwrap_or("").trim();
                    let vararg = before.contains("vararg ");
                    let name = before.split_whitespace().last().unwrap_or("");
                    (!name.is_empty()).then(|| if vararg { format!("*{name}") } else { name.to_string() })
                }
                Family::Php => p
                    .split_whitespace()
                    .find(|w| w.starts_with('$') || w.starts_with("...$") || w.starts_with("&$"))
                    .map(|w| w.trim_start_matches('&').to_string()),
                _ => {
                    let words: Vec<&str> = p.split_whitespace().filter(|w| !w.starts_with('@')).collect();
                    let name = words
                        .last()?
                        .trim_start_matches("...")
                        .trim_start_matches('*')
                        .trim_start_matches('&')
                        .to_string();
                    let modifier = words
                        .iter()
                        .find(|w| matches!(**w, "ref" | "out" | "in"))
                        .map(|m| format!("{m} "))
                        .unwrap_or_default();
                    Some(format!("{modifier}{name}"))
                }
            }
        })
        .collect()
}

fn is_void(fam: Family, header: &str, name: &str) -> bool {
    let before = header.split(&format!("{name}(")).next().unwrap_or("");
    match fam {
        Family::Java | Family::CSharp | Family::C | Family::Cpp | Family::Dart => {
            before.split_whitespace().any(|w| w == "void")
        }
        Family::Ts => header.rsplit(')').next().is_some_and(|r| r.trim_start_matches(':').trim() == "void"),
        _ => false,
    }
}

fn strip_mods(header: &str, drop: &[&str]) -> String {
    header.split_whitespace().filter(|w| !drop.contains(w)).collect::<Vec<_>>().join(" ")
}

pub fn forwarder(fam: Family, name: &str, header: &str, field: &str, unit: &str) -> String {
    let args = call_args(fam, header).join(", ");
    let ret = if is_void(fam, header, name) { "" } else { "return " };
    let i2 = format!("{unit}{unit}");
    match fam {
        Family::Python => {
            let h = header.trim().trim_end_matches(':');
            format!("{unit}{h}:\n{i2}return self.{field}.{name}({args})\n")
        }
        Family::Kotlin => {
            format!("{unit}{} = {field}.{name}({args})\n", strip_mods(header, &["open", "abstract", "override"]))
        }
        Family::Ts | Family::Js => format!(
            "{unit}{} {{\n{i2}{ret}this.{field}.{name}({args});\n{unit}}}\n",
            strip_mods(header, &["abstract", "override"])
        ),
        Family::Php => format!(
            "{unit}{} {{\n{i2}return $this->{field}->{name}({args});\n{unit}}}\n",
            strip_mods(header, &["abstract"])
        ),
        _ => format!(
            "{unit}{} {{\n{i2}{ret}{field}.{name}({args});\n{unit}}}\n",
            strip_mods(header, &["abstract", "override", "virtual", "@Override"])
        ),
    }
}

fn field_decl(fam: Family, ty: &str, field: &str, unit: &str) -> Result<String, String> {
    Ok(match fam {
        Family::Java => format!("\n{unit}private final {ty} {field} = new {ty}();\n"),
        Family::CSharp => format!("\n{unit}private readonly {ty} {field} = new {ty}();\n"),
        Family::Ts | Family::Js => format!("\n{unit}private readonly {field} = new {ty}();\n"),
        Family::Kotlin => format!("\n{unit}private val {field} = {ty}()\n"),
        Family::Php => format!("\n{unit}private {ty} ${field};\n"),
        Family::Python => String::new(),
        _ => {
            return Err(
                "delegation refactorings support Java, C#, Kotlin, TypeScript, JavaScript, PHP and Python".into()
            );
        }
    })
}

fn python_init(c: &ClassInfo, text: &str, line: String, unit: &str) -> Edit {
    if let Some(m) = c.methods.iter().find(|m| m.0 == "__init__") {
        let body = &text[m.2..m.3];
        let colon = body
            .find("):")
            .or_else(|| body.find(':'))
            .map_or(0, |i| body[i..].find('\n').map_or(body.len(), |n| i + n + 1));
        let mut at = m.2 + colon;
        let rest = &text[at..m.3];
        if let Some(sup) = rest.find("super().__init__") {
            at += rest[sup..].find('\n').map_or(rest.len(), |n| sup + n + 1);
        }
        return Edit { start: at, end: at, text: format!("{unit}{unit}{line}\n") };
    }
    let at = text[c.body_open..].find('\n').map_or(c.body_open, |n| c.body_open + n + 1);
    Edit { start: at, end: at, text: format!("{unit}def __init__(self):\n{unit}{unit}{line}\n\n") }
}

fn php_ctor(c: &ClassInfo, text: &str, ty: &str, field: &str, unit: &str) -> Edit {
    let line = format!("$this->{field} = new {ty}();");
    if let Some(m) = c.methods.iter().find(|m| m.0 == "__construct") {
        let at = text[m.2..m.3].find('{').map_or(m.2, |i| m.2 + i + 1);
        return Edit { start: at, end: at, text: format!("\n{unit}{unit}{line}") };
    }
    Edit {
        start: c.body_open,
        end: c.body_open,
        text: format!("\n{unit}public function __construct()\n{unit}{{\n{unit}{unit}{line}\n{unit}}}\n"),
    }
}

fn new_class(fam: Family, name: &str, bodies: &str) -> Result<String, String> {
    Ok(match fam {
        Family::Java => format!("public class {name} {{\n{bodies}}}\n"),
        Family::CSharp => format!("public class {name}\n{{\n{bodies}}}\n"),
        Family::Ts => format!("export class {name} {{\n{bodies}}}\n"),
        Family::Js => format!("class {name} {{\n{bodies}}}\n"),
        Family::Kotlin => format!("class {name} {{\n{bodies}}}\n"),
        Family::Php => format!("class {name}\n{{\n{bodies}}}\n"),
        Family::Python => format!("class {name}:\n{bodies}"),
        _ => {
            return Err(
                "delegation refactorings support Java, C#, Kotlin, TypeScript, JavaScript, PHP and Python".into()
            );
        }
    })
}

fn class_insert_at(d: &Doc, c: &ClassInfo) -> usize {
    let mut line = d.line_of(c.header_end);
    while line > 1 {
        let t = d.text[d.line_start(line - 1)..d.line_end(line - 1)].trim();
        if t.starts_with('@')
            || t.starts_with("///")
            || t.starts_with("/**")
            || t.starts_with('*')
            || t.starts_with("#[")
        {
            line -= 1;
        } else {
            break;
        }
    }
    d.line_start(line)
}

pub fn extract_delegate(
    lang: &Language,
    text: &str,
    offset: usize,
    delegate: &str,
    field: &str,
    methods: &[String],
) -> Result<(Refactoring, String), String> {
    let d = Doc::new(lang, text);
    let fam = d.fam;
    let unit = "    ";
    let c = class_at(lang, text, offset)?;
    let chosen: Vec<&(String, String, usize, usize)> = c.methods.iter().filter(|m| methods.contains(&m.0)).collect();
    if chosen.is_empty() {
        return Err("choose at least one method".into());
    }
    let decl = field_decl(fam, delegate, field, unit)?;
    let bodies: String = chosen
        .iter()
        .map(|m| {
            let body = &text[m.2..m.3];
            if fam == Family::Kotlin
                || fam == Family::Java
                || fam == Family::CSharp
                || fam == Family::Ts
                || fam == Family::Php
            {
                body.replacen("private ", "public ", 1).replacen("protected ", "public ", 1)
            } else {
                body.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    let class_text = new_class(fam, delegate, &bodies)?;
    let mut edits: Vec<Edit> =
        chosen.iter().map(|m| Edit { start: m.2, end: m.3, text: forwarder(fam, &m.0, &m.1, field, unit) }).collect();
    match fam {
        Family::Python => edits.push(python_init(&c, text, format!("self.{field} = {delegate}()"), unit)),
        Family::Php => {
            edits.push(Edit { start: c.body_open, end: c.body_open, text: decl });
            edits.push(php_ctor(&c, text, delegate, field, unit));
        }
        _ => edits.push(Edit { start: c.body_open, end: c.body_open, text: decl }),
    }
    let separate = matches!(fam, Family::Java | Family::CSharp);
    if !separate {
        let at = class_insert_at(&d, &c);
        edits.push(Edit { start: at, end: at, text: format!("{class_text}\n\n") });
    }
    let mut warnings = vec![format!(
        "fields used by the moved methods stay in {}; move them into {delegate} if they belong there",
        c.name
    )];
    if separate {
        warnings.push(format!("{delegate} is created in its own file"));
    }
    Ok((Refactoring { edits, cursor: None, warnings }, if separate { class_text } else { String::new() }))
}

pub fn superclass_of(lang: &Language, text: &str, offset: usize) -> Result<(String, usize, usize), String> {
    let d = Doc::new(lang, text);
    let c = class_at(lang, text, offset)?;
    let hs = d.line_start(d.line_of(c.header_end));
    let header = &text[hs..c.header_end];
    let find_word_after = |kw: &str| -> Option<(String, usize, usize)> {
        let i = header.find(kw)?;
        let rest = &header[i + kw.len()..];
        let lead = rest.len() - rest.trim_start().len();
        let name: String = rest
            .trim_start()
            .chars()
            .take_while(|ch| ch.is_alphanumeric() || *ch == '_' || *ch == '.' || *ch == '\\')
            .collect();
        (!name.is_empty()).then(|| (name.clone(), hs + i, hs + i + kw.len() + lead + name.len()))
    };
    match d.fam {
        Family::Java | Family::Ts | Family::Js | Family::Php => {
            let (name, s, mut e) = find_word_after(" extends ").ok_or(format!("{} does not extend a class", c.name))?;
            let tail = &text[e..c.header_end];
            if tail.trim_start().starts_with('<') {
                let mut depth = 0;
                for (i, ch) in tail.char_indices() {
                    match ch {
                        '<' => depth += 1,
                        '>' => {
                            depth -= 1;
                            if depth == 0 {
                                e += i + 1;
                                break;
                            }
                        }
                        _ => {}
                    }
                }
            }
            Ok((name, s, e))
        }
        Family::Kotlin | Family::CSharp => {
            let colon = header.find(':').ok_or(format!("{} does not extend a class", c.name))?;
            let rest = &header[colon + 1..];
            let first = rest.split(',').next().unwrap_or("");
            let name: String =
                first.trim().chars().take_while(|ch| ch.is_alphanumeric() || *ch == '_' || *ch == '.').collect();
            if name.is_empty() {
                return Err(format!("{} does not extend a class", c.name));
            }
            let more = rest.contains(',');
            let s = if more { hs + colon + 1 } else { hs + colon };
            let e = hs + colon + 1 + first.len() + usize::from(more);
            Ok((name, s, e))
        }
        Family::Python => {
            let open = header.find('(').ok_or(format!("{} does not extend a class", c.name))?;
            let close = header.rfind(')').ok_or("unbalanced class header")?;
            let parts = split_params(&header[open + 1..close]);
            let first =
                parts.iter().find(|p| !p.contains('=')).ok_or(format!("{} does not extend a class", c.name))?.clone();
            if parts.len() == 1 {
                Ok((first, hs + open, hs + close + 1))
            } else {
                let i = header[open..].find(&first).map_or(open, |i| open + i);
                let after = header[i + first.len()..].find(',').map_or(i + first.len(), |j| i + first.len() + j + 1);
                let after = after + header[after..].len() - header[after..].trim_start().len();
                Ok((first, hs + i, hs + after))
            }
        }
        _ => {
            Err("replace inheritance with delegation supports Java, C#, Kotlin, TypeScript, JavaScript, PHP and Python"
                .into())
        }
    }
}

pub fn replace_inheritance(
    lang: &Language,
    text: &str,
    offset: usize,
    super_lang: &Language,
    super_text: &str,
    field: &str,
) -> Result<Refactoring, String> {
    let d = Doc::new(lang, text);
    let fam = d.fam;
    let unit = "    ";
    let c = class_at(lang, text, offset)?;
    let (sup, hs, he) = superclass_of(lang, text, offset)?;
    let short = sup.rsplit(['.', '\\']).next().unwrap_or(&sup).to_string();
    let sd = Doc::new(super_lang, super_text);
    let sym =
        sd.a.symbols
            .iter()
            .find(|s| s.name == short && matches!(s.kind, SymKind::Class | SymKind::Struct))
            .ok_or(format!("could not find class {short} in its file"))?;
    let sc = class_at(super_lang, super_text, sd.line_start(sym.line as usize) + 1)?;
    let own: std::collections::HashSet<&str> = c.methods.iter().map(|m| m.0.as_str()).collect();
    let skip = |m: &(String, String, usize, usize)| {
        let h = &m.1;
        m.0 == short
            || m.0 == "constructor"
            || m.0 == "__init__"
            || m.0 == "__construct"
            || m.0.starts_with("__") && m.0.ends_with("__")
            || h.contains("private ")
            || h.contains("static ")
            || m.0.starts_with('_') && fam == Family::Python
            || own.contains(m.0.as_str())
    };
    let fwd: String = sc
        .methods
        .iter()
        .filter(|m| !skip(m))
        .map(|m| {
            let h = if fam == Family::Kotlin { m.1.replace("open ", "") } else { m.1.replace("protected ", "public ") };
            format!("\n{}", forwarder(fam, &m.0, &h, field, unit))
        })
        .collect();
    let mut edits = Vec::new();
    edits.push(Edit { start: hs, end: he, text: String::new() });
    let decl = field_decl(fam, &sup, field, unit)?;
    match fam {
        Family::Python => edits.push(python_init(&c, text, format!("self.{field} = {sup}()"), unit)),
        Family::Php => {
            edits.push(Edit { start: c.body_open, end: c.body_open, text: decl });
            edits.push(php_ctor(&c, text, &sup, field, unit));
        }
        _ => edits.push(Edit { start: c.body_open, end: c.body_open, text: decl }),
    }
    let end = if fam == Family::Python { c.body_close } else { d.line_start(d.line_of(c.body_close)) };
    edits.push(Edit { start: end, end, text: fwd });
    let (from, to) = match fam {
        Family::Python => ("super().", format!("self.{field}.")),
        Family::Ts | Family::Js => ("super.", format!("this.{field}.")),
        Family::CSharp => ("base.", format!("{field}.")),
        Family::Php => ("parent::", format!("$this->{field}->")),
        _ => ("super.", format!("{field}.")),
    };
    let body = &text[c.body_open..c.body_close];
    let mut i = 0;
    while let Some(j) = body[i..].find(from) {
        let at = c.body_open + i + j;
        edits.push(Edit { start: at, end: at + from.len(), text: to.clone() });
        i += j + from.len();
    }
    let mut warnings =
        vec![format!("{} no longer is a {short}; code that relies on that type needs an adapter or interface", c.name)];
    if matches!(fam, Family::Java | Family::Ts | Family::Js | Family::Kotlin)
        && (body.contains("super(") || fam == Family::Kotlin && text[hs..he].contains('('))
    {
        warnings.push("the super constructor call was not rewritten; pass its arguments to the delegate".into());
    }
    edits.sort_by_key(|e| std::cmp::Reverse(e.start));
    edits.dedup_by(|a, b| a.start == b.start && a.end == b.end && a.text.is_empty() && b.text.is_empty());
    edits.sort_by_key(|e| e.start);
    Ok(Refactoring { edits, cursor: None, warnings })
}

pub fn type_migration(lang: &Language, text: &str, offset: usize, new_type: &str) -> Result<Refactoring, String> {
    let d = Doc::new(lang, text);
    let colon_style =
        matches!(d.fam, Family::Ts | Family::Kotlin | Family::Rust | Family::Python | Family::Swift | Family::Scala);
    let go_style = d.fam == Family::Go;
    let word = |i: usize| -> (usize, usize) {
        let b = text.as_bytes();
        let is_w = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
        let mut s = i.min(text.len());
        while s > 0 && is_w(b[s - 1]) {
            s -= 1;
        }
        let mut e = i.min(text.len());
        while e < b.len() && is_w(b[e]) {
            e += 1;
        }
        (s, e)
    };
    let (ns, ne) = word(offset);
    let name = &text[ns..ne];
    if name.is_empty() {
        return Err("put the cursor on a variable, field or parameter".into());
    }
    let ty_pat = r"[\w.:]+(?:<[^;=(){}]*?>)?(?:\[\])*\??";
    let decl_re = |n: &str| -> regex::Regex {
        let n = regex::escape(n);
        if colon_style {
            regex::Regex::new(&format!(r"\b{n}\s*:\s*(&(?:mut\s+)?)?(?P<ty>{ty_pat})")).unwrap()
        } else if go_style {
            regex::Regex::new(&format!(r"\b{n}\s+(?P<ty>\*?{ty_pat})")).unwrap()
        } else {
            regex::Regex::new(&format!(r"(?P<ty>{ty_pat})\s+{n}\s*[=;,)\n]")).unwrap()
        }
    };
    let skip_kw = ["return", "new", "else", "case", "throw", "yield", "await", "in", "is", "as"];
    let first = decl_re(name)
        .captures_iter(text)
        .map(|c| c.name("ty").unwrap())
        .find(|m| !skip_kw.contains(&m.as_str()))
        .ok_or(format!("could not find the declared type of {name}"))?;
    let old = first.as_str().to_string();
    let mut edits: Vec<Edit> = Vec::new();
    let mut done = std::collections::HashSet::new();
    let mut work = vec![name.to_string()];
    let mut migrated = Vec::new();
    while let Some(n) = work.pop() {
        if !done.insert(n.clone()) || done.len() > 50 {
            continue;
        }
        for c in decl_re(&n).captures_iter(text) {
            let m = c.name("ty").unwrap();
            if m.as_str() == old {
                edits.push(Edit { start: m.start(), end: m.end(), text: new_type.to_string() });
            }
        }
        migrated.push(n.clone());
        let esc = regex::escape(&n);
        let assign = if colon_style {
            regex::Regex::new(&format!(
                r"\b(?:val|var|let|const|let\s+mut)?\s*(?P<v>\w+)\s*:\s*{}\s*=\s*{esc}\s*[;\n,)]",
                regex::escape(&old)
            ))
            .unwrap()
        } else if go_style {
            regex::Regex::new(&format!(r"\bvar\s+(?P<v>\w+)\s+{}\s*=\s*{esc}\b", regex::escape(&old))).unwrap()
        } else {
            regex::Regex::new(&format!(r"{}\s+(?P<v>\w+)\s*=\s*{esc}\s*[;,)]", regex::escape(&old))).unwrap()
        };
        for c in assign.captures_iter(text) {
            work.push(c["v"].to_string());
        }
        let ret = regex::Regex::new(&format!(r"\breturn\s+{esc}\s*[;\n}}]")).unwrap();
        for m in ret.find_iter(text) {
            let line = d.line_of(m.start());
            let Some((_, f)) = d.enclosing(line, &[SymKind::Function, SymKind::Method]) else { continue };
            let hs = d.line_start(f.line as usize);
            let he = text[hs..].find('{').map_or(d.line_end(f.line as usize), |i| hs + i);
            let header = &text[hs..he];
            let at = if colon_style || go_style {
                let close = header.rfind(')').unwrap_or(0);
                header[close..].find(&old).map(|i| hs + close + i)
            } else {
                header.find(&format!("{old} {}", f.name)).map(|i| hs + i)
            };
            if let Some(a) = at
                && !edits.iter().any(|e| e.start == a)
            {
                edits.push(Edit { start: a, end: a + old.len(), text: new_type.to_string() });
                migrated.push(format!("{}()", f.name));
            }
        }
    }
    edits.sort_by_key(|e| e.start);
    edits.dedup_by_key(|e| e.start);
    if edits.is_empty() {
        return Err(format!("nothing to migrate from {old}"));
    }
    Ok(Refactoring {
        edits,
        cursor: None,
        warnings: vec![format!(
            "migrated {old} → {new_type}: {}; check conversions at call sites",
            migrated.join(", ")
        )],
    })
}

#[cfg(test)]
mod tests {
    use super::super::refactor::apply;
    use super::*;

    fn lang(id: &str) -> &'static Language {
        crate::lang::by_id(id).unwrap()
    }

    #[test]
    fn args_by_language() {
        assert_eq!(call_args(Family::Java, "public int add(final int a, List<String> b)"), vec!["a", "b"]);
        assert_eq!(
            call_args(Family::Python, "def f(self, a, b: int = 2, *args, c, **kw)"),
            vec!["a", "b", "*args", "c=c", "**kw"]
        );
        assert_eq!(call_args(Family::Ts, "save(item: Item, opts?: Options)"), vec!["item", "opts"]);
        assert_eq!(call_args(Family::Kotlin, "fun f(a: Int, vararg xs: String)"), vec!["a", "*xs"]);
    }

    #[test]
    fn extracts_delegate_java() {
        let src = "class Shop {\n    private int n;\n\n    public int total(int a, int b) {\n        return a + b;\n    }\n\n    public void log(String m) {\n        System.out.println(m);\n    }\n}\n";
        let (r, cls) = extract_delegate(
            lang("java"),
            src,
            src.find("total").unwrap(),
            "Calc",
            "calc",
            &["total".into(), "log".into()],
        )
        .unwrap();
        let out = apply(src, &r.edits);
        assert!(out.contains("private final Calc calc = new Calc();"));
        assert!(out.contains("return calc.total(a, b);"));
        assert!(out.contains("        calc.log(m);\n"));
        assert!(cls.starts_with("public class Calc {"));
    }

    #[test]
    fn replaces_inheritance_python() {
        let base = "class Base:\n    def hello(self, name):\n        return name\n\n    def bye(self):\n        pass\n";
        let src = "class Child(Base):\n    def bye(self):\n        super().bye()\n";
        let r = replace_inheritance(lang("python"), src, 20, lang("python"), base, "base").unwrap();
        let out = apply(src, &r.edits);
        assert!(out.starts_with("class Child:\n"), "{out}");
        assert!(out.contains("self.base = Base()"), "{out}");
        assert!(out.contains("self.base.bye()"), "{out}");
        assert!(out.contains("def hello(self, name):\n        return self.base.hello(name)"), "{out}");
    }

    #[test]
    fn migrates_types() {
        let src = "class A {\n    int count(int n) {\n        int total = n;\n        int copy = total;\n        return copy;\n    }\n}\n";
        let r = type_migration(lang("java"), src, src.find("n) {").unwrap(), "long").unwrap();
        let out = apply(src, &r.edits);
        assert_eq!(
            out,
            "class A {\n    long count(long n) {\n        long total = n;\n        long copy = total;\n        return copy;\n    }\n}\n"
        );
        let ts = "function f(a: number): number {\n  const b: number = a;\n  return b;\n}\n";
        let r = type_migration(lang("typescript"), ts, 11, "bigint").unwrap();
        assert_eq!(apply(ts, &r.edits), "function f(a: bigint): bigint {\n  const b: bigint = a;\n  return b;\n}\n");
    }
}
