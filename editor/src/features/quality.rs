//! Code quality rules: naming, complexity and environment problems, with suppressions and quick fixes.

use super::syntax::{Family, family};
use crate::lang::analyze::Analysis;
use crate::lang::lexer::Tok;
use crate::lang::{Language, SymKind};
use regex::Regex;
use serde::Serialize;
use std::sync::OnceLock;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Fix {
    pub title: String,
    pub start: usize,
    pub end: usize,
    pub text: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Issue {
    pub code: &'static str,
    pub category: &'static str,
    pub severity: &'static str,
    pub line: u32,
    pub col: u32,
    pub start: usize,
    pub end: usize,
    pub message: String,
    pub fix: Option<Fix>,
}

struct Rule {
    code: &'static str,
    category: &'static str,
    severity: &'static str,
    families: &'static [Family],
    pattern: &'static str,
    message: &'static str,
    in_strings: bool,
    fix: Option<&'static str>,
}

const ALL: &[Family] = &[];
use Family::*;

const RULES: &[Rule] = &[
    Rule {
        code: "secret-aws-key",
        category: "security",
        severity: "error",
        families: ALL,
        pattern: r"\b(AKIA|ASIA)[0-9A-Z]{16}\b",
        message: "Hard-coded AWS access key",
        in_strings: true,
        fix: None,
    },
    Rule {
        code: "secret-private-key",
        category: "security",
        severity: "error",
        families: ALL,
        pattern: r"-----BEGIN (?:RSA |EC |OPENSSH |DSA |PGP )?PRIVATE KEY-----",
        message: "Private key in source code",
        in_strings: true,
        fix: None,
    },
    Rule {
        code: "secret-github-token",
        category: "security",
        severity: "error",
        families: ALL,
        pattern: r"\b(gh[pousr]_[A-Za-z0-9]{36,}|github_pat_[A-Za-z0-9_]{60,})\b",
        message: "Hard-coded GitHub token",
        in_strings: true,
        fix: None,
    },
    Rule {
        code: "secret-slack-token",
        category: "security",
        severity: "error",
        families: ALL,
        pattern: r"\bxox[abprs]-[A-Za-z0-9-]{10,}\b",
        message: "Hard-coded Slack token",
        in_strings: true,
        fix: None,
    },
    Rule {
        code: "secret-stripe-key",
        category: "security",
        severity: "error",
        families: ALL,
        pattern: r"\b(sk|rk)_live_[A-Za-z0-9]{20,}\b",
        message: "Hard-coded Stripe live key",
        in_strings: true,
        fix: None,
    },
    Rule {
        code: "secret-google-key",
        category: "security",
        severity: "error",
        families: ALL,
        pattern: r"\bAIza[0-9A-Za-z_\-]{35}\b",
        message: "Hard-coded Google API key",
        in_strings: true,
        fix: None,
    },
    Rule {
        code: "secret-openai-key",
        category: "security",
        severity: "error",
        families: ALL,
        pattern: r"\bsk-(?:proj-|ant-)?[A-Za-z0-9_\-]{32,}\b",
        message: "Hard-coded API secret key",
        in_strings: true,
        fix: None,
    },
    Rule {
        code: "secret-jwt",
        category: "security",
        severity: "warning",
        families: ALL,
        pattern: r"\beyJ[A-Za-z0-9_\-]{10,}\.eyJ[A-Za-z0-9_\-]{10,}\.[A-Za-z0-9_\-]{10,}\b",
        message: "Hard-coded JSON Web Token",
        in_strings: true,
        fix: None,
    },
    Rule {
        code: "secret-password",
        category: "security",
        severity: "warning",
        families: ALL,
        pattern: r#"(?i)\b(password|passwd|pwd|secret|api_?key|access_?token|auth_?token|client_?secret)\b["']?\s*[:=]\s*["'][^"'\s$<{]{6,}["']"#,
        message: "Possible hard-coded credential; load it from the environment or a secret store",
        in_strings: true,
        fix: None,
    },
    Rule {
        code: "secret-url-credentials",
        category: "security",
        severity: "warning",
        families: ALL,
        pattern: r"\b[a-z][a-z0-9+.-]*://[^\s/:@]+:[^\s/@]{3,}@[\w.-]+",
        message: "Credentials embedded in a URL",
        in_strings: true,
        fix: None,
    },
    Rule {
        code: "unsafe-eval",
        category: "security",
        severity: "warning",
        families: &[Python, Js, Ts, Php, Ruby, Lua],
        pattern: r"(?:^|[^.\w])(eval|exec)\s*\(",
        message: "Dynamic code execution; never pass untrusted input",
        in_strings: false,
        fix: None,
    },
    Rule {
        code: "unsafe-pickle",
        category: "security",
        severity: "warning",
        families: &[Python],
        pattern: r"\b(pickle|cPickle|dill|shelve)\.loads?\s*\(",
        message: "Unpickling untrusted data can execute arbitrary code",
        in_strings: false,
        fix: None,
    },
    Rule {
        code: "unsafe-yaml-load",
        category: "security",
        severity: "warning",
        families: &[Python],
        pattern: r"\byaml\.load\s*\((?:[^()]|\([^()]*\))*\)",
        message: "yaml.load without SafeLoader can construct arbitrary objects; use yaml.safe_load",
        in_strings: false,
        fix: None,
    },
    Rule {
        code: "unsafe-shell",
        category: "security",
        severity: "warning",
        families: &[Python],
        pattern: r"\b(os\.system|os\.popen|subprocess\.\w+\([^)]*shell\s*=\s*True)",
        message: "Shell command execution; quote or avoid untrusted input (prefer argument lists)",
        in_strings: false,
        fix: None,
    },
    Rule {
        code: "unsafe-shell",
        category: "security",
        severity: "warning",
        families: &[Js, Ts],
        pattern: r"\b(child_process\.)?(exec|execSync)\s*\(\s*[`'\x22][^`'\x22]*\$\{",
        message: "Shell command built from interpolated input; use execFile with an argument list",
        in_strings: false,
        fix: None,
    },
    Rule {
        code: "unsafe-shell",
        category: "security",
        severity: "warning",
        families: &[Java],
        pattern: r"Runtime\.getRuntime\(\)\.exec\s*\(\s*[^)]*\+",
        message: "Command built by string concatenation; use ProcessBuilder with an argument list",
        in_strings: false,
        fix: None,
    },
    Rule {
        code: "unsafe-html",
        category: "security",
        severity: "warning",
        families: &[Js, Ts],
        pattern: r"\.(innerHTML|outerHTML)\s*[+]?=|document\.write\s*\(|dangerouslySetInnerHTML",
        message: "Writing raw HTML can cause XSS; escape the content or use textContent",
        in_strings: false,
        fix: None,
    },
    Rule {
        code: "sql-injection",
        category: "security",
        severity: "warning",
        families: ALL,
        pattern: r#"(?i)\b(execute|executemany|query|exec|raw|prepare|executeQuery|executeUpdate)\s*\(\s*(f["']|["'][^"']*\b(select|insert|update|delete)\b[^"']*["']\s*(\+|%|\.format))"#,
        message: "SQL built from strings; use query parameters",
        in_strings: false,
        fix: None,
    },
    Rule {
        code: "weak-hash",
        category: "security",
        severity: "info",
        families: ALL,
        pattern: r"(?i)\b(md5|sha1)\s*\(|hashlib\.(md5|sha1)\b|MessageDigest\.getInstance\(\s*\x22(MD5|SHA-?1)\x22|createHash\(\s*['\x22](md5|sha1)['\x22]",
        message: "MD5/SHA-1 are broken for security use; use SHA-256 or a password hash",
        in_strings: false,
        fix: None,
    },
    Rule {
        code: "tls-verify-off",
        category: "security",
        severity: "warning",
        families: ALL,
        pattern: r"verify\s*=\s*False|rejectUnauthorized\s*:\s*false|InsecureSkipVerify\s*:\s*true|danger_accept_invalid_certs\(\s*true|NODE_TLS_REJECT_UNAUTHORIZED",
        message: "TLS certificate verification is disabled",
        in_strings: true,
        fix: None,
    },
    Rule {
        code: "insecure-random",
        category: "security",
        severity: "info",
        families: &[Js, Ts],
        pattern: r"(?i)(token|secret|password|key|salt|nonce)\w*\s*=\s*[^;\n]*Math\.random\(",
        message: "Math.random is not cryptographically secure; use crypto.getRandomValues",
        in_strings: false,
        fix: None,
    },
    Rule {
        code: "unsafe-c-func",
        category: "security",
        severity: "warning",
        families: &[C, Cpp],
        pattern: r"\b(gets|strcpy|strcat|sprintf|vsprintf)\s*\(",
        message: "Unbounded buffer function; use the bounded variant (fgets, strncpy/strlcpy, snprintf)",
        in_strings: false,
        fix: None,
    },
    Rule {
        code: "debug-left",
        category: "bug",
        severity: "info",
        families: &[Js, Ts],
        pattern: r"(?m)^\s*debugger\s*;?\s*$",
        message: "debugger statement left in code",
        in_strings: false,
        fix: Some(""),
    },
    Rule {
        code: "debug-left",
        category: "bug",
        severity: "info",
        families: &[Python],
        pattern: r"\b(breakpoint\(\)|pdb\.set_trace\(\))",
        message: "Debugger breakpoint left in code",
        in_strings: false,
        fix: None,
    },
    Rule {
        code: "debug-left",
        category: "bug",
        severity: "info",
        families: &[Rust],
        pattern: r"\bdbg!\s*\(",
        message: "dbg! left in code",
        in_strings: false,
        fix: None,
    },
    Rule {
        code: "loose-equality",
        category: "bug",
        severity: "info",
        families: &[Js, Ts],
        pattern: r"[^=!<>]==[^=]|!=[^=]",
        message: "Loose equality coerces types; use === or !==",
        in_strings: false,
        fix: None,
    },
    Rule {
        code: "none-comparison",
        category: "bug",
        severity: "warning",
        families: &[Python],
        pattern: r"[=!]=\s*None\b",
        message: "Compare with None using `is` / `is not`",
        in_strings: false,
        fix: None,
    },
    Rule {
        code: "bool-comparison",
        category: "style",
        severity: "info",
        families: ALL,
        pattern: r"[=!]==?\s*(true|false|True|False)\b",
        message: "Redundant comparison with a boolean literal",
        in_strings: false,
        fix: None,
    },
    Rule {
        code: "bare-except",
        category: "bug",
        severity: "warning",
        families: &[Python],
        pattern: r"(?m)^\s*except\s*:",
        message: "Bare except also catches KeyboardInterrupt and SystemExit; catch Exception or a specific error",
        in_strings: false,
        fix: None,
    },
    Rule {
        code: "mutable-default",
        category: "bug",
        severity: "warning",
        families: &[Python],
        pattern: r"def\s+\w+\s*\([^)]*=\s*(\[\]|\{\}|set\(\)|list\(\)|dict\(\))",
        message: "Mutable default argument is shared between calls; use None and create it inside",
        in_strings: false,
        fix: None,
    },
    Rule {
        code: "empty-catch",
        category: "bug",
        severity: "warning",
        families: &[Js, Ts, Java, CSharp, Kotlin, Cpp, Php, Dart, Swift],
        pattern: r"catch\s*(\([^)]*\))?\s*\{\s*\}",
        message: "Empty catch block silently swallows errors",
        in_strings: false,
        fix: None,
    },
    Rule {
        code: "empty-except",
        category: "bug",
        severity: "warning",
        families: &[Python],
        pattern: r"except[^:\n]*:\s*\n\s*pass\b",
        message: "Exception is silently ignored",
        in_strings: false,
        fix: None,
    },
    Rule {
        code: "assign-in-condition",
        category: "bug",
        severity: "warning",
        families: &[C, Cpp, Java, Js, Ts, CSharp, Php],
        pattern: r"\b(if|while)\s*\(\s*[A-Za-z_][\w.]*\s*=\s*[^=]",
        message: "Assignment inside a condition; did you mean ==?",
        in_strings: false,
        fix: None,
    },
    Rule {
        code: "parseint-radix",
        category: "bug",
        severity: "info",
        families: &[Js, Ts],
        pattern: r"\bparseInt\s*\(\s*[^,()]+\)",
        message: "parseInt without a radix",
        in_strings: false,
        fix: None,
    },
    Rule {
        code: "nan-comparison",
        category: "bug",
        severity: "warning",
        families: ALL,
        pattern: r"[=!]==?\s*(NaN|float\(\s*['\x22]nan['\x22]\s*\)|f64::NAN|Double\.NaN)",
        message: "Nothing equals NaN; use isNaN / is_nan()",
        in_strings: false,
        fix: None,
    },
    Rule {
        code: "defer-in-loop",
        category: "performance",
        severity: "info",
        families: &[Go],
        pattern: r"(?s)\bfor\b[^{]*\{[^}]*\bdefer\b",
        message: "defer inside a loop runs only when the function returns",
        in_strings: false,
        fix: None,
    },
    Rule {
        code: "len-zero",
        category: "style",
        severity: "info",
        families: &[Rust],
        pattern: r"\.len\(\)\s*==\s*0\b",
        message: "Use .is_empty()",
        in_strings: false,
        fix: None,
    },
    Rule {
        code: "string-concat-loop",
        category: "performance",
        severity: "info",
        families: &[Java, CSharp],
        pattern: r"(?s)\b(for|while)\s*\([^)]*\)\s*\{[^}]*\b\w+\s*\+=\s*\x22",
        message: "String concatenation in a loop; use StringBuilder",
        in_strings: false,
        fix: None,
    },
    Rule {
        code: "sleep-in-loop",
        category: "concurrency",
        severity: "info",
        families: &[Java, Python, Js, Ts, CSharp],
        pattern: r"(?s)\b(while|for)\b[^\n]*\n(?:[^\n]*\n){0,3}?[^\n]*\b(Thread\.sleep|time\.sleep|Task\.Delay)\s*\(",
        message: "Busy-wait polling with sleep; prefer events, conditions or timers",
        in_strings: false,
        fix: None,
    },
    Rule {
        code: "sync-on-literal",
        category: "concurrency",
        severity: "warning",
        families: &[Java],
        pattern: r"synchronized\s*\(\s*(\x22|Boolean\.|Integer\.valueOf)",
        message: "Locking on an interned value can deadlock with unrelated code",
        in_strings: false,
        fix: None,
    },
    Rule {
        code: "lock-across-await",
        category: "concurrency",
        severity: "info",
        families: &[Rust],
        pattern: r"(?s)\.lock\(\)[^;]*;[^}]{0,400}?\.await",
        message: "A std Mutex guard may be held across .await",
        in_strings: false,
        fix: None,
    },
    Rule {
        code: "thread-unsafe-global",
        category: "concurrency",
        severity: "info",
        families: &[Python],
        pattern: r"(?m)^\s*global\s+\w+",
        message: "Mutating a global from functions is not thread-safe",
        in_strings: false,
        fix: None,
    },
    Rule {
        code: "http-url",
        category: "security",
        severity: "info",
        families: ALL,
        pattern: r#"["']http://[\w.\[\]:-]+"#,
        message: "Plain HTTP URL; use HTTPS",
        in_strings: true,
        fix: None,
    },
];

fn compiled() -> &'static Vec<Regex> {
    static R: OnceLock<Vec<Regex>> = OnceLock::new();
    R.get_or_init(|| {
        RULES.iter().map(|r| Regex::new(r.pattern).unwrap_or_else(|e| panic!("{}: {e}", r.code))).collect()
    })
}

