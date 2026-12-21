//! Scratch files: throw-away files in any language kept outside the project.

use serde::Serialize;
use std::path::{Path, PathBuf};

pub fn dir() -> PathBuf {
    crate::settings::config_dir().join("scratches")
}

#[derive(Debug, Serialize)]
pub struct Scratch {
    pub path: String,
    pub name: String,
    pub modified: u64,
    pub size: u64,
}

fn clean_ext(ext: &str) -> Result<String, String> {
    let e = ext.trim().trim_start_matches('.');
    if e.is_empty() || e.len() > 16 || !e.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
        return Err(format!("invalid extension `{ext}`"));
    }
    Ok(e.to_string())
}

pub fn create_in(base: &Path, ext: &str, text: &str) -> Result<PathBuf, String> {
    let ext = clean_ext(ext)?;
    std::fs::create_dir_all(base).map_err(|e| e.to_string())?;
    for n in 1..100_000 {
        let p = base.join(format!("scratch_{n}.{ext}"));
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&p) {
            Ok(mut f) => {
                use std::io::Write;
                f.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
                return Ok(p);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
    Err("too many scratch files".into())
}

pub fn list_in(base: &Path) -> Vec<Scratch> {
    let mut out: Vec<Scratch> = std::fs::read_dir(base)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            m.is_file().then(|| Scratch {
                path: e.path().to_string_lossy().into_owned(),
                name: e.file_name().to_string_lossy().into_owned(),
                modified: m
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs())
                    .unwrap_or(0),
                size: m.len(),
            })
        })
        .collect();
    out.sort_by_key(|a| std::cmp::Reverse(a.modified));
    out
}

pub fn delete_in(base: &Path, path: &str) -> Result<(), String> {
    let p = Path::new(path).canonicalize().map_err(|e| e.to_string())?;
    let b = base.canonicalize().map_err(|e| e.to_string())?;
    if p.parent() != Some(b.as_path()) {
        return Err("not a scratch file".into());
    }
    std::fs::remove_file(p).map_err(|e| e.to_string())
}

pub fn rename_in(base: &Path, path: &str, name: &str) -> Result<PathBuf, String> {
    if name.is_empty() || name.contains(['/', '\\']) || name.starts_with('.') || name.contains("..") {
        return Err(format!("invalid name `{name}`"));
    }
    let p = Path::new(path).canonicalize().map_err(|e| e.to_string())?;
    let b = base.canonicalize().map_err(|e| e.to_string())?;
    if p.parent() != Some(b.as_path()) {
        return Err("not a scratch file".into());
    }
    let to = b.join(name);
    if to.exists() {
        return Err(format!("{name} already exists"));
    }
    std::fs::rename(&p, &to).map_err(|e| e.to_string())?;
    Ok(to)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manages_scratches() {
        let base = std::env::temp_dir().join(format!("cascade-ide-scratch-{}", std::process::id()));
        let a = create_in(&base, "py", "print(1)").unwrap();
        let b = create_in(&base, ".rs", "").unwrap();
        assert!(a.ends_with("scratch_1.py") && b.ends_with("scratch_1.rs"));
        assert!(create_in(&base, "../x", "").is_err());
        assert_eq!(list_in(&base).len(), 2);
        let r = rename_in(&base, &a.to_string_lossy(), "try.py").unwrap();
        assert!(rename_in(&base, &r.to_string_lossy(), "../evil").is_err());
        assert!(delete_in(&base, "/etc/hostname").is_err());
        delete_in(&base, &r.to_string_lossy()).unwrap();
        assert_eq!(list_in(&base).len(), 1);
        std::fs::remove_dir_all(&base).ok();
    }
}
