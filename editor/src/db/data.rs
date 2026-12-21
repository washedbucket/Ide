//! Browsing and editing table data: paged and counted queries, the statements that apply edited cells, renames and
//! searches across tables, and reading connection URLs.

use super::source::DataSource;
use super::{Cell, Dialect, Kind, Table, split};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

pub fn single_fragment(s: &str, d: Dialect) -> Result<(), String> {
    if s.trim().is_empty() {
        return Ok(());
    }
    let parts = split::split(s, d);
    if parts.len() > 1 || s.trim_end().ends_with(';') {
        return Err("filters and sort orders cannot contain `;`".into());
    }
    Ok(())
}

pub fn page_query(
    d: Dialect,
    schema: &str,
    table: &str,
    filter: &str,
    order: &str,
    limit: usize,
    offset: usize,
) -> Result<String, String> {
    single_fragment(filter, d)?;
    single_fragment(order, d)?;
    let mut sql = format!("SELECT * FROM {}", d.qualified(Some(schema), table));
    if !filter.trim().is_empty() {
        sql.push_str(&format!(" WHERE {}", filter.trim()));
    }
    if !order.trim().is_empty() {
        sql.push_str(&format!(" ORDER BY {}", order.trim()));
    }
    sql.push_str(&format!(" LIMIT {limit}"));
    if offset > 0 {
        sql.push_str(&format!(" OFFSET {offset}"));
    }
    Ok(sql)
}

pub fn count_query(d: Dialect, schema: &str, table: &str, filter: &str) -> Result<String, String> {
    single_fragment(filter, d)?;
    let mut sql = format!("SELECT COUNT(*) FROM {}", d.qualified(Some(schema), table));
    if !filter.trim().is_empty() {
        sql.push_str(&format!(" WHERE {}", filter.trim()));
    }
    Ok(sql)
}

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "op", rename_all = "lowercase")]
pub enum Edit {
    Update { key: BTreeMap<String, Cell>, set: BTreeMap<String, Cell> },
    Insert { values: BTreeMap<String, Cell> },
    Delete { key: BTreeMap<String, Cell> },
}

fn where_clause(key: &BTreeMap<String, Cell>, d: Dialect) -> Result<String, String> {
    if key.is_empty() {
        return Err("the row has no key values; refusing to edit without a WHERE clause".into());
    }
    Ok(key
        .iter()
        .map(|(c, v)| match v {
            Cell::Null => format!("{} IS NULL", d.quote_ident(c)),
            _ => format!("{} = {}", d.quote_ident(c), d.literal(v)),
        })
        .collect::<Vec<_>>()
        .join(" AND "))
}

#[derive(Serialize, Debug)]
pub struct EditPlan {
    pub statements: Vec<String>,
    pub expect_one: Vec<bool>,
    pub key_columns: Vec<String>,
    pub warning: Option<String>,
}

