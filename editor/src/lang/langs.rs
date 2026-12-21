//! The editor's built-in language table: file names, comments, brackets, auto-closing pairs, indent rules and a
//! few snippets per language. All of it is written here; nothing is loaded from outside.

use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Pair {
    pub open: String,
    pub close: String,
    #[serde(default)]
    pub not_in: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct OnEnterRule {
    pub before: Option<String>,
    pub after: Option<String>,
    pub previous_line: Option<String>,
    pub indent: String,
    #[serde(default)]
    pub append: String,
    #[serde(default)]
    pub remove: usize,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Config {
    pub line_comment: Option<String>,
    pub block_comment: Option<(String, String)>,
    #[serde(default)]
    pub brackets: Vec<(String, String)>,
    #[serde(default)]
    pub auto_closing: Vec<Pair>,
    #[serde(default)]
    pub surrounding: Vec<Pair>,
    pub word_pattern: Option<String>,
    pub increase_indent: Option<String>,
    pub decrease_indent: Option<String>,
    #[serde(default)]
    pub on_enter: Vec<OnEnterRule>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Snippet {
    pub name: String,
    pub prefixes: Vec<String>,
    pub body: String,
    #[serde(default)]
    pub description: String,
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub id: String,
    pub name: String,
    pub extensions: Vec<String>,
    pub filenames: Vec<String>,
    pub config: Config,
    pub snippets: Vec<Snippet>,
}

/// How a family of languages is edited.
#[derive(Clone, Copy)]
enum Family {
    /// Braces, brackets and parentheses; indent after an opening one.
    Braces,
    /// Like `Braces`, plus backtick strings.
    Script,
    /// Indent after a line ending in `:`.
    Colon,
    /// Tags.
    Markup,
    /// No indent rules.
    Plain,
}

fn pair(open: &str, close: &str, quote: bool) -> Pair {
    Pair {
        open: open.into(),
        close: close.into(),
        not_in: if quote { vec!["string".into(), "comment".into()] } else { Vec::new() },
    }
}

fn config(family: Family, line: Option<&str>, block: Option<(&str, &str)>) -> Config {
    let mut brackets: Vec<(String, String)> =
        [("{", "}"), ("[", "]"), ("(", ")")].iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
    let mut closing = vec![pair("{", "}", false), pair("[", "]", false), pair("(", ")", false), pair("\"", "\"", true)];
    let (increase, decrease) = match family {
        Family::Braces | Family::Script => (Some(r"[\{\[\(][^\}\]\)]*$"), Some(r"^\s*[\}\]\)]")),
        Family::Colon => (Some(r":\s*(#.*)?$"), None),
        Family::Markup => (
            Some(r"<(?!(?:area|base|br|col|embed|hr|img|input|link|meta|source|track|wbr)\b)([\w-]+)[^/>]*>\s*$"),
            Some(r"^\s*</"),
        ),
        Family::Plain => (None, None),
    };
    match family {
        Family::Script => closing.extend([pair("'", "'", true), pair("`", "`", true)]),
        Family::Braces | Family::Colon => closing.push(pair("'", "'", true)),
        Family::Markup => {
            brackets.push(("<".into(), ">".into()));
            closing.push(pair("'", "'", true));
        }
        Family::Plain => {}
    }
    let surrounding = closing.iter().map(|p| pair(&p.open, &p.close, false)).collect();
    Config {
        line_comment: line.map(str::to_string),
        block_comment: block.map(|(a, b)| (a.to_string(), b.to_string())),
        brackets,
        auto_closing: closing,
        surrounding,
        word_pattern: None,
        increase_indent: increase.map(str::to_string),
        decrease_indent: decrease.map(str::to_string),
        on_enter: Vec::new(),
    }
}

fn s(prefix: &str, name: &str, body: &str) -> Snippet {
    Snippet { name: name.into(), prefixes: vec![prefix.into()], body: body.into(), description: name.into() }
}

fn snippets(id: &str) -> Vec<Snippet> {
    match id {
        "rust" => vec![
            s("fn", "Function", "fn ${1:name}(${2}) ${3:-> ${4:()} }{\n\t$0\n}"),
            s("test", "Test", "#[test]\nfn ${1:name}() {\n\t$0\n}"),
            s("impl", "Impl block", "impl ${1:Type} {\n\t$0\n}"),
            s("match", "Match", "match ${1:value} {\n\t${2:pattern} => $0,\n}"),
            s("struct", "Struct", "struct ${1:Name} {\n\t$0\n}"),
        ],
        "python" => vec![
            s("def", "Function", "def ${1:name}(${2}):\n\t${0:pass}"),
            s("class", "Class", "class ${1:Name}:\n\tdef __init__(self${2}):\n\t\t${0:pass}"),
            s("main", "Main guard", "if __name__ == \"__main__\":\n\t${0:main()}"),
            s("for", "For loop", "for ${1:item} in ${2:items}:\n\t$0"),
            s("with", "With block", "with ${1:open(path)} as ${2:f}:\n\t$0"),
        ],
        "javascript" | "javascriptreact" | "typescript" | "typescriptreact" => vec![
            s("fn", "Function", "function ${1:name}(${2}) {\n\t$0\n}"),
            s("af", "Arrow function", "(${1}) => {\n\t$0\n}"),
            s("for", "For of", "for (const ${1:item} of ${2:items}) {\n\t$0\n}"),
            s("try", "Try/catch", "try {\n\t$1\n} catch (${2:error}) {\n\t$0\n}"),
            s("imp", "Import", "import { $2 } from \"${1:module}\";"),
            s("log", "Log", "console.log($0);"),
        ],
        "go" => vec![
            s("func", "Function", "func ${1:name}(${2}) ${3}{\n\t$0\n}"),
            s("iferr", "Error check", "if err != nil {\n\treturn ${1:err}\n}"),
            s("for", "Range loop", "for ${1:_}, ${2:v} := range ${3:items} {\n\t$0\n}"),
            s("test", "Test", "func Test${1:Name}(t *testing.T) {\n\t$0\n}"),
        ],
        "c" | "cpp" | "cuda-cpp" | "objective-c" | "objective-cpp" => vec![
            s("main", "Main", "int main(int argc, char **argv) {\n\t$0\n\treturn 0;\n}"),
            s("for", "For loop", "for (${1:int} ${2:i} = 0; $2 < ${3:n}; $2++) {\n\t$0\n}"),
            s("inc", "Include", "#include <${1:stdio.h}>"),
            s("guard", "Include guard", "#ifndef ${1:NAME_H}\n#define $1\n\n$0\n\n#endif"),
        ],
        "java" => vec![
            s("main", "Main", "public static void main(String[] args) {\n\t$0\n}"),
            s("class", "Class", "public class ${1:Name} {\n\t$0\n}"),
            s("for", "For each", "for (${1:var} ${2:item} : ${3:items}) {\n\t$0\n}"),
            s("sout", "Print", "System.out.println($0);"),
        ],
        "csharp" => vec![
            s("class", "Class", "public class ${1:Name}\n{\n\t$0\n}"),
            s("prop", "Property", "public ${1:int} ${2:Name} { get; set; }"),
            s("foreach", "For each", "foreach (var ${1:item} in ${2:items})\n{\n\t$0\n}"),
            s("cw", "Print", "Console.WriteLine($0);"),
        ],
        "php" => vec![
            s("fn", "Function", "function ${1:name}(${2}) {\n\t$0\n}"),
            s("class", "Class", "class ${1:Name}\n{\n\t$0\n}"),
            s("foreach", "For each", "foreach (\\$${1:items} as \\$${2:item}) {\n\t$0\n}"),
        ],
        "shellscript" => vec![
            s("sh", "Shebang", "#!/usr/bin/env bash\nset -euo pipefail\n\n$0"),
            s("if", "If", "if [[ ${1:condition} ]]; then\n\t$0\nfi"),
            s("for", "For loop", "for ${1:item} in ${2:items}; do\n\t$0\ndone"),
            s("fn", "Function", "${1:name}() {\n\t$0\n}"),
        ],
        "html" => vec![
            s(
                "html5",
                "Page",
                "<!doctype html>\n<html lang=\"${1:en}\">\n<head>\n\t<meta charset=\"utf-8\">\n\t<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\t<title>${2:Title}</title>\n</head>\n<body>\n\t$0\n</body>\n</html>",
            ),
            s("script", "Script", "<script src=\"${1}\"></script>"),
        ],
        "markdown" => vec![
            s("code", "Code block", "```${1:language}\n$0\n```"),
            s("link", "Link", "[${1:text}](${2:url})"),
            s("table", "Table", "| ${1:A} | ${2:B} |\n| --- | --- |\n| $0 |  |"),
        ],
        "sql" => vec![
            s("sel", "Select", "SELECT ${1:*}\nFROM ${2:table}\nWHERE ${3:condition};"),
            s("ins", "Insert", "INSERT INTO ${1:table} (${2:columns})\nVALUES (${3:values});"),
            s("ct", "Create table", "CREATE TABLE ${1:name} (\n\tid INTEGER PRIMARY KEY,\n\t$0\n);"),
        ],
        "swift" => vec![
            s("func", "Function", "func ${1:name}(${2}) ${3:-> ${4:Void} }{\n\t$0\n}"),
            s("guard", "Guard", "guard ${1:condition} else {\n\t${2:return}\n}"),
        ],
        "ruby" => vec![
            s("def", "Method", "def ${1:name}${2}\n\t$0\nend"),
            s("each", "Each", "${1:items}.each do |${2:item}|\n\t$0\nend"),
        ],
        "lua" => vec![
            s("fn", "Function", "local function ${1:name}(${2})\n\t$0\nend"),
            s("for", "For pairs", "for ${1:k}, ${2:v} in pairs(${3:t}) do\n\t$0\nend"),
        ],
        _ => Vec::new(),
    }
}

#[rustfmt::skip]
fn table() -> Vec<Entry> {
    use Family::*;
    let slash = (Some("//"), Some(("/*", "*/")));
    let rows: &[(&str, &str, &[&str], &[&str], Family, (Option<&str>, Option<(&str, &str)>))] = &[
        ("bat", "Batch", &[".bat", ".cmd"], &[], Plain, (Some("REM "), None)),
        ("c", "C", &[".c", ".h", ".i"], &[], Braces, slash),
        ("clojure", "Clojure", &[".clj", ".cljs", ".cljc", ".edn"], &[], Plain, (Some(";;"), None)),
        ("coffeescript", "CoffeeScript", &[".coffee", ".cson"], &[], Colon, (Some("#"), Some(("###", "###")))),
        ("cpp", "C++", &[".cpp", ".cc", ".cxx", ".hpp", ".hh", ".hxx", ".cppm", ".ixx", ".ipp", ".tpp", ".inl"], &[], Braces, slash),
        ("csharp", "C#", &[".cs", ".csx", ".cake"], &[], Braces, slash),
        ("css", "CSS", &[".css"], &[], Braces, (None, Some(("/*", "*/")))),
        ("cuda-cpp", "CUDA C++", &[".cu", ".cuh"], &[], Braces, slash),
        ("dart", "Dart", &[".dart"], &[], Braces, slash),
        ("diff", "Diff", &[".diff", ".patch", ".rej"], &[], Plain, (None, None)),
        ("dockerfile", "Dockerfile", &[".dockerfile", ".containerfile"], &["Dockerfile", "Containerfile"], Plain, (Some("#"), None)),
        ("dotenv", "Environment", &[".env"], &[".env", ".env.local", ".flaskenv"], Plain, (Some("#"), None)),
        ("fsharp", "F#", &[".fs", ".fsi", ".fsx"], &[], Plain, (Some("//"), Some(("(*", "*)")))),
        ("go", "Go", &[".go"], &[], Braces, slash),
        ("groovy", "Groovy", &[".groovy", ".gvy", ".gradle"], &["Jenkinsfile"], Braces, slash),
        ("handlebars", "Handlebars", &[".handlebars", ".hbs"], &[], Markup, (None, Some(("{{!--", "--}}")))),
        ("hlsl", "HLSL", &[".hlsl", ".hlsli", ".fx", ".fxh"], &[], Braces, slash),
        ("html", "HTML", &[".html", ".htm", ".shtml", ".xhtml"], &[], Markup, (None, Some(("<!--", "-->")))),
        ("ini", "INI", &[".ini"], &[], Plain, (Some(";"), None)),
        ("jade", "Pug", &[".pug", ".jade"], &[], Plain, (Some("//-"), None)),
        ("java", "Java", &[".java"], &[], Braces, slash),
        ("javascript", "JavaScript", &[".js", ".mjs", ".cjs", ".es6"], &["jakefile"], Script, slash),
        ("javascriptreact", "JavaScript JSX", &[".jsx"], &[], Script, slash),
        ("json", "JSON", &[".json", ".webmanifest"], &["composer.lock"], Braces, slash),
        ("jsonc", "JSON with Comments", &[".jsonc", ".eslintrc"], &["tsconfig.json", "jsconfig.json", "settings.json"], Braces, slash),
        ("jsonl", "JSON Lines", &[".jsonl", ".ndjson"], &[], Braces, slash),
        ("julia", "Julia", &[".jl"], &[], Plain, (Some("#"), Some(("#=", "=#")))),
        ("latex", "LaTeX", &[".tex", ".ltx"], &[], Plain, (Some("%"), None)),
        ("less", "Less", &[".less"], &[], Braces, slash),
        ("lua", "Lua", &[".lua"], &[], Plain, (Some("--"), Some(("--[[", "]]")))),
        ("makefile", "Makefile", &[".mk", ".mak"], &["Makefile", "makefile", "GNUmakefile"], Colon, (Some("#"), None)),
        ("markdown", "Markdown", &[".md", ".markdown", ".mkd"], &[], Plain, (None, Some(("<!--", "-->")))),
        ("objective-c", "Objective-C", &[".m"], &[], Braces, slash),
        ("objective-cpp", "Objective-C++", &[".mm"], &[], Braces, slash),
        ("perl", "Perl", &[".pl", ".pm", ".t"], &[], Braces, (Some("#"), None)),
        ("php", "PHP", &[".php", ".phtml"], &[], Braces, slash),
        ("powershell", "PowerShell", &[".ps1", ".psm1", ".psd1"], &[], Braces, (Some("#"), Some(("<#", "#>")))),
        ("properties", "Properties", &[".properties", ".conf", ".cfg"], &["gitconfig", ".gitconfig"], Plain, (Some("#"), None)),
        ("python", "Python", &[".py", ".pyw", ".pyi"], &["SConstruct", "SConscript"], Colon, (Some("#"), Some(("\"\"\"", "\"\"\"")))),
        ("r", "R", &[".r", ".rprofile"], &[], Braces, (Some("#"), None)),
        ("raku", "Raku", &[".raku", ".rakumod", ".rakutest"], &[], Braces, (Some("#"), None)),
        ("razor", "Razor", &[".cshtml", ".razor"], &[], Markup, (None, Some(("<!--", "-->")))),
        ("restructuredtext", "reStructuredText", &[".rst"], &[], Plain, (Some(".."), None)),
        ("ruby", "Ruby", &[".rb", ".gemspec", ".rake"], &["Gemfile", "Rakefile"], Plain, (Some("#"), Some(("=begin", "=end")))),
        ("rust", "Rust", &[".rs"], &[], Braces, slash),
        ("scss", "SCSS", &[".scss"], &[], Braces, slash),
        ("shaderlab", "ShaderLab", &[".shader"], &[], Braces, slash),
        ("shellscript", "Shell Script", &[".sh", ".bash", ".zsh", ".bashrc", ".zshrc", ".profile"], &["PKGBUILD", "APKBUILD"], Plain, (Some("#"), None)),
        ("sql", "SQL", &[".sql"], &[], Braces, (Some("--"), Some(("/*", "*/")))),
        ("swift", "Swift", &[".swift"], &[], Braces, slash),
        ("tex", "TeX", &[".sty", ".cls", ".bbx", ".cbx"], &[], Plain, (Some("%"), None)),
        ("typescript", "TypeScript", &[".ts", ".cts", ".mts"], &[], Script, slash),
        ("typescriptreact", "TypeScript JSX", &[".tsx"], &[], Script, slash),
        ("vb", "Visual Basic", &[".vb", ".vbs", ".bas"], &[], Plain, (Some("'"), None)),
        ("xml", "XML", &[".xml", ".xsd", ".svg", ".plist", ".csproj", ".props", ".targets"], &[], Markup, (None, Some(("<!--", "-->")))),
        ("xsl", "XSL", &[".xsl", ".xslt"], &[], Markup, (None, Some(("<!--", "-->")))),
        ("yaml", "YAML", &[".yaml", ".yml"], &[], Colon, (Some("#"), None)),
    ];
    rows.iter()
        .map(|&(id, name, ext, files, family, (line, block))| Entry {
            id: id.into(),
            name: name.into(),
            extensions: ext.iter().map(|e| e.to_string()).collect(),
            filenames: files.iter().map(|f| f.to_string()).collect(),
            config: config(family, line, block),
            snippets: snippets(id),
        })
        .collect()
}

pub fn entries() -> &'static [Entry] {
    static E: OnceLock<Vec<Entry>> = OnceLock::new();
    E.get_or_init(table)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_is_sound() {
        let e = entries();
        assert!(e.len() > 50);
        let rust = e.iter().find(|l| l.id == "rust").unwrap();
        assert_eq!(rust.config.line_comment.as_deref(), Some("//"));
        assert!(!rust.snippets.is_empty());
        let mut ids: Vec<&str> = e.iter().map(|l| l.id.as_str()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), e.len());
    }
}
