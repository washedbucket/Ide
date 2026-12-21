//! Data sources: saved connections with their SSH settings, read from and written to the user's files, with
//! passwords looked up in `.pgpass` where Postgres keeps them.

use super::Kind;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Ssh {
    pub host: String,
    #[serde(default = "ssh_port")]
    pub port: u16,
    #[serde(default)]
    pub user: String,
    #[serde(default)]
    pub key_file: String,
}

fn ssh_port() -> u16 {
    22
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct DataSource {
    pub id: String,
    pub name: String,
    pub kind: Kind,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub database: String,
    pub file: String,
    pub password_env: String,
    pub ssl: String,
    pub ssh: Option<Ssh>,
    pub read_only: bool,
    pub production: bool,
    pub auto_commit: bool,
    pub color: String,
    pub init_sql: String,
    pub schemas: Vec<String>,
    pub options: BTreeMap<String, String>,
    pub scope: String,
}

impl Default for DataSource {
    fn default() -> Self {
        DataSource {
            id: String::new(),
            name: String::new(),
            kind: Kind::Sqlite,
            host: "localhost".into(),
            port: 0,
            user: String::new(),
            database: String::new(),
            file: String::new(),
            password_env: String::new(),
            ssl: "prefer".into(),
            ssh: None,
            read_only: false,
            production: false,
            auto_commit: true,
            color: String::new(),
            init_sql: String::new(),
            schemas: Vec::new(),
            options: BTreeMap::new(),
            scope: "global".into(),
        }
    }
}

impl DataSource {
    pub fn port(&self) -> u16 {
        if self.port == 0 { self.kind.default_port() } else { self.port }
    }

    pub fn label(&self) -> String {
        if !self.name.is_empty() {
            return self.name.clone();
        }
        match self.kind {
            Kind::Sqlite => Path::new(&self.file)
                .file_name()
                .map(|f| f.to_string_lossy().into_owned())
                .unwrap_or_else(|| "SQLite".into()),
            _ => format!("{}@{}", self.database, self.host),
        }
    }

    pub fn resolve_password(&self, given: Option<String>) -> Option<String> {
        if let Some(p) = given.filter(|p| !p.is_empty()) {
            return Some(p);
        }
        if !self.password_env.is_empty()
            && let Ok(v) = std::env::var(&self.password_env)
        {
            return Some(v);
        }
        if !self.id.is_empty()
            && let Some(v) = crate::features::credentials::get(&format!("db:{}", self.id))
        {
            return Some(v);
        }
        if self.kind == Kind::Postgres {
            return pgpass_lookup(&self.host, self.port(), &self.database, &self.user);
        }
        None
    }
}

fn pgpass_lookup(host: &str, port: u16, db: &str, user: &str) -> Option<String> {
    let path = std::env::var_os("PGPASSFILE")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".pgpass")))?;
    let text = std::fs::read_to_string(path).ok()?;
    for line in text.lines() {
        if line.trim_start().starts_with('#') || line.trim().is_empty() {
            continue;
        }
        let mut fields = Vec::new();
        let mut cur = String::new();
        let mut chars = line.chars();
        while let Some(c) = chars.next() {
            match c {
                '\\' => {
                    if let Some(n) = chars.next() {
                        cur.push(n);
                    }
                }
                ':' if fields.len() < 4 => fields.push(std::mem::take(&mut cur)),
                _ => cur.push(c),
            }
        }
        fields.push(cur);
        if fields.len() != 5 {
            continue;
        }
        let m = |pat: &str, v: &str| pat == "*" || pat == v;
        if m(&fields[0], host) && m(&fields[1], &port.to_string()) && m(&fields[2], db) && m(&fields[3], user) {
            return Some(fields[4].clone());
        }
    }
    None
}

pub fn file_for(scope: &str, root: Option<&Path>) -> Option<PathBuf> {
    match scope {
        "project" => root.map(|r| r.join(".cascade-ide/databases.json")),
        _ => Some(crate::settings::config_dir().join("databases.json")),
    }
}

pub fn load(root: Option<&Path>) -> (Vec<DataSource>, Vec<String>) {
    let mut out = Vec::new();
    let mut errors = Vec::new();
    for scope in ["global", "project"] {
        let Some(path) = file_for(scope, root) else {
            continue;
        };
        match crate::settings::read_jsonc(&path) {
            Ok(Some(v)) => match serde_json::from_value::<Vec<DataSource>>(v) {
                Ok(list) => out.extend(list.into_iter().map(|mut d| {
                    d.scope = scope.into();
                    d
                })),
                Err(e) => errors.push(format!("{}: {e}", path.display())),
            },
            Ok(None) => {}
            Err(e) => errors.push(e),
        }
    }
    (out, errors)
}

pub fn save(list: &[DataSource], scope: &str, root: Option<&Path>) -> Result<(), String> {
    let path = file_for(scope, root).ok_or("open a folder to store project data sources")?;
    let items: Vec<&DataSource> = list.iter().filter(|d| d.scope == scope).collect();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let text = serde_json::to_string_pretty(&items).map_err(|e| e.to_string())?;
    std::fs::write(&path, text + "\n").map_err(|e| e.to_string())
}

pub fn new_id(name: &str) -> String {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let slug: String = name.chars().filter(|c| c.is_ascii_alphanumeric()).take(16).collect::<String>().to_lowercase();
    format!("{slug}-{:x}", nanos & 0xffff_ffff)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sources_never_store_passwords() {
        let d = DataSource { kind: Kind::Postgres, user: "u".into(), ..Default::default() };
        let json = serde_json::to_string(&d).unwrap();
        assert!(!json.to_lowercase().contains("\"password\""));
        assert_eq!(d.port(), 5432);
    }

    #[test]
    fn pgpass_parsing() {
        let dir = std::env::temp_dir().join(format!("cascade-ide-pgpass-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("pgpass");
        std::fs::write(&f, "# c\nother:*:*:*:no\nlocalhost:5432:*:bob:s3cr\\:et\n").unwrap();
        unsafe { std::env::set_var("PGPASSFILE", &f) };
        assert_eq!(pgpass_lookup("localhost", 5432, "db", "bob").as_deref(), Some("s3cr:et"));
        assert!(pgpass_lookup("localhost", 5432, "db", "alice").is_none());
        unsafe { std::env::remove_var("PGPASSFILE") };
        std::fs::remove_dir_all(dir).ok();
    }
}