pub fn plan_edits(table: &Table, schema: &str, edits: &[Edit], d: Dialect) -> Result<EditPlan, String> {
    let pk = table.primary_key();
    let unique: Option<Vec<String>> = table.indexes.iter().find(|i| i.unique && !i.primary).map(|i| i.columns.clone());
    let key_columns = if !pk.is_empty() { pk.clone() } else { unique.clone().unwrap_or_default() };
    let warning = key_columns.is_empty().then(|| "This table has no primary key or unique index; rows are matched on every column and duplicates are rejected".to_string());
    let target = d.qualified(Some(schema), &table.name);
    let reduce = |key: &BTreeMap<String, Cell>| -> BTreeMap<String, Cell> {
        if key_columns.is_empty() {
            key.clone()
        } else {
            key.iter().filter(|(k, _)| key_columns.contains(k)).map(|(k, v)| (k.clone(), v.clone())).collect()
        }
    };
    let known = |c: &String| table.columns.is_empty() || table.columns.iter().any(|x| &x.name == c);
    let mut statements = Vec::new();
    let mut expect_one = Vec::new();
    for e in edits {
        match e {
            Edit::Update { key, set } => {
                if set.is_empty() {
                    continue;
                }
                if let Some(bad) = set.keys().chain(key.keys()).find(|c| !known(c)) {
                    return Err(format!("unknown column {bad}"));
                }
                let k = reduce(key);
                if !key_columns.is_empty() && k.len() != key_columns.len() {
                    return Err(format!("missing key column values ({})", key_columns.join(", ")));
                }
                let sets = set
                    .iter()
                    .map(|(c, v)| format!("{} = {}", d.quote_ident(c), d.literal(v)))
                    .collect::<Vec<_>>()
                    .join(", ");
                statements.push(format!("UPDATE {target} SET {sets} WHERE {}", where_clause(&k, d)?));
                expect_one.push(true);
            }
            Edit::Insert { values } => {
                if let Some(bad) = values.keys().find(|c| !known(c)) {
                    return Err(format!("unknown column {bad}"));
                }
                if values.is_empty() {
                    statements.push(match d {
                        Dialect::Mysql => format!("INSERT INTO {target} () VALUES ()"),
                        _ => format!("INSERT INTO {target} DEFAULT VALUES"),
                    });
                } else {
                    let cols = values.keys().map(|c| d.quote_ident(c)).collect::<Vec<_>>().join(", ");
                    let vals = values.values().map(|v| d.literal(v)).collect::<Vec<_>>().join(", ");
                    statements.push(format!("INSERT INTO {target} ({cols}) VALUES ({vals})"));
                }
                expect_one.push(false);
            }
            Edit::Delete { key } => {
                let k = reduce(key);
                if !key_columns.is_empty() && k.len() != key_columns.len() {
                    return Err(format!("missing key column values ({})", key_columns.join(", ")));
                }
                statements.push(format!("DELETE FROM {target} WHERE {}", where_clause(&k, d)?));
                expect_one.push(true);
            }
        }
    }
    Ok(EditPlan { statements, expect_one, key_columns, warning })
}

pub fn template(table: &Table, schema: &str, kind: &str, d: Dialect) -> Result<String, String> {
    let target = d.qualified(Some(schema), &table.name);
    let cols: Vec<String> = table.columns.iter().map(|c| d.quote_ident(&c.name)).collect();
    let pk = table.primary_key();
    let pk_where = if pk.is_empty() {
        "<condition>".to_string()
    } else {
        pk.iter().map(|c| format!("{} = :{c}", d.quote_ident(c))).collect::<Vec<_>>().join(" AND ")
    };
    Ok(match kind {
        "select" => format!(
            "SELECT {}\nFROM {target}\nWHERE {pk_where};",
            if cols.is_empty() { "*".into() } else { cols.join(",\n       ") }
        ),
        "insert" => {
            let ins: Vec<&super::ColumnInfo> = table.columns.iter().filter(|c| !c.auto_increment).collect();
            format!(
                "INSERT INTO {target} ({})\nVALUES ({});",
                ins.iter().map(|c| d.quote_ident(&c.name)).collect::<Vec<_>>().join(", "),
                ins.iter().map(|c| format!(":{}", c.name)).collect::<Vec<_>>().join(", ")
            )
        }
        "update" => format!(
            "UPDATE {target}\nSET {}\nWHERE {pk_where};",
            table
                .columns
                .iter()
                .filter(|c| !pk.contains(&c.name))
                .map(|c| format!("{} = :{}", d.quote_ident(&c.name), c.name))
                .collect::<Vec<_>>()
                .join(",\n    ")
        ),
        "delete" => format!("DELETE FROM {target}\nWHERE {pk_where};"),
        "count" => format!("SELECT COUNT(*) FROM {target};"),
        "create" => super::diff::create_sql(table, schema, d),
        "drop" => format!("DROP {} {target};", if table.kind.contains("view") { "VIEW" } else { "TABLE" }),
        "truncate" => match d {
            Dialect::Sqlite => format!("DELETE FROM {target};"),
            _ => format!("TRUNCATE TABLE {target};"),
        },
        other => return Err(format!("unknown template `{other}`")),
    })
}

pub fn rename_sql(
    schema: &str,
    table: &str,
    column: Option<&str>,
    new_name: &str,
    d: Dialect,
) -> Result<String, String> {
    if new_name.trim().is_empty() {
        return Err("the new name is empty".into());
    }
    let target = d.qualified(Some(schema), table);
    Ok(match column {
        Some(c) => format!("ALTER TABLE {target} RENAME COLUMN {} TO {};", d.quote_ident(c), d.quote_ident(new_name)),
        None => match d {
            Dialect::Mysql => format!("RENAME TABLE {target} TO {};", d.qualified(Some(schema), new_name)),
            _ => format!("ALTER TABLE {target} RENAME TO {};", d.quote_ident(new_name)),
        },
    })
}

