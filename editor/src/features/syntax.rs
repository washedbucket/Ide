//! Language families and the method and class context of a position, shared by the refactorings.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    Rust,
    Python,
    Js,
    Ts,
    Go,
    Java,
    CSharp,
    C,
    Cpp,
    Kotlin,
    Swift,
    Php,
    Ruby,
    Lua,
    Dart,
    Scala,
    R,
    Julia,
    Elixir,
    Other,
}

pub fn family(id: &str) -> Family {
    match id {
        "rust" => Family::Rust,
        "python" => Family::Python,
        "javascript" | "javascriptreact" => Family::Js,
        "typescript" | "typescriptreact" => Family::Ts,
        "go" => Family::Go,
        "java" | "groovy" => Family::Java,
        "csharp" => Family::CSharp,
        "c" | "objective-c" => Family::C,
        "cpp" | "cuda-cpp" | "objective-cpp" | "hlsl" => Family::Cpp,
        "kotlin" => Family::Kotlin,
        "swift" => Family::Swift,
        "php" => Family::Php,
        "ruby" => Family::Ruby,
        "lua" => Family::Lua,
        "dart" => Family::Dart,
        "scala" => Family::Scala,
        "r" => Family::R,
        "julia" => Family::Julia,
        "elixir" => Family::Elixir,
        _ => Family::Other,
    }
}

impl Family {
    pub fn semicolons(self) -> bool {
        matches!(
            self,
            Family::Rust
                | Family::Js
                | Family::Ts
                | Family::Java
                | Family::CSharp
                | Family::C
                | Family::Cpp
                | Family::Php
                | Family::Dart
        )
    }

    pub fn indent_blocks(self) -> bool {
        matches!(self, Family::Python)
    }

    pub fn types_first(self) -> bool {
        matches!(self, Family::Java | Family::CSharp | Family::C | Family::Cpp | Family::Dart)
    }

    pub fn declare(self, name: &str, expr: &str) -> String {
        match self {
            Family::Rust => format!("let {name} = {expr};"),
            Family::Js | Family::Ts => format!("const {name} = {expr};"),
            Family::Go => format!("{name} := {expr}"),
            Family::Java | Family::CSharp => format!("var {name} = {expr};"),
            Family::C => format!("__auto_type {name} = {expr};"),
            Family::Cpp => format!("auto {name} = {expr};"),
            Family::Kotlin | Family::Scala => format!("val {name} = {expr}"),
            Family::Swift => format!("let {name} = {expr}"),
            Family::Php => format!("${} = {expr};", name.trim_start_matches('$')),
            Family::Lua => format!("local {name} = {expr}"),
            Family::Dart => format!("final {name} = {expr};"),
            Family::R => format!("{name} <- {expr}"),
            _ => format!("{name} = {expr}"),
        }
    }

