//! Single-file builds that skip the compiler: a fingerprint of the source and its sibling files decides whether the
//! program built last time is still fresh.

use std::path::{Path, PathBuf};

pub struct Compiled {
    pub name: &'static str,
    pub extensions: &'static [&'static str],
    pub compile: &'static str,
    pub exec: &'static str,
    pub out_suffix: &'static str,
}

pub static COMPILED: &[Compiled] = &[
    Compiled {
        name: "Rust",
        extensions: &["rs"],
        compile: "rustc -C opt-level=1 -C incremental={cache} {file} -o {out}",
        exec: "{out}",
        out_suffix: std::env::consts::EXE_SUFFIX,
    },
    Compiled {
        name: "C",
        extensions: &["c", "h"],
        compile: "cc -O1 -pipe {file} -o {out}",
        exec: "{out}",
        out_suffix: std::env::consts::EXE_SUFFIX,
    },
    Compiled {
        name: "C++",
        extensions: &["cpp", "cc", "cxx", "hpp", "hh", "hxx", "h"],
        compile: "c++ -O1 -pipe -std=c++20 {file} -o {out}",
        exec: "{out}",
        out_suffix: std::env::consts::EXE_SUFFIX,
    },
    Compiled {
        name: "Fortran",
        extensions: &["f90", "f95", "f03"],
        compile: "gfortran -O1 -pipe {file} -o {out}",
        exec: "{out}",
        out_suffix: std::env::consts::EXE_SUFFIX,
    },
    Compiled {
        name: "Kotlin",
        extensions: &["kt"],
        compile: "kotlinc {file} -include-runtime -d {out}",
        exec: "java -jar {out}",
        out_suffix: ".jar",
    },
];

pub fn for_language(name: &str) -> Option<&'static Compiled> {
    COMPILED.iter().find(|c| c.name == name)
}

pub struct Plan {
    pub compile: Option<String>,
    pub exec: String,
    #[allow(dead_code)]
    pub output: PathBuf,
}

impl Plan {
    pub fn run_command(&self) -> String {
        match &self.compile {
            Some(c) => format!("{c} && {}", self.exec),
            None => self.exec.clone(),
        }
    }
}

fn fnv(hash: &mut u64, bytes: &[u8]) {
    for b in bytes {
        *hash ^= u64::from(*b);
        *hash = hash.wrapping_mul(0x100000001b3);
    }
}

fn fingerprint(file: &Path, exts: &[&str], compile: &str) -> Option<u64> {
    let mut h = 0xcbf29ce484222325u64;
    fnv(&mut h, compile.as_bytes());
    fnv(&mut h, &std::fs::read(file).ok()?);
    let mut siblings: Vec<PathBuf> = std::fs::read_dir(file.parent()?)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p != file
                && p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| exts.iter().any(|x| x.eq_ignore_ascii_case(e)))
        })
        .collect();
    siblings.sort();
    for s in siblings.iter().take(256) {
        fnv(&mut h, s.to_string_lossy().as_bytes());
        if let Ok(bytes) = std::fs::read(s) {
            fnv(&mut h, &bytes);
        }
    }
    Some(h)
}

fn is_fresh(output: &Path, stamp: &Path, fp: &str) -> bool {
    let modified = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    std::fs::read_to_string(stamp).is_ok_and(|s| s == fp)
        && matches!((modified(output), modified(stamp)), (Some(o), Some(s)) if o > s)
}

pub fn plan(spec: &Compiled, file: &Path, root: &Path) -> Result<Plan, String> {
    let dir = root.join(".cascade-ide").join("build");
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let ignore = dir.join(".gitignore");
    if !ignore.exists() {
        let _ = std::fs::write(&ignore, "*\n");
    }
    let stem = file.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "main".into());
    let mut id = 0xcbf29ce484222325u64;
    fnv(&mut id, file.to_string_lossy().as_bytes());
    let base = format!("{stem}-{:08x}", id as u32);
    let output = dir.join(format!("{base}{}", spec.out_suffix));
    let stamp = dir.join(format!("{base}.stamp"));
    let cache = dir.join(format!("{base}.incremental"));
    let q = |p: &Path| crate::languages::shell_quote(&p.to_string_lossy());
    let fill = |t: &str| t.replace("{file}", &q(file)).replace("{out}", &q(&output)).replace("{cache}", &q(&cache));
    let compile = fill(spec.compile);
    let exec = fill(spec.exec);
    let fp = format!("{:016x}", fingerprint(file, spec.extensions, spec.compile).ok_or("cannot read the source file")?);
    if is_fresh(&output, &stamp, &fp) {
        return Ok(Plan { compile: None, exec, output });
    }
    std::fs::write(&stamp, &fp).map_err(|e| e.to_string())?;
    Ok(Plan { compile: Some(compile), exec, output })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn skips_compile_when_nothing_changed() {
        let root = std::env::temp_dir().join(format!("cascade-ide-bc-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let file = root.join("main.c");
        std::fs::write(&file, "int main(){return 0;}").unwrap();
        let spec = for_language("C").unwrap();

        let first = plan(spec, &file, &root).unwrap();
        assert!(first.compile.as_deref().is_some_and(|c| c.contains("cc ")));
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&first.output, "bin").unwrap();

        let second = plan(spec, &file, &root).unwrap();
        assert!(second.compile.is_none() && !second.run_command().contains("cc "));

        std::fs::write(root.join("util.h"), "#define X 1").unwrap();
        assert!(plan(spec, &file, &root).unwrap().compile.is_some());

        std::fs::remove_dir_all(&root).ok();
    }
}
