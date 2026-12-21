//! Finding a program on PATH, like the `which` command: on Windows the PATHEXT extensions are tried too. It replaces
//! the outside `which` crate with the one function the IDE uses.

use std::path::{Path, PathBuf};

#[derive(Debug)]
pub struct NotFound;

impl std::fmt::Display for NotFound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("program not found")
    }
}

impl std::error::Error for NotFound {}

fn runnable(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else { return false };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    true
}

/// The full path of `name`: a path with a separator is checked as it is, a bare name is looked up on PATH.
pub fn which(name: impl AsRef<std::ffi::OsStr>) -> Result<PathBuf, NotFound> {
    let name = Path::new(name.as_ref());
    let exts: Vec<String> = if cfg!(windows) {
        std::env::var("PATHEXT")
            .unwrap_or_else(|_| ".EXE;.CMD;.BAT;.COM".into())
            .split(';')
            .filter(|e| !e.is_empty())
            .map(str::to_string)
            .collect()
    } else {
        Vec::new()
    };
    let candidates = |base: PathBuf| -> Vec<PathBuf> {
        let mut out = vec![base.clone()];
        if base.extension().is_none() {
            for e in &exts {
                out.push(base.with_extension(e.trim_start_matches('.')));
            }
        }
        out
    };
    if name.components().count() > 1 || name.is_absolute() {
        return candidates(name.to_path_buf()).into_iter().find(|p| runnable(p)).ok_or(NotFound);
    }
    let path = std::env::var_os("PATH").ok_or(NotFound)?;
    std::env::split_paths(&path).flat_map(|dir| candidates(dir.join(name))).find(|p| runnable(p)).ok_or(NotFound)
}

#[cfg(test)]
mod tests {
    #[test]
    fn finds_a_program_on_path_and_not_a_missing_one() {
        let shell = if cfg!(windows) { "cmd" } else { "sh" };
        assert!(super::which(shell).is_ok());
        assert!(super::which("cascade-no-such-program-xyz").is_err());
    }
}