fn line_col(starts: &[usize], pos: usize) -> (u32, u32) {
    let line = starts.partition_point(|&s| s <= pos);
    (line as u32, (pos - starts[line - 1] + 1) as u32)
}

/// The comment that silences a finding on its line or the line after it, with an optional code or `all`.
const IGNORE: &str = "cascade-ide-ignore";

fn suppressed(text: &str, starts: &[usize], line: u32, code: &str) -> bool {
    let get = |l: u32| -> &str {
        if l == 0 || l as usize > starts.len() {
            return "";
        }
        let s = starts[l as usize - 1];
        let e = starts.get(l as usize).map_or(text.len(), |e| e - 1);
        &text[s..e]
    };
    let hit = |l: &str| {
        l.find(IGNORE).is_some_and(|i| {
            let rest = l[i + IGNORE.len()..].trim_start_matches([':', ' ']);
            rest.is_empty()
                || rest.starts_with(code)
                || rest.starts_with("all")
                || !rest.starts_with(|c: char| c.is_ascii_lowercase())
        })
    };
    hit(get(line)) || get(line - 1).trim_start().starts_with(['/', '#', '-', '*']) && hit(get(line - 1))
}

fn naming(fam: Family, a: &Analysis, text: &str, starts: &[usize], out: &mut Vec<Issue>) {
    let snake = Regex::new(r"^_*[a-z][a-z0-9_]*$").unwrap();
    let camel = Regex::new(r"^_*[a-z][A-Za-z0-9]*$").unwrap();
    let pascal = Regex::new(r"^_*[A-Z][A-Za-z0-9]*$").unwrap();
    let upper = Regex::new(r"^_*[A-Z][A-Z0-9_]*$").unwrap();
    for s in &a.symbols {
        let (want, re): (&str, &Regex) = match (fam, s.kind) {
            (_, SymKind::Class | SymKind::Struct | SymKind::Interface | SymKind::Trait | SymKind::Enum)
                if !matches!(fam, Family::C) =>
            {
                ("PascalCase", &pascal)
            }
            (Family::Rust | Family::Python | Family::Ruby | Family::Elixir, SymKind::Function | SymKind::Method) => {
                ("snake_case", &snake)
            }
            (Family::Rust, SymKind::Constant) => ("UPPER_SNAKE_CASE", &upper),
            (
                Family::Java | Family::Kotlin | Family::Js | Family::Ts | Family::Dart | Family::Swift | Family::Scala,
                SymKind::Function | SymKind::Method,
            ) => ("camelCase", &camel),
            _ => continue,
        };
        if s.name.starts_with("__") || s.name.len() < 2 || s.name.contains('$') || re.is_match(&s.name) {
            continue;
        }
        if fam == Family::Python && s.kind == SymKind::Method && s.name.starts_with("test") && s.name.contains('_') {
            continue;
        }
        let start = starts[(s.line as usize).max(1) - 1] + s.col as usize - 1;
        if text.get(start..start + s.name.len()) != Some(s.name.as_str()) {
            continue;
        }
        out.push(Issue {
            code: "naming",
            category: "naming",
            severity: "info",
            line: s.line,
            col: s.col,
            start,
            end: start + s.name.len(),
            message: format!("`{}` should be {want}", s.name),
            fix: None,
        });
    }
}

