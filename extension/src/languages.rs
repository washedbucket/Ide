//! Languages for builds and runs: detection from files, library extensions and command templates.

use std::path::Path;

#[derive(Clone, Copy, Debug)]
pub struct Language {
    pub name: &'static str,
    pub extensions: &'static [&'static str],

    pub run_file: Option<&'static str>,

    pub shared_lib: Option<&'static str>,

    pub debug: Option<&'static str>,
}

macro_rules! lang {
    ($name:expr, [$($ext:expr),*], $run:expr, $lib:expr, $dbg:expr) => {
        Language {
            name: $name,
            extensions: &[$($ext),*],
            run_file: $run,
            shared_lib: $lib,
            debug: $dbg,
        }
    };
}

pub static LANGUAGES: &[Language] = &[
    lang!(
        "Rust",
        ["rs"],
        Some("rustc -C opt-level=1 {file} -o {dir}/{stem} && {dir}/{stem}"),
        Some("rustc --crate-type cdylib -C opt-level=3 {file} --out-dir {dir}"),
        Some("rustc -g {file} -o {dir}/{stem} && rust-gdb -q {dir}/{stem}")
    ),
    lang!(
        "C",
        ["c", "h"],
        Some("cc -O1 {file} -o {dir}/{stem} && {dir}/{stem}"),
        Some("cc -O2 -shared -fPIC {file} -o {dir}/lib{stem}{libext}"),
        Some("cc -g -O0 {file} -o {dir}/{stem} && gdb -q {dir}/{stem}")
    ),
    lang!(
        "C++",
        ["cpp", "cc", "cxx", "hpp", "hh", "hxx"],
        Some("c++ -O1 -std=c++20 {file} -o {dir}/{stem} && {dir}/{stem}"),
        Some("c++ -O2 -std=c++20 -shared -fPIC {file} -o {dir}/lib{stem}{libext}"),
        Some("c++ -g -O0 -std=c++20 {file} -o {dir}/{stem} && gdb -q {dir}/{stem}")
    ),
    lang!("Python", ["py", "pyw"], Some("python3 {file}"), None, Some("python3 -m pdb {file}")),
    lang!("JavaScript", ["js", "mjs", "cjs", "jsx"], Some("node {file}"), None, Some("node inspect {file}")),
    lang!("TypeScript", ["ts", "tsx", "mts"], Some("npx --yes tsx {file}"), None, None),
    lang!(
        "Go",
        ["go"],
        Some("go run {file}"),
        Some("go build -buildmode=c-shared -o {dir}/lib{stem}{libext} {file}"),
        Some("dlv debug {file}")
    ),
    lang!("Java", ["java"], Some("java {file}"), None, Some("jdb {file}")),
    lang!(
        "Kotlin",
        ["kt", "kts"],
        Some("kotlinc {file} -include-runtime -d {dir}/{stem}.jar && java -jar {dir}/{stem}.jar"),
        None,
        None
    ),
    lang!("C#", ["cs"], Some("dotnet run"), None, None),
    lang!("F#", ["fs", "fsx"], Some("dotnet fsi {file}"), None, None),
    lang!("Swift", ["swift"], Some("swift {file}"), None, None),
    lang!("Zig", ["zig"], Some("zig run {file}"), Some("zig build-lib -dynamic -O ReleaseFast {file}"), None),
    lang!("Ruby", ["rb"], Some("ruby {file}"), None, Some("ruby -r debug {file}")),
    lang!("PHP", ["php"], Some("php {file}"), None, None),
    lang!("Lua", ["lua"], Some("lua {file}"), None, None),
    lang!("Dart", ["dart"], Some("dart run {file}"), None, None),
    lang!("Scala", ["scala", "sc"], Some("scala-cli run {file}"), None, None),
    lang!("Haskell", ["hs"], Some("runghc {file}"), None, None),
    lang!("Elixir", ["ex", "exs"], Some("elixir {file}"), None, None),
    lang!("Erlang", ["erl"], None, None, None),
    lang!("OCaml", ["ml", "mli"], Some("ocaml {file}"), None, None),
    lang!("Julia", ["jl"], Some("julia {file}"), None, None),
    lang!("R", ["r", "R"], Some("Rscript {file}"), None, None),
    lang!("Perl", ["pl", "pm"], Some("perl {file}"), None, None),
    lang!("Shell", ["sh", "bash", "zsh"], Some("bash {file}"), None, None),
    lang!("PowerShell", ["ps1"], Some("pwsh {file}"), None, None),
    lang!("SQL", ["sql"], None, None, None),
    lang!("HTML", ["html", "htm"], None, None, None),
    lang!("CSS", ["css", "scss", "less"], None, None, None),
    lang!("JSON", ["json", "jsonc"], None, None, None),
    lang!("Markdown", ["md", "markdown"], None, None, None),
    lang!("YAML", ["yaml", "yml"], None, None, None),
    lang!("TOML", ["toml"], None, None, None),
    lang!("XML", ["xml", "svg", "xaml", "csproj"], None, None, None),
    lang!("Dockerfile", ["dockerfile"], None, None, None),
    lang!("Vue", ["vue"], None, None, None),
    lang!("Svelte", ["svelte"], None, None, None),
    lang!("Nim", ["nim"], Some("nim r {file}"), None, None),
    lang!("V", ["v"], Some("v run {file}"), None, None),
    lang!("Groovy", ["groovy", "gradle"], Some("groovy {file}"), None, None),
    lang!("Clojure", ["clj", "cljs", "edn"], None, None, None),
    lang!("Fortran", ["f90", "f95", "f03"], Some("gfortran {file} -o {dir}/{stem} && {dir}/{stem}"), None, None),
    lang!("Assembly", ["asm", "s", "S"], None, None, None),
];