    pub fn var_keywords(self) -> &'static [&'static str] {
        match self {
            Family::Rust => &["let"],
            Family::Js | Family::Ts => &["const", "let", "var"],
            Family::Go => &["var"],
            Family::Java | Family::CSharp => &["var", "final"],
            Family::C | Family::Cpp => &["auto", "__auto_type", "const"],
            Family::Kotlin | Family::Scala => &["val", "var"],
            Family::Swift => &["let", "var"],
            Family::Lua => &["local"],
            Family::Dart => &["final", "var", "const"],
            _ => &[],
        }
    }

    pub fn call_stmt(self, call: &str) -> String {
        if self.semicolons() { format!("{call};") } else { call.to_string() }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn function(
        self,
        name: &str,
        params: &[(String, String)],
        body: &str,
        returns: &[(String, String)],
        indent: &str,
        unit: &str,
        method: Option<MethodCtx>,
    ) -> String {
        let p_typed = |sep: &str, types_first: bool| {
            params
                .iter()
                .map(|(n, t)| {
                    let t = if t.is_empty() { "TYPE".to_string() } else { t.clone() };
                    if types_first { format!("{t} {n}") } else { format!("{n}{sep}{t}") }
                })
                .collect::<Vec<_>>()
        };
        let names: Vec<String> = params.iter().map(|(n, _)| n.clone()).collect();
        let ret_names: Vec<String> = returns.iter().map(|(n, _)| n.clone()).collect();
        let ret_type = |tuple: &dyn Fn(&[String]) -> String| -> String {
            let types: Vec<String> =
                returns.iter().map(|(_, t)| if t.is_empty() { "TYPE".into() } else { t.clone() }).collect();
            match types.len() {
                0 => String::new(),
                1 => types[0].clone(),
                _ => tuple(&types),
            }
        };
        let body_lines: String = body
            .lines()
            .map(|l| if l.trim().is_empty() { String::new() } else { format!("{indent}{unit}{l}") })
            .collect::<Vec<_>>()
            .join("\n");
        let ret_stmt = |kw: &str, sep: &str, open: &str, close: &str, semi: &str| -> String {
            match ret_names.len() {
                0 => String::new(),
                1 => format!("\n{indent}{unit}{kw} {}{semi}", ret_names[0]),
                _ => format!("\n{indent}{unit}{kw} {open}{}{close}{semi}", ret_names.join(sep)),
            }
        };
        match self {
            Family::Python => {
                let mut ps = names.clone();
                if method.is_some_and(|m| m.uses_self) {
                    ps.insert(0, "self".into());
                }
                format!("{indent}def {name}({}):\n{body_lines}{}", ps.join(", "), ret_stmt("return", ", ", "", "", ""))
            }
            Family::Rust => {
                let mut ps = p_typed(": ", false);
                if let Some(m) = method
                    && m.uses_self
                {
                    ps.insert(0, if m.mutates_self { "&mut self".into() } else { "&self".into() });
                }
                let rt = ret_type(&|t| format!("({})", t.join(", ")));
                let arrow = if rt.is_empty() { String::new() } else { format!(" -> {rt}") };
                let tail = match ret_names.len() {
                    0 => String::new(),
                    1 => format!("\n{indent}{unit}{}", ret_names[0]),
                    _ => format!("\n{indent}{unit}({})", ret_names.join(", ")),
                };
                format!("{indent}fn {name}({}){arrow} {{\n{body_lines}{tail}\n{indent}}}", ps.join(", "))
            }
            Family::Go => {
                let rt = ret_type(&|t| format!("({})", t.join(", ")));
                format!(
                    "{indent}func {name}({}){} {{\n{body_lines}{}\n{indent}}}",
                    p_typed(" ", false).join(", "),
                    if rt.is_empty() { String::new() } else { format!(" {rt}") },
                    ret_stmt("return", ", ", "", "", "")
                )
            }
            Family::Js | Family::Ts => {
                let ps = if self == Family::Ts { p_typed(": ", false) } else { names.clone() };
                let head = if method.is_some_and(|m| m.uses_self) {
                    format!("{indent}{name}(")
                } else {
                    format!("{indent}function {name}(")
                };
                let rt = if self == Family::Ts { ret_type(&|t| format!("[{}]", t.join(", "))) } else { String::new() };
                let rt = if rt.is_empty() { String::new() } else { format!(": {rt}") };
                format!(
                    "{head}{}){rt} {{\n{body_lines}{}\n{indent}}}",
                    ps.join(", "),
                    ret_stmt("return", ", ", "[", "]", ";")
                )
            }
            Family::Java | Family::CSharp | Family::Cpp | Family::C | Family::Dart => {
                let rt = ret_type(&|_| "Object[]".into());
                let rt = if rt.is_empty() { "void".to_string() } else { rt };
                let modifier = match (self, method) {
                    (Family::Java | Family::CSharp, Some(m)) if !m.uses_self => "private static ",
                    (Family::Java | Family::CSharp, _) => "private ",
                    (Family::C | Family::Cpp, None) => "static ",
                    _ => "",
                };
                let rets = if ret_names.len() > 1 {
                    format!("\n{indent}{unit}return new Object[] {{{}}};", ret_names.join(", "))
                } else {
                    ret_stmt("return", ", ", "", "", ";")
                };
                format!(
                    "{indent}{modifier}{rt} {name}({}) {{\n{body_lines}{rets}\n{indent}}}",
                    p_typed(" ", true).join(", ")
                )
            }
            Family::Kotlin | Family::Swift | Family::Scala => {
                let kw = match self {
                    Family::Kotlin => "fun",
                    Family::Swift => "func",
                    _ => "def",
                };
                let rt = ret_type(&|t| {
                    if self == Family::Kotlin {
                        format!("Pair<{}>", t.join(", "))
                    } else {
                        format!("({})", t.join(", "))
                    }
                });
                let arrow = match (self, rt.is_empty()) {
                    (_, true) => String::new(),
                    (Family::Swift, false) => format!(" -> {rt}"),
                    _ => format!(": {rt}"),
                };
                let eq = if self == Family::Scala { " =" } else { "" };
                let ps = if self == Family::Swift {
                    names
                        .iter()
                        .zip(params)
                        .map(|(n, (_, t))| format!("_ {n}: {}", if t.is_empty() { "TYPE" } else { t }))
                        .collect::<Vec<_>>()
                } else {
                    p_typed(": ", false)
                };
                format!(
                    "{indent}{kw} {name}({}){arrow}{eq} {{\n{body_lines}{}\n{indent}}}",
                    ps.join(", "),
                    ret_stmt("return", ", ", "(", ")", "")
                )
            }
            Family::Php => {
                let ps: Vec<String> = names.iter().map(|n| format!("${}", n.trim_start_matches('$'))).collect();
                let vis = if method.is_some() { "private " } else { "" };
                format!(
                    "{indent}{vis}function {name}({}) {{\n{body_lines}{}\n{indent}}}",
                    ps.join(", "),
                    ret_stmt("return", ", ", "[", "]", ";")
                )
            }
            Family::Ruby => format!(
                "{indent}def {name}({})\n{body_lines}{}\n{indent}end",
                names.join(", "),
                ret_stmt("return", ", ", "", "", "")
            ),
            Family::Lua => format!(
                "{indent}local function {name}({})\n{body_lines}{}\n{indent}end",
                names.join(", "),
                ret_stmt("return", ", ", "", "", "")
            ),
            Family::Julia => format!(
                "{indent}function {name}({})\n{body_lines}{}\n{indent}end",
                names.join(", "),
                ret_stmt("return", ", ", "", "", "")
            ),
            Family::Elixir => format!("{indent}defp {name}({}) do\n{body_lines}\n{indent}end", names.join(", ")),
            Family::R => format!(
                "{indent}{name} <- function({}) {{\n{body_lines}{}\n{indent}}}",
                names.join(", "),
                ret_stmt("return(", ", ", "list(", ")", ")")
            ),
            Family::Other => format!("{indent}function {name}({}) {{\n{body_lines}\n{indent}}}", names.join(", ")),
        }
    }

    pub fn call(
        self,
        name: &str,
        args: &[String],
        outputs: &[String],
        declared_outputs: bool,
        method: Option<MethodCtx>,
    ) -> String {
        let receiver = match (self, method) {
            (Family::Python | Family::Rust, Some(m)) if m.uses_self => "self.",
            (
                Family::Js
                | Family::Ts
                | Family::Java
                | Family::CSharp
                | Family::Php
                | Family::Dart
                | Family::Kotlin
                | Family::Swift,
                Some(m),
            ) if m.uses_self => match self {
                Family::Php => "$this->",
                Family::Java | Family::CSharp | Family::Dart | Family::Kotlin | Family::Swift => "",
                _ => "this.",
            },
            _ => "",
        };
        let args = if self == Family::Php {
            args.iter().map(|a| format!("${}", a.trim_start_matches('$'))).collect::<Vec<_>>()
        } else {
            args.to_vec()
        };
        let call = format!("{receiver}{name}({})", args.join(", "));
        match outputs.len() {
            0 => self.call_stmt(&call),
            1 => {
                if declared_outputs {
                    self.call_stmt(&format!("{} = {call}", outputs[0]))
                } else {
                    self.declare(&outputs[0], &call)
                }
            }
            _ => {
                let lhs = match self {
                    Family::Rust | Family::Swift | Family::Scala => format!("({})", outputs.join(", ")),
                    Family::Js | Family::Ts | Family::Php => format!("[{}]", outputs.join(", ")),
                    _ => outputs.join(", "),
                };
                if declared_outputs { self.call_stmt(&format!("{lhs} = {call}")) } else { self.declare(&lhs, &call) }
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct MethodCtx {
    pub uses_self: bool,
    pub mutates_self: bool,
}