fn complexity(lang: &Language, a: &Analysis, text: &str, starts: &[usize], out: &mut Vec<Issue>) {
    let branch: &[&str] = &[
        "if", "elif", "else if", "for", "while", "case", "catch", "except", "&&", "||", "and", "or", "?", "match",
        "when", "guard", "foreach", "loop", "unless", "until", "rescue",
    ];
    for s in a.symbols.iter().filter(|s| matches!(s.kind, SymKind::Function | SymKind::Method)) {
        let from = starts[(s.line as usize).max(1) - 1];
        let to = starts.get(s.end_line as usize).copied().unwrap_or(text.len());
        let toks = a.tokens.iter().filter(|t| t.start >= from && t.end <= to && t.is_significant());
        let mut cc = 1;
        let mut depth = 0i32;
        let mut max_depth = 0;
        for t in toks {
            let w = t.text(text);
            if matches!(t.kind, Tok::Keyword | Tok::Punct | Tok::Ident) && branch.contains(&w) {
                cc += 1;
            }
            match w {
                "{" => {
                    depth += 1;
                    max_depth = max_depth.max(depth);
                }
                "}" => depth -= 1,
                _ => {}
            }
        }
        let lines = s.end_line.saturating_sub(s.line) + 1;
        let start = from + s.col as usize - 1;
        let end = (start + s.name.len()).min(text.len());
        let mut msg = Vec::new();
        if cc > 15 {
            msg.push(format!("cyclomatic complexity {cc} (over 15)"));
        }
        if lines > 100 {
            msg.push(format!("{lines} lines long (over 100)"));
        }
        if max_depth > 5 && !lang.k.indent_scopes {
            msg.push(format!("nested {max_depth} levels deep (over 5)"));
        }
        let params = s
            .signature
            .split_once('(')
            .map(|(_, r)| r.split(')').next().unwrap_or(""))
            .map(|p| {
                p.split(',')
                    .filter(|x| {
                        !x.trim().is_empty() && !matches!(x.trim(), "self" | "&self" | "&mut self" | "cls" | "this")
                    })
                    .count()
            })
            .unwrap_or(0);
        if params > 6 {
            msg.push(format!("{params} parameters (over 6); consider a parameter object"));
        }
        if !msg.is_empty() {
            out.push(Issue {
                code: "complexity",
                category: "complexity",
                severity: "info",
                line: s.line,
                col: s.col,
                start,
                end,
                message: format!("`{}` is hard to maintain: {}", s.name, msg.join(", ")),
                fix: None,
            });
        }
    }
}

