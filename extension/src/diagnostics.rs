//! Compiler and runtime output turned into problems: file, line, column, severity, stack frames, and a plain-English
//! explanation of common errors.

use regex::Regex;
use std::path::PathBuf;
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
    Note,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct Diagnostic {
    pub severity: Severity,
    pub file: Option<PathBuf>,
    pub line: usize,
    pub column: usize,
    pub code: Option<String>,
    pub message: String,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct StackFrame {
    pub function: String,
    pub file: PathBuf,
    pub line: usize,
}

fn re(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).expect("valid regex"))
}

fn severity(word: &str) -> Severity {
    let w = word.to_ascii_lowercase();
    if w.contains("warn") {
        Severity::Warning
    } else if w.contains("note") || w.contains("help") || w.contains("info") {
        Severity::Note
    } else {
        Severity::Error
    }
}

pub fn parse(output: &str) -> Vec<Diagnostic> {
    static RUST_HEAD: OnceLock<Regex> = OnceLock::new();
    static RUST_LOC: OnceLock<Regex> = OnceLock::new();
    static GNU: OnceLock<Regex> = OnceLock::new();
    static MSBUILD: OnceLock<Regex> = OnceLock::new();
    static JAVAC: OnceLock<Regex> = OnceLock::new();
    static PY_FILE: OnceLock<Regex> = OnceLock::new();
    static PY_ERR: OnceLock<Regex> = OnceLock::new();
    static KOTLIN: OnceLock<Regex> = OnceLock::new();

    let rust_head = re(&RUST_HEAD, r"^(error|warning)(?:\[(E\d{4})\])?: (.+)$");
    let rust_loc = re(&RUST_LOC, r"^\s*--> (.+?):(\d+):(\d+)$");
    let gnu =
        re(&GNU, r"^(.+?):(\d+):(?:(\d+):)?\s*(fatal error|error|warning|note)\s*(?:\[?([A-Za-z]+\d+)\]?)?:?\s*(.+)$");
    let msbuild = re(&MSBUILD, r"^(.+?)\((\d+),(\d+)\):\s*(error|warning)\s+([A-Z]+\d+):\s*(.+)$");
    let javac = re(&JAVAC, r"^(.+?\.java):(\d+):\s*(error|warning):\s*(.+)$");
    let py_file = re(&PY_FILE, r#"^\s*File "(.+?)", line (\d+)"#);
    let py_err = re(&PY_ERR, r"^([A-Za-z_]+(?:Error|Exception|Warning|Interrupt|Exit)): ?(.*)$");
    let kotlin = re(&KOTLIN, r"^([ewi]): (?:file://)?(.+?):(\d+):(\d+) (.+)$");

    let mut out = Vec::new();
    let mut pending_rust: Option<Diagnostic> = None;
    let mut last_py: Option<(PathBuf, usize)> = None;

    for line in output.lines() {
        if let Some(c) = rust_head.captures(line) {
            if let Some(d) = pending_rust.take() {
                out.push(d);
            }
            if c[3].starts_with("aborting due to") || c[3].contains("generated") && c[3].contains("warning") {
                continue;
            }
            pending_rust = Some(Diagnostic {
                severity: severity(&c[1]),
                file: None,
                line: 0,
                column: 0,
                code: c.get(2).map(|m| m.as_str().to_string()),
                message: c[3].to_string(),
            });
            continue;
        }
        if let Some(c) = rust_loc.captures(line) {
            if let Some(mut d) = pending_rust.take() {
                d.file = Some(PathBuf::from(&c[1]));
                d.line = c[2].parse().unwrap_or(0);
                d.column = c[3].parse().unwrap_or(0);
                out.push(d);
            }
            continue;
        }
        if let Some(c) = msbuild.captures(line) {
            out.push(Diagnostic {
                severity: severity(&c[4]),
                file: Some(PathBuf::from(&c[1])),
                line: c[2].parse().unwrap_or(0),
                column: c[3].parse().unwrap_or(0),
                code: Some(c[5].to_string()),
                message: c[6].to_string(),
            });
            continue;
        }
        if let Some(c) = javac.captures(line) {
            out.push(Diagnostic {
                severity: severity(&c[3]),
                file: Some(PathBuf::from(&c[1])),
                line: c[2].parse().unwrap_or(0),
                column: 0,
                code: None,
                message: c[4].to_string(),
            });
            continue;
        }
        if let Some(c) = kotlin.captures(line) {
            out.push(Diagnostic {
                severity: match &c[1] {
                    "w" => Severity::Warning,
                    "i" => Severity::Note,
                    _ => Severity::Error,
                },
                file: Some(PathBuf::from(&c[2])),
                line: c[3].parse().unwrap_or(0),
                column: c[4].parse().unwrap_or(0),
                code: None,
                message: c[5].to_string(),
            });
            continue;
        }
        if let Some(c) = gnu.captures(line)
            && (!c[1].contains(' ') || c[1].contains('/') || c[1].contains('\\'))
        {
            out.push(Diagnostic {
                severity: severity(&c[4]),
                file: Some(PathBuf::from(&c[1])),
                line: c[2].parse().unwrap_or(0),
                column: c.get(3).and_then(|m| m.as_str().parse().ok()).unwrap_or(0),
                code: c.get(5).map(|m| m.as_str().to_string()),
                message: c[6].to_string(),
            });
            continue;
        }
        if let Some(c) = py_file.captures(line) {
            last_py = Some((PathBuf::from(&c[1]), c[2].parse().unwrap_or(0)));
            continue;
        }
        if let Some(c) = py_err.captures(line) {
            let (file, line_no) = last_py.take().map(|(f, l)| (Some(f), l)).unwrap_or((None, 0));
            out.push(Diagnostic {
                severity: if c[1].ends_with("Warning") { Severity::Warning } else { Severity::Error },
                file,
                line: line_no,
                column: 0,
                code: Some(c[1].to_string()),
                message: c[2].to_string(),
            });
        }
    }
    if let Some(d) = pending_rust {
        out.push(d);
    }
    out
}

pub fn stack_trace(output: &str) -> Vec<StackFrame> {
    static PY: OnceLock<Regex> = OnceLock::new();
    static JS: OnceLock<Regex> = OnceLock::new();
    static JAVA: OnceLock<Regex> = OnceLock::new();
    static RUST_PANIC: OnceLock<Regex> = OnceLock::new();
    static RUST_BT: OnceLock<Regex> = OnceLock::new();
    static GDB: OnceLock<Regex> = OnceLock::new();
    static GO: OnceLock<Regex> = OnceLock::new();
    let py = re(&PY, r#"^\s*File "(.+?)", line (\d+), in (.+)$"#);
    let js = re(&JS, r"^\s*at (?:(.+?) \()?(?:file://)?(.+?):(\d+):\d+\)?$");
    let java = re(&JAVA, r"^\s*at ([\w$.<>]+)\(([\w$]+\.(?:java|kt|scala)):(\d+)\)$");
    let rust_panic = re(&RUST_PANIC, r"panicked at (.+?):(\d+):\d+");
    let rust_bt = re(&RUST_BT, r"^\s*at (.+?):(\d+):\d+$");
    let gdb = re(&GDB, r"^#\d+\s+(?:0x[0-9a-f]+ in )?(.+?) \(.*\) at (.+?):(\d+)$");
    let go = re(&GO, r"^\s+(/.+?\.go):(\d+)");

    let mut frames = Vec::new();
    let mut last_fn = String::new();
    for line in output.lines() {
        let frame = if let Some(c) = py.captures(line) {
            Some((c[3].to_string(), c[1].to_string(), &c[2]).to_owned_frame())
        } else if let Some(c) = java.captures(line) {
            Some((c[1].to_string(), c[2].to_string(), &c[3]).to_owned_frame())
        } else if let Some(c) = gdb.captures(line) {
            Some((c[1].to_string(), c[2].to_string(), &c[3]).to_owned_frame())
        } else if let Some(c) = rust_panic.captures(line) {
            Some(("panic".to_string(), c[1].to_string(), &c[2]).to_owned_frame())
        } else if let Some(c) = rust_bt.captures(line) {
            Some((std::mem::take(&mut last_fn), c[1].to_string(), &c[2]).to_owned_frame())
        } else if let Some(c) = go.captures(line) {
            Some((std::mem::take(&mut last_fn), c[1].to_string(), &c[2]).to_owned_frame())
        } else if let Some(c) = js.captures(line) {
            let func = c.get(1).map(|m| m.as_str().to_string()).unwrap_or_else(|| "<anonymous>".into());
            if c[2].starts_with("node:") { None } else { Some((func, c[2].to_string(), &c[3]).to_owned_frame()) }
        } else {
            let t = line.trim();
            if !t.is_empty() {
                last_fn = t.trim_start_matches(|c: char| c.is_ascii_digit() || c == ':' || c == ' ').to_string();
            }
            None
        };
        frames.extend(frame);
    }
    frames
}

trait ToFrame {
    fn to_owned_frame(self) -> StackFrame;
}

impl ToFrame for (String, String, &str) {
    fn to_owned_frame(self) -> StackFrame {
        StackFrame { function: self.0, file: PathBuf::from(self.1), line: self.2.parse().unwrap_or(0) }
    }
}

pub fn explain(d: &Diagnostic) -> String {
    let code = d.code.as_deref().unwrap_or("");
    let msg = d.message.to_lowercase();
    let known: &[(&str, &str, &str)] = &[
        (
            "E0382",
            "",
            "You used a value after it was moved. In Rust, assigning or passing a non-Copy value hands ownership away. Fix: pass a reference (&x), call .clone(), or restructure so the value is used before it is moved.",
        ),
        (
            "E0502",
            "",
            "You borrowed something mutably while it was already borrowed (or the reverse). Only one &mut OR any number of & can exist at once. Fix: end the first borrow earlier, e.g. copy the value you need into a local first.",
        ),
        (
            "E0499",
            "",
            "Two mutable borrows of the same value are alive at once. Fix: split the work into separate scopes or use indices instead of references.",
        ),
        (
            "E0308",
            "",
            "The types don't match: the compiler expected one type and found another. Read the 'expected X, found Y' note and convert (e.g. .to_string(), as i64, Some(x), ?).",
        ),
        (
            "E0425",
            "",
            "A name is used that doesn't exist in this scope. Check for typos, a missing `let`, or a missing `use` import.",
        ),
        (
            "E0433",
            "",
            "A path/module could not be resolved. Add the missing `use` statement or add the crate to Cargo.toml.",
        ),
        (
            "E0599",
            "",
            "The method doesn't exist for this type. Check the type (hover it), whether a trait needs importing with `use`, or whether you need to unwrap an Option/Result first.",
        ),
        (
            "E0106",
            "",
            "A reference is missing a lifetime. Usually return an owned value (String instead of &str), or add a lifetime parameter like fn f<'a>(x: &'a str) -> &'a str.",
        ),
        (
            "E0277",
            "",
            "A type doesn't implement a trait that is required here (e.g. Display, Send, Copy). Derive or implement the trait, or use a different type.",
        ),
        (
            "",
            "cannot find symbol",
            "Java can't find this name. Check spelling, imports, and that the class/method is public and compiled.",
        ),
        (
            "",
            "undefined reference to",
            "Linker error: something was declared but its implementation wasn't linked. Add the missing .c/.cpp file or library (-lname) to the build.",
        ),
        (
            "",
            "was not declared in this scope",
            "C/C++: the name isn't visible here. Include the right header or declare it before use.",
        ),
        (
            "",
            "implicit declaration of function",
            "C: the function is used before being declared. Include its header or add a prototype above.",
        ),
        ("", "expected ';'", "A statement is missing its semicolon, usually at the end of the line above this one."),
        (
            "",
            "segmentation fault",
            "The program accessed memory it doesn't own: a null/dangling pointer or an out-of-bounds index. Run 'Debug' to see the exact line.",
        ),
        ("NameError", "", "Python doesn't know this name. It's misspelled, used before assignment, or not imported."),
        (
            "TypeError",
            "",
            "An operation got a value of the wrong type (e.g. adding str + int, calling None). Check what the variable actually holds; print(type(x)) helps.",
        ),
        (
            "AttributeError",
            "",
            "The object doesn't have that attribute or method. Often the value is None or a different type than you think.",
        ),
        ("IndexError", "", "You accessed a list position that doesn't exist. Lists start at 0 and end at len(x) - 1."),
        ("KeyError", "", "The dictionary doesn't contain that key. Use d.get(key) or check `if key in d` first."),
        (
            "ModuleNotFoundError",
            "",
            "The module isn't installed or isn't on the path. Install it (pip install <name>) inside the project's virtual environment.",
        ),
        ("ImportError", "", "Import failed: wrong name, circular import, or missing package."),
        (
            "IndentationError",
            "",
            "Python indentation is inconsistent. Use 4 spaces everywhere and don't mix tabs and spaces.",
        ),
        (
            "SyntaxError",
            "",
            "The code isn't valid syntax here, often a missing ':' ')' or quote on this line or the one above.",
        ),
        ("ZeroDivisionError", "", "Division by zero. Guard the divisor with an if-check."),
        ("RecursionError", "", "A function calls itself too deeply: the base case is missing or never reached."),
        ("CS0103", "", "C#: the name doesn't exist in this context. Check spelling or add the using directive."),
        ("CS0246", "", "C#: the type or namespace wasn't found. Add a using directive or a NuGet package reference."),
        (
            "TS2322",
            "",
            "TypeScript: the value's type isn't assignable to the declared type. Adjust the type annotation or convert the value.",
        ),
        ("TS2339", "", "TypeScript: the property doesn't exist on this type. Narrow the type or extend the interface."),
        ("TS2304", "", "TypeScript: cannot find the name. Import it or install its @types package."),
        ("", "declared and not used", "Go refuses unused variables. Use it or replace the name with _."),
        ("", "imported and not used", "Go refuses unused imports. Remove the import or use the package."),
        (
            "",
            "undefined:",
            "Go: the name isn't defined in this package. Check spelling, capitalization (exported names start uppercase), and imports.",
        ),
        (
            "",
            "nullpointerexception",
            "Something was null when a method was called on it. Check the variable on this line and where it was assigned.",
        ),
        (
            "",
            "is not defined",
            "JavaScript: this variable isn't declared in scope. Declare it with let/const or import it.",
        ),
        (
            "",
            "cannot read properties of undefined",
            "JavaScript: you accessed a property on something that is undefined. Use optional chaining (a?.b) or check where the value comes from.",
        ),
        (
            "",
            "unused",
            "Something is declared but never used. Remove it, or prefix the name with _ to silence the warning if intentional.",
        ),
        ("", "mismatched types", "The types don't match. Read the expected vs found types and convert one of them."),
    ];
    for (k_code, k_msg, text) in known {
        let code_hit = !k_code.is_empty() && code.eq_ignore_ascii_case(k_code);
        let msg_hit = !k_msg.is_empty() && msg.contains(k_msg);
        if code_hit || msg_hit {
            return text.to_string();
        }
    }
    let lang_hint = if code.starts_with('E') && code.len() == 5 {
        format!(" For the full Rust explanation run: rustc --explain {code}")
    } else {
        String::new()
    };
    format!(
        "Cascade IDE has no built-in explanation for this yet. Read the message from left to right: it names what the tool expected and what it found at the highlighted line. Search the exact message together with the language name for a detailed answer.{lang_hint}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_rustc() {
        let out = "error[E0382]: borrow of moved value: `v`\n  --> src/main.rs:5:20\n   |\nerror: aborting due to 1 previous error";
        let d = parse(out);
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].code.as_deref(), Some("E0382"));
        assert_eq!(d[0].line, 5);
        assert!(explain(&d[0]).contains("moved"));
    }

    #[test]
    fn parses_gcc_tsc_python() {
        let d = parse("main.c:3:5: error: expected ';' before 'return'");
        assert_eq!((d[0].line, d[0].column, d[0].severity), (3, 5, Severity::Error));
        let d = parse("src/app.ts(10,7): error TS2322: Type 'string' is not assignable to type 'number'.");
        assert_eq!(d[0].code.as_deref(), Some("TS2322"));
        let d = parse(
            "Traceback (most recent call last):\n  File \"a.py\", line 2, in <module>\n    print(x)\nNameError: name 'x' is not defined",
        );
        assert_eq!(d[0].line, 2);
        assert_eq!(d[0].code.as_deref(), Some("NameError"));
    }

    #[test]
    fn parses_stack_traces() {
        let f = stack_trace("  File \"a.py\", line 7, in run\n");
        assert_eq!((f[0].function.as_str(), f[0].line), ("run", 7));
        let f = stack_trace("thread 'main' panicked at src/main.rs:4:5:\nboom");
        assert_eq!(f[0].line, 4);
        let f = stack_trace("    at com.x.Main.go(Main.java:12)");
        assert_eq!(f[0].file, PathBuf::from("Main.java"));
    }
}