pub fn search_queries(table: &Table, schema: &str, term: &str, d: Dialect, limit: usize) -> Option<String> {
    let textual: Vec<&super::ColumnInfo> = table
        .columns
        .iter()
        .filter(|c| {
            let t = c.data_type.to_ascii_lowercase();
            t.is_empty()
                || ["char", "text", "clob", "json", "uuid", "enum", "name", "citext", "varchar", "string"]
                    .iter()
                    .any(|x| t.contains(x))
        })
        .collect();
    if textual.is_empty() || table.kind.contains("keyspace") {
        return None;
    }
    let pattern =
        d.string_literal(&format!("%{}%", term.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")));
    let esc = match d {
        Dialect::Mysql => " ESCAPE '\\\\'",
        _ => " ESCAPE '\\'",
    };
    let cond = textual
        .iter()
        .map(|c| match d {
            Dialect::Postgres => format!("CAST({} AS TEXT) ILIKE {pattern}{esc}", d.quote_ident(&c.name)),
            _ => format!("{} LIKE {pattern}{esc}", d.quote_ident(&c.name)),
        })
        .collect::<Vec<_>>()
        .join(" OR ");
    Some(format!("SELECT * FROM {} WHERE {cond} LIMIT {limit}", d.qualified(Some(schema), &table.name)))
}

#[derive(Serialize, Debug, PartialEq)]
pub struct Detected {
    pub source: DataSource,
    pub reason: String,
    pub password_hint: String,
}

pub fn parse_url(url: &str) -> Option<DataSource> {
    let (scheme, rest) = url.trim().trim_matches(['"', '\'']).split_once("://")?;
    let kind = match scheme.split('+').next()? {
        "postgres" | "postgresql" => Kind::Postgres,
        "mysql" | "mariadb" => Kind::Mysql,
        "redis" | "rediss" => Kind::Redis,
        "clickhouse" | "ch" => Kind::Clickhouse,
        "mongodb" | "mongodb+srv" => Kind::Mongo,
        "elasticsearch" | "opensearch" | "es" => Kind::Elastic,
        "duckdb" => {
            return Some(DataSource {
                kind: Kind::Duckdb,
                file: rest.trim_start_matches('/').to_string(),
                ..Default::default()
            });
        }
        "sqlite" | "file" => {
            return Some(DataSource {
                kind: Kind::Sqlite,
                file: rest.trim_start_matches('/').to_string().replace("//", "/"),
                ..Default::default()
            });
        }
        _ => return None,
    };
    let (auth, hostpart) = match rest.rsplit_once('@') {
        Some((a, h)) => (Some(a), h),
        None => (None, rest),
    };
    let (hostport, path) = hostpart.split_once('/').unwrap_or((hostpart, ""));
    let (host, port) = match hostport.rsplit_once(':') {
        Some((h, p)) if p.chars().all(|c| c.is_ascii_digit()) => (h, p.parse().unwrap_or(0)),
        _ => (hostport, 0),
    };
    let user = auth.map(|a| a.split(':').next().unwrap_or("").to_string()).unwrap_or_default();
    let database = path.split('?').next().unwrap_or("").to_string();
    let ssl = if url.contains("sslmode=require") || scheme == "rediss" { "require" } else { "prefer" };
    Some(DataSource {
        kind,
        host: if host.is_empty() { "localhost".into() } else { host.into() },
        port,
        user,
        database,
        ssl: ssl.into(),
        ..Default::default()
    })
}

pub fn detect(root: &Path) -> Vec<Detected> {
    let mut out: Vec<Detected> = Vec::new();
    let mut add = |mut s: DataSource, reason: String, hint: &str| {
        if out.iter().any(|d| {
            d.source.kind == s.kind
                && d.source.host == s.host
                && d.source.port == s.port
                && d.source.database == s.database
                && d.source.file == s.file
        }) {
            return;
        }
        s.name = s.label();
        s.scope = "project".into();
        out.push(Detected { source: s, reason, password_hint: hint.into() });
    };
    for entry in crate::walkdir::WalkDir::new(root)
        .max_depth(4)
        .into_iter()
        .filter_entry(|e| {
            let n = e.file_name().to_string_lossy();
            !(e.file_type().is_dir()
                && (crate::lang::index::SKIP_DIRS.contains(&n.as_ref()) || n.starts_with('.') && n != ".env"))
        })
        .flatten()
    {
        let p = entry.path();
        if !entry.file_type().is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_lowercase();
        let rel = p.strip_prefix(root).unwrap_or(p).display().to_string();
        if name.ends_with(".sqlite") || name.ends_with(".sqlite3") || name.ends_with(".db") || name.ends_with(".db3") {
            if std::fs::read(p).ok().is_some_and(|b| b.starts_with(b"SQLite format 3")) {
                add(
                    DataSource { kind: Kind::Sqlite, file: p.display().to_string(), ..Default::default() },
                    format!("SQLite file {rel}"),
                    "",
                );
            }
            continue;
        }
        let small = entry.metadata().is_ok_and(|m| m.len() < 256 * 1024);
        if !small {
            continue;
        }
        let is_env = name == ".env" || name.starts_with(".env.") || name.ends_with(".env");
        if is_env
            || name == "application.properties"
            || name == "application.yml"
            || name == "config.toml"
            || name == "settings.py"
            || name == "database.yml"
            || name == "schema.prisma"
        {
            let text = std::fs::read_to_string(p).unwrap_or_default();
            for line in text.lines() {
                let l = line.trim();
                if l.starts_with('#') || l.starts_with("//") {
                    continue;
                }
                for scheme in [
                    "postgres://",
                    "postgresql://",
                    "mysql://",
                    "mariadb://",
                    "redis://",
                    "rediss://",
                    "jdbc:postgresql://",
                    "jdbc:mysql://",
                ] {
                    if let Some(i) = l.find(scheme) {
                        let url: String = l[i..]
                            .trim_start_matches("jdbc:")
                            .chars()
                            .take_while(|c| !c.is_whitespace() && *c != '"' && *c != '\'' && *c != ',')
                            .collect();
                        if let Some(s) = parse_url(&url) {
                            let var = l.split(['=', ':']).next().unwrap_or("").trim().to_string();
                            let hint = if url.contains(':')
                                && url.split("://").nth(1).is_some_and(|r| {
                                    r.split('@').next().is_some_and(|a| a.contains(':')) && r.contains('@')
                                }) {
                                format!("the password is in {rel}; set password_env to a variable holding it")
                            } else {
                                String::new()
                            };
                            add(s, format!("{var} in {rel}"), &hint);
                        }
                    }
                }
            }
        }
        if name == "docker-compose.yml"
            || name == "docker-compose.yaml"
            || name == "compose.yml"
            || name == "compose.yaml"
        {
            let text = std::fs::read_to_string(p).unwrap_or_default();
            let lower = text.to_lowercase();
            for (img, kind, port) in [
                ("image: postgres", Kind::Postgres, 5432),
                ("image: postgis", Kind::Postgres, 5432),
                ("image: mysql", Kind::Mysql, 3306),
                ("image: mariadb", Kind::Mysql, 3306),
                ("image: redis", Kind::Redis, 6379),
            ] {
                if lower.contains(img) {
                    let find = |key: &str| {
                        lower.lines().find_map(|l| {
                            l.trim()
                                .trim_start_matches("- ")
                                .strip_prefix(key)
                                .map(|v| v.trim_start_matches(['=', ':', ' ']).trim().trim_matches('"').to_string())
                        })
                    };
                    let (user, db, pw_var) = match kind {
                        Kind::Postgres => (
                            find("postgres_user").unwrap_or_else(|| "postgres".into()),
                            find("postgres_db").unwrap_or_default(),
                            "POSTGRES_PASSWORD",
                        ),
                        Kind::Mysql => (
                            find("mysql_user").unwrap_or_else(|| "root".into()),
                            find("mysql_database").unwrap_or_default(),
                            "MYSQL_PASSWORD",
                        ),
                        _ => (String::new(), String::new(), ""),
                    };
                    add(
                        DataSource { kind, host: "localhost".into(), port, user, database: db, ..Default::default() },
                        format!("{} service in {rel}", img.trim_start_matches("image: ")),
                        if pw_var.is_empty() { "" } else { pw_var },
                    );
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::ColumnInfo;

    fn table(pk: bool) -> Table {
        Table {
            name: "users".into(),
            kind: "table".into(),
            columns: vec![
                ColumnInfo {
                    name: "id".into(),
                    data_type: "integer".into(),
                    primary_key: pk,
                    pk_position: 1,
                    auto_increment: pk,
                    ..Default::default()
                },
                ColumnInfo { name: "name".into(), data_type: "text".into(), nullable: true, ..Default::default() },
            ],
            ..Default::default()
        }
    }

    #[test]
    fn plans_edits_safely() {
        let mut key = BTreeMap::new();
        key.insert("id".to_string(), Cell::Int(3));
        key.insert("name".to_string(), Cell::Text("old".into()));
        let mut set = BTreeMap::new();
        set.insert("name".to_string(), Cell::Text("O'Neil".into()));
        let plan = plan_edits(
            &table(true),
            "public",
            &[Edit::Update { key: key.clone(), set }, Edit::Delete { key: key.clone() }],
            Dialect::Postgres,
        )
        .unwrap();
        assert_eq!(plan.statements[0], "UPDATE \"public\".\"users\" SET \"name\" = 'O''Neil' WHERE \"id\" = 3");
        assert_eq!(plan.statements[1], "DELETE FROM \"public\".\"users\" WHERE \"id\" = 3");
        let nopk = plan_edits(&table(false), "public", &[Edit::Delete { key }], Dialect::Postgres).unwrap();
        assert!(nopk.warning.is_some() && nopk.statements[0].contains("\"name\" = 'old'"));
        assert!(
            plan_edits(&table(true), "public", &[Edit::Delete { key: BTreeMap::new() }], Dialect::Postgres).is_err()
        );
        assert!(page_query(Dialect::Postgres, "public", "users", "id = 1; drop table users", "", 10, 0).is_err());
        assert_eq!(
            page_query(Dialect::Mysql, "shop", "users", "id > 1", "name desc", 50, 100).unwrap(),
            "SELECT * FROM `shop`.`users` WHERE id > 1 ORDER BY name desc LIMIT 50 OFFSET 100"
        );
        assert!(
            template(&table(true), "public", "insert", Dialect::Postgres)
                .unwrap()
                .contains("(\"name\")\nVALUES (:name)")
        );
        assert_eq!(
            rename_sql("s", "t", Some("a"), "b", Dialect::Mysql).unwrap(),
            "ALTER TABLE `s`.`t` RENAME COLUMN `a` TO `b`;"
        );
        assert!(
            search_queries(&table(true), "public", "50%_", Dialect::Postgres, 5)
                .unwrap()
                .contains("ILIKE '%50\\%\\_%'")
        );
    }

    #[test]
    fn detects_project_databases() {
        let s = parse_url("postgresql://app:secret@db.example.com:6543/shop?sslmode=require").unwrap();
        assert_eq!(
            (s.kind, s.host.as_str(), s.port, s.user.as_str(), s.database.as_str(), s.ssl.as_str()),
            (Kind::Postgres, "db.example.com", 6543, "app", "shop", "require")
        );
        let dir = std::env::temp_dir().join(format!("cascade-ide-detect-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(".env"),
            "DATABASE_URL=\"postgres://u:p@localhost:5432/app\"\nREDIS_URL=redis://localhost:6379/0\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("docker-compose.yml"),
            "services:\n  db:\n    image: mysql:8\n    environment:\n      MYSQL_DATABASE: shop\n",
        )
        .unwrap();
        let mut sq = b"SQLite format 3\0".to_vec();
        sq.extend([0u8; 100]);
        std::fs::write(dir.join("data.db"), sq).unwrap();
        let found = detect(&dir);
        let kinds: Vec<Kind> = found.iter().map(|d| d.source.kind).collect();
        assert!(
            kinds.contains(&Kind::Postgres)
                && kinds.contains(&Kind::Redis)
                && kinds.contains(&Kind::Mysql)
                && kinds.contains(&Kind::Sqlite),
            "{found:?}"
        );
        let pg = found.iter().find(|d| d.source.kind == Kind::Postgres).unwrap();
        assert!(!pg.password_hint.is_empty());
        assert!(!serde_json::to_string(&pg.source).unwrap().contains("\"p\""));
        std::fs::remove_dir_all(dir).ok();
    }
}