pub fn check(lang: &Language, text: &str, path: &str, a: &Analysis, disabled: &[String]) -> Vec<Issue> {
    let fam = family(&lang.id);
    let data_file = matches!(
        lang.id.as_str(),
        "json" | "jsonc" | "yaml" | "toml" | "xml" | "markdown" | "ini" | "properties" | "dotenv" | "plaintext"
    );
    let lower = path.to_ascii_lowercase();
    let test_file = lower.contains("test")
        || lower.contains("spec")
        || lower.contains("fixture")
        || lower.contains("example")
        || lower.contains("mock");
    let mut starts = vec![0];
    starts.extend(text.match_indices('\n').map(|(i, _)| i + 1));
    let mut code_mask = vec![true; text.len() + 1];
    for t in &a.tokens {
        if matches!(t.kind, Tok::Comment | Tok::Str) {
            for m in code_mask.iter_mut().take(t.end).skip(t.start) {
                *m = false;
            }
        }
    }
    let mut out = Vec::new();
    let res = compiled();
    for (rule, re) in RULES.iter().zip(res.iter()) {
        if disabled.iter().any(|d| d == rule.code || d == rule.category) {
            continue;
        }
        if !rule.families.is_empty() && !rule.families.contains(&fam) {
            continue;
        }
        if data_file && !rule.code.starts_with("secret") && rule.code != "tls-verify-off" {
            continue;
        }
        if test_file && (rule.code == "secret-password" || rule.code == "http-url") {
            continue;
        }
        for m in re.find_iter(text).take(200) {
            if rule.code == "http-url" {
                let host = m.as_str()[8..].trim_start_matches('/');
                if ["localhost", "127.", "0.0.0.0", "[::1]", "example.", "www.w3.org", "schemas.", "json-schema.org"]
                    .iter()
                    .any(|h| host.starts_with(h))
                {
                    continue;
                }
            }
            let s = m.start() + m.as_str().len()
                - m.as_str()
                    .trim_start_matches(|c: char| {
                        !c.is_alphanumeric() && !matches!(c, '.' | '-' | '"' | '\'' | '[' | '=' | '!' | '_')
                    })
                    .len();
            if !rule.in_strings && !code_mask.get(s).copied().unwrap_or(true) {
                continue;
            }
            let (line, col) = line_col(&starts, s);
            if suppressed(text, &starts, line, rule.code) {
                continue;
            }
            let fix = rule
                .fix
                .map(|t| Fix { title: "Remove".into(), start: m.start(), end: m.end(), text: t.into() })
                .or_else(|| quick_fix(rule.code, fam, &text[m.start()..m.end()], m.start()));
            out.push(Issue {
                code: rule.code,
                category: rule.category,
                severity: rule.severity,
                line,
                col,
                start: s,
                end: m
                    .end()
                    .min(text.lines().nth(line as usize - 1).map_or(m.end(), |l| starts[line as usize - 1] + l.len())),
                message: rule.message.into(),
                fix,
            });
        }
    }
    if !data_file {
        if !disabled.iter().any(|d| d == "naming") {
            naming(fam, a, text, &starts, &mut out);
        }
        if !disabled.iter().any(|d| d == "complexity") {
            complexity(lang, a, text, &starts, &mut out);
        }
    }
    out.retain(|i| !suppressed(text, &starts, i.line, i.code));
    out.sort_by_key(|i| (i.start, i.code));
    out.dedup_by(|a, b| a.start == b.start && a.code == b.code);
    out
}