pub fn detect(path: &Path) -> Option<&'static Language> {
    let file_name = path.file_name()?.to_string_lossy().to_lowercase();
    if file_name == "dockerfile" {
        return LANGUAGES.iter().find(|l| l.name == "Dockerfile");
    }
    let ext = path.extension()?.to_string_lossy().to_string();
    LANGUAGES.iter().find(|l| l.extensions.iter().any(|e| e.eq_ignore_ascii_case(&ext)))
}

pub fn shared_lib_ext() -> &'static str {
    if cfg!(windows) {
        ".dll"
    } else if cfg!(target_os = "macos") {
        ".dylib"
    } else {
        ".so"
    }
}

pub fn fill_template(template: &str, file: &Path) -> String {
    let stem = file.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let dir = file.parent().map(|p| p.to_string_lossy().to_string()).unwrap_or_else(|| ".".into());
    template
        .replace("{file}", &shell_quote(&file.to_string_lossy()))
        .replace("{dir}/lib{stem}{libext}", &shell_quote(&format!("{dir}/lib{stem}{}", shared_lib_ext())))
        .replace("{dir}/{stem}.jar", &shell_quote(&format!("{dir}/{stem}.jar")))
        .replace("{dir}/{stem}", &shell_quote(&format!("{dir}/{stem}")))
        .replace("{dir}", &shell_quote(&dir))
}

pub fn shell_quote(s: &str) -> String {
    if cfg!(windows) { format!("\"{}\"", s.replace('"', "\\\"")) } else { format!("'{}'", s.replace('\'', "'\\''")) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_common_languages() {
        assert_eq!(detect(Path::new("a/main.rs")).unwrap().name, "Rust");
        assert_eq!(detect(Path::new("x.JSON")).unwrap().name, "JSON");
        assert_eq!(detect(Path::new("Dockerfile")).unwrap().name, "Dockerfile");
        assert!(detect(Path::new("noext")).is_none());
    }

    // Single-quote escaping is the unix shell's; Windows quotes with ".
    #[cfg(unix)]
    #[test]
    fn template_quotes_paths() {
        let cmd = fill_template("python3 {file}", Path::new("/tmp/a b'; rm -rf x.py"));
        assert_eq!(cmd, "python3 '/tmp/a b'\\''; rm -rf x.py'");
    }
}
