//! Local history: every saved version of a file kept in the IDE's own store, independent of version control.

use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Revision {
    pub time: u64,
    pub path: String,
    pub hash: String,
    pub size: usize,
    pub action: String,
    #[serde(default)]
    pub label: String,
}

fn fnv(bytes: &[u8]) -> u64 {
    let mut h = 0xcbf29ce484222325u64;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

pub fn store_dir(root: &Path) -> PathBuf {
    crate::settings::config_dir().join("local-history").join(format!("{:016x}", fnv(root.to_string_lossy().as_bytes())))
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn rel(root: &Path, path: &Path) -> String {
    path.strip_prefix(root).unwrap_or(path).to_string_lossy().replace('\\', "/")
}

pub struct Store {
    dir: PathBuf,
    root: PathBuf,
}

impl Store {
    pub fn new(root: &Path) -> Store {
        Store { dir: store_dir(root), root: root.to_path_buf() }
    }

    #[cfg(test)]
    pub fn at(dir: PathBuf, root: &Path) -> Store {
        Store { dir, root: root.to_path_buf() }
    }

    fn index(&self) -> PathBuf {
        self.dir.join("index.jsonl")
    }

    pub fn all(&self) -> Vec<Revision> {
        std::fs::read_to_string(self.index())
            .unwrap_or_default()
            .lines()
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect()
    }

    pub fn record(&self, path: &Path, content: &str, action: &str) -> Option<Revision> {
        let r = rel(&self.root, path);
        let hash = format!("{:016x}", fnv(content.as_bytes()));
        if self.all().iter().rev().find(|x| x.path == r).is_some_and(|x| x.hash == hash) {
            return None;
        }
        std::fs::create_dir_all(self.dir.join("blobs")).ok()?;
        let blob = self.dir.join("blobs").join(&hash);
        if !blob.exists() {
            std::fs::write(&blob, content).ok()?;
        }
        let rev =
            Revision { time: now(), path: r, hash, size: content.len(), action: action.into(), label: String::new() };
        self.append(&rev);
        Some(rev)
    }

    fn append(&self, rev: &Revision) {
        if std::fs::create_dir_all(&self.dir).is_err() {
            return;
        }
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(self.index()) {
            let _ = writeln!(f, "{}", serde_json::to_string(rev).unwrap_or_default());
        }
    }

    pub fn record_delete(&self, path: &Path, content: &str) {
        let r = rel(&self.root, path);
        let hash = format!("{:016x}", fnv(content.as_bytes()));
        if std::fs::create_dir_all(self.dir.join("blobs")).is_err() {
            return;
        }
        let blob = self.dir.join("blobs").join(&hash);
        if !blob.exists() && std::fs::write(&blob, content).is_err() {
            return;
        }
        self.append(&Revision {
            time: now(),
            path: r,
            hash,
            size: content.len(),
            action: "delete".into(),
            label: String::new(),
        });
    }

    pub fn deleted(&self) -> Vec<Revision> {
        let mut last: std::collections::HashMap<String, Revision> = std::collections::HashMap::new();
        for r in self.all() {
            if !r.path.is_empty() {
                last.insert(r.path.clone(), r);
            }
        }
        let mut out: Vec<Revision> = last.into_values().filter(|r| !self.root.join(&r.path).exists()).collect();
        for r in &mut out {
            if r.action != "delete" {
                r.action = "missing".into();
            }
        }
        out.sort_by_key(|a| std::cmp::Reverse(a.time));
        out
    }

    pub fn restore(&self, path: &str, hash: &str) -> Result<PathBuf, String> {
        if path.split(['/', '\\']).any(|c| c == "..") || Path::new(path).is_absolute() {
            return Err("invalid path".into());
        }
        let text = self.content(hash).ok_or("revision not found")?;
        let target = self.root.join(path);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::write(&target, text).map_err(|e| e.to_string())?;
        Ok(target)
    }

    pub fn label(&self, name: &str) {
        self.append(&Revision {
            time: now(),
            path: String::new(),
            hash: String::new(),
            size: 0,
            action: "label".into(),
            label: name.into(),
        });
    }

    pub fn has(&self, path: &Path) -> bool {
        let r = rel(&self.root, path);
        self.all().iter().any(|x| x.path == r)
    }

    pub fn list(&self, path: Option<&Path>) -> Vec<Revision> {
        let r = path.map(|p| rel(&self.root, p));
        let mut out: Vec<Revision> = self
            .all()
            .into_iter()
            .filter(|x| {
                x.action == "label" || r.as_ref().is_none_or(|p| &x.path == p || x.path.starts_with(&format!("{p}/")))
            })
            .collect();
        out.reverse();
        out
    }

    pub fn content(&self, hash: &str) -> Option<String> {
        if hash.len() != 16 || !hash.chars().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        std::fs::read_to_string(self.dir.join("blobs").join(hash)).ok()
    }

    pub fn prune(&self, max_age_days: u64, max_bytes: u64) {
        let cutoff = now().saturating_sub(max_age_days * 86_400_000);
        let all = self.all();
        let mut keep: Vec<Revision> = Vec::new();
        let mut total = 0u64;
        for r in all.iter().rev() {
            let fresh = r.time >= cutoff;
            if fresh && (total + r.size as u64 <= max_bytes || r.action == "label") {
                total += r.size as u64;
                keep.push(r.clone());
            }
        }
        keep.reverse();
        if keep.len() == all.len() {
            return;
        }
        let tmp = self.dir.join("index.tmp");
        if let Ok(mut f) = std::fs::File::create(&tmp) {
            for r in &keep {
                let _ = writeln!(f, "{}", serde_json::to_string(r).unwrap_or_default());
            }
        }
        let _ = std::fs::rename(&tmp, self.index());
        let live: std::collections::HashSet<&str> = keep.iter().map(|r| r.hash.as_str()).collect();
        if let Ok(rd) = std::fs::read_dir(self.dir.join("blobs")) {
            for e in rd.flatten() {
                if !live.contains(e.file_name().to_string_lossy().as_ref()) {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_lists_and_prunes() {
        let base = std::env::temp_dir().join(format!("cascade-ide-lh-{}", std::process::id()));
        let root = base.join("proj");
        let s = Store::at(base.join("store"), &root);
        let f = root.join("src/a.rs");
        assert!(s.record(&f, "v1", "initial").is_some());
        assert!(s.record(&f, "v1", "save").is_none());
        s.label("before refactor");
        let r2 = s.record(&f, "v2", "save").unwrap();
        s.record(&root.join("b.rs"), "other", "save");
        let list = s.list(Some(&f));
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].hash, r2.hash);
        assert_eq!(list[1].label, "before refactor");
        assert_eq!(s.content(&list[2].hash).as_deref(), Some("v1"));
        assert!(s.content("../../etc/passwd").is_none());
        assert_eq!(s.list(Some(&root.join("src"))).iter().filter(|r| r.action != "label").count(), 2);
        s.prune(30, 3);
        assert!(s.list(None).iter().all(|r| r.path != "src/a.rs" || r.hash == r2.hash));
        std::fs::remove_dir_all(base).ok();
    }
}