fn quick_fix(code: &str, fam: Family, m: &str, at: usize) -> Option<Fix> {
    let rep = |from: &str, to: &str, title: &str| -> Option<Fix> {
        let i = m.find(from)?;
        Some(Fix { title: title.into(), start: at + i, end: at + i + from.len(), text: to.into() })
    };
    match code {
        "loose-equality" => {
            if m.contains("!=") {
                rep("!=", "!==", "Use !==")
            } else {
                rep("==", "===", "Use ===")
            }
        }
        "none-comparison" => {
            if m.starts_with("!=") {
                Some(Fix {
                    title: "Use `is not None`".into(),
                    start: at,
                    end: at + m.len(),
                    text: "is not None".into(),
                })
            } else {
                Some(Fix { title: "Use `is None`".into(), start: at, end: at + m.len(), text: "is None".into() })
            }
        }
        "unsafe-yaml-load" => rep("yaml.load", "yaml.safe_load", "Use yaml.safe_load"),
        "len-zero" => {
            Some(Fix { title: "Use .is_empty()".into(), start: at, end: at + m.len(), text: ".is_empty()".into() })
        }
        "bare-except" => rep("except", "except Exception", "Catch Exception"),
        "parseint-radix" => {
            let close = m.rfind(')')?;
            Some(Fix { title: "Add radix 10".into(), start: at + close, end: at + close, text: ", 10".into() })
        }
        "weak-hash" if fam == Family::Python => {
            rep("md5", "sha256", "Use SHA-256").or_else(|| rep("sha1", "sha256", "Use SHA-256"))
        }
        "unsafe-c-func" => rep("gets", "fgets", "Use fgets").filter(|_| m.starts_with("gets")),
        _ => None,
    }
}

