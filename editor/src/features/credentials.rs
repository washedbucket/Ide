//! Stored credentials for the IDE's integrations: an index of names and their secrets in a private file.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

const SERVICE: &str = "cascade-ide";

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Entry {
    pub name: String,
    pub kind: String,
    pub created: u64,
}

fn index_file() -> PathBuf {
    crate::settings::config_dir().join("credentials.json")
}

fn valid(name: &str) -> Result<(), String> {
    if name.is_empty() || name.len() > 200 || name.chars().any(char::is_control) {
        Err("invalid credential name".into())
    } else {
        Ok(())
    }
}

pub fn list() -> Vec<Entry> {
    std::fs::read_to_string(index_file()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn save_index(v: &[Entry]) -> Result<(), String> {
    let f = index_file();
    if let Some(p) = f.parent() {
        std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
    }
    std::fs::write(f, serde_json::to_string_pretty(v).map_err(|e| e.to_string())?).map_err(|e| e.to_string())
}

/// The secrets themselves, sealed with the IDE's vault key (kept like Cascade's own: protected by the system on
/// Windows, a private file elsewhere) instead of the system keychain, so no keychain library is needed.
fn secrets_file() -> PathBuf {
    crate::settings::config_dir().join("credentials.sealed")
}

fn read_secrets() -> Result<std::collections::BTreeMap<String, String>, String> {
    let path = secrets_file();
    if !path.exists() {
        return Ok(Default::default());
    }
    let key = extras::vault::master_key(&crate::settings::config_dir())
        .map_err(|e| format!("the credential vault is locked: {e:#}"))?;
    let sealed = std::fs::read(&path).map_err(|e| e.to_string())?;
    let plain = extras::vault::open(&key, SERVICE, "credentials", &sealed)
        .map_err(|e| format!("the credential store cannot be opened: {e:#}"))?;
    serde_json::from_slice(&plain).map_err(|e| e.to_string())
}

fn write_secrets(secrets: &std::collections::BTreeMap<String, String>) -> Result<(), String> {
    let dir = crate::settings::config_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let key = extras::vault::master_key(&dir).map_err(|e| format!("the credential vault is locked: {e:#}"))?;
    let plain = extras::zeroize::Zeroizing::new(serde_json::to_vec(secrets).map_err(|e| e.to_string())?);
    let sealed = extras::vault::seal(&key, SERVICE, "credentials", &plain).map_err(|e| e.to_string())?;
    extras::fs::write_atomic(&secrets_file(), &sealed).map_err(|e| e.to_string())
}

pub fn set(name: &str, kind: &str, secret: &str) -> Result<(), String> {
    valid(name)?;
    let mut secrets = read_secrets()?;
    secrets.insert(name.to_string(), secret.to_string());
    write_secrets(&secrets)?;
    let mut v = list();
    v.retain(|e| e.name != name);
    let created = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    v.push(Entry { name: name.into(), kind: kind.into(), created });
    v.sort_by(|a, b| a.name.cmp(&b.name));
    save_index(&v)
}

pub fn get(name: &str) -> Option<String> {
    valid(name).ok()?;
    read_secrets().ok()?.get(name).cloned()
}

pub fn delete(name: &str) -> Result<(), String> {
    valid(name)?;
    let mut secrets = read_secrets()?;
    if secrets.remove(name).is_some() {
        write_secrets(&secrets)?;
    }
    let mut v = list();
    v.retain(|e| e.name != name);
    save_index(&v)
}
