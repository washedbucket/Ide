//! Query history and favorite queries, kept per user in private files.

use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::PathBuf;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Entry {
    pub time: u64,
    pub source_id: String,
    pub source: String,
    pub sql: String,
    pub ok: bool,
    pub rows: Option<u64>,
    pub ms: u64,
    #[serde(default)]
    pub error: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Favorite {
    pub name: String,
    pub sql: String,
    #[serde(default)]
    pub source_id: String,
}

fn history_path() -> PathBuf {
    crate::settings::config_dir().join("db-history.jsonl")
}

fn favorites_path() -> PathBuf {
    crate::settings::config_dir().join("db-favorites.json")
}

pub fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn open_private(path: &PathBuf, append: bool) -> std::io::Result<std::fs::File> {
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p)?;
    }
    let mut o = std::fs::OpenOptions::new();
    o.create(true);
    if append {
        o.append(true);
    } else {
        o.write(true).truncate(true);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    o.open(path)
}

pub fn record(entries: &[Entry]) {
    if entries.is_empty() {
        return;
    }
    let path = history_path();
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > 4 * 1024 * 1024) {
        let keep = list(None, None, 3000);
        if let Ok(mut f) = open_private(&path, false) {
            for e in keep.iter().rev() {
                let _ = writeln!(f, "{}", serde_json::to_string(e).unwrap_or_default());
            }
        }
    }
    if let Ok(mut f) = open_private(&path, true) {
        for e in entries {
            let _ = writeln!(f, "{}", serde_json::to_string(e).unwrap_or_default());
        }
    }
}

pub fn list(source_id: Option<&str>, query: Option<&str>, limit: usize) -> Vec<Entry> {
    let text = std::fs::read_to_string(history_path()).unwrap_or_default();
    let q = query.map(str::to_lowercase);
    text.lines()
        .rev()
        .filter_map(|l| serde_json::from_str::<Entry>(l).ok())
        .filter(|e| source_id.is_none_or(|s| e.source_id == s))
        .filter(|e| q.as_ref().is_none_or(|q| e.sql.to_lowercase().contains(q.as_str())))
        .take(limit)
        .collect()
}

pub fn clear() -> Result<(), String> {
    match std::fs::remove_file(history_path()) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

pub fn favorites() -> Vec<Favorite> {
    std::fs::read_to_string(favorites_path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

pub fn save_favorite(f: Favorite, remove: bool) -> Result<Vec<Favorite>, String> {
    let mut list = favorites();
    list.retain(|x| x.name != f.name);
    if !remove {
        list.push(f);
    }
    list.sort_by_key(|a| a.name.to_lowercase());
    let mut file = open_private(&favorites_path(), false).map_err(|e| e.to_string())?;
    file.write_all(serde_json::to_string_pretty(&list).map_err(|e| e.to_string())?.as_bytes())
        .map_err(|e| e.to_string())?;
    Ok(list)
}