pub fn env_problems(root: &std::path::Path) -> Vec<String> {
    let mut out = Vec::new();
    for e in crate::walkdir::WalkDir::new(root)
        .max_depth(3)
        .into_iter()
        .filter_entry(|e| !matches!(e.file_name().to_str(), Some("node_modules" | ".git" | "target" | ".venv")))
        .flatten()
    {
        let name = e.file_name().to_string_lossy();
        let is_env = name == ".env"
            || (name.starts_with(".env.")
                && !name.ends_with(".example")
                && !name.ends_with(".sample")
                && !name.ends_with(".template"));
        let secretish = matches!(name.as_ref(), "id_rsa" | "id_ed25519" | "credentials.json" | "service-account.json")
            || name.ends_with(".pem")
            || name.ends_with(".p12")
            || name.ends_with(".pfx")
            || name.ends_with(".key");
        if !(is_env || secretish) || !e.file_type().is_file() {
            continue;
        }
        let rel = e.path().strip_prefix(root).unwrap_or(e.path()).to_string_lossy().into_owned();
        let ignored = ::git::cli::run(root, vec!["check-ignore".into(), "-q".into(), rel.clone()], &[]).success();
        let tracked =
            ::git::cli::run(root, vec!["ls-files".into(), "--error-unmatch".into(), rel.clone()], &[]).success();
        if tracked {
            out.push(format!("{rel} is committed to git; remove it from the repository and rotate its secrets"));
        } else if !ignored {
            out.push(format!("{rel} is not in .gitignore and could be committed"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lang::analyze::analyze;
    use crate::lang::for_path;
    use std::path::Path;

    fn codes(path: &str, src: &str) -> Vec<&'static str> {
        let l = for_path(Path::new(path)).unwrap();
        check(l, src, path, &analyze(l, src), &[]).into_iter().map(|i| i.code).collect()
    }

    #[test]
    fn flags_security_and_bugs() {
        let py = "import yaml, os\nkey = \"AKIAABCDEFGHIJKLMNOP\"\ndef Load(x=[]):\n    if x == None:\n        os.system('rm ' + x)\n    try:\n        pass\n    except:\n        pass\n    return yaml.load(x)\n# password = 'hunter22' cascade-ide-ignore\n";
        let c = codes("app.py", py);
        for want in [
            "secret-aws-key",
            "mutable-default",
            "none-comparison",
            "unsafe-shell",
            "bare-except",
            "unsafe-yaml-load",
            "naming",
        ] {
            assert!(c.contains(&want), "{want} missing from {c:?}");
        }
        assert!(!c.contains(&"secret-password"));
        let js = "function f(a) {\n  if (a == 1) { el.innerHTML = a; }\n  // eval(x)\n  const s = \"a == b\";\n  return parseInt(a);\n}\n";
        let c = codes("a.js", js);
        assert_eq!(c.iter().filter(|x| **x == "loose-equality").count(), 1, "{c:?}");
        assert!(c.contains(&"unsafe-html") && c.contains(&"parseint-radix") && !c.contains(&"unsafe-eval"));
        let l = for_path(Path::new("a.js")).unwrap();
        let issues = check(l, js, "a.js", &analyze(l, js), &[]);
        let fix = issues.iter().find(|i| i.code == "loose-equality").unwrap().fix.clone().unwrap();
        assert_eq!(&js[fix.start..fix.end], "==");
        assert_eq!(fix.text, "===");
        assert!(check(l, js, "a.js", &analyze(l, js), &["security".into()]).iter().all(|i| i.category != "security"));
    }
}
