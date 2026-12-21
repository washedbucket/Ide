//! The IDE's database tools: data sources, drivers, sessions, completion, formatting, inspections, diffs, history and
//! the shared cell, kind and dialect types.

pub mod commands;
pub mod complete;
pub mod data;
pub mod diff;
pub mod driver;
pub mod export;
pub mod extra;
pub mod format;
pub mod history;
pub mod inspect;
#[cfg(test)]
mod live_tests;
pub mod middleware;
#[cfg(feature = "mysql")]
pub mod mysql;
#[cfg(feature = "mysql")]
mod mywire;
#[cfg(feature = "postgres")]
mod pgwire;
#[cfg(feature = "postgres")]
pub mod postgres;
pub mod redis;
pub mod session;
pub mod source;
pub mod split;
#[cfg(feature = "sqlite")]
pub mod sqlite;
pub mod tools;
pub mod tunnel;
#[cfg(any(feature = "postgres", feature = "mysql"))]
mod wire;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Hash)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Sqlite,
    Postgres,
    Mysql,
    Redis,
    Clickhouse,
    Duckdb,
    Elastic,
    Mongo,
}

impl Kind {
    pub fn is_sql(self) -> bool {
        !matches!(self, Kind::Redis | Kind::Mongo)
    }

    pub fn file_based(self) -> bool {
        matches!(self, Kind::Sqlite | Kind::Duckdb)
    }

    pub fn default_port(self) -> u16 {
        match self {
            Kind::Sqlite => 0,
            Kind::Postgres => 5432,
            Kind::Mysql => 3306,
            Kind::Redis => 6379,
            Kind::Clickhouse => 8123,
            Kind::Duckdb => 0,
            Kind::Elastic => 9200,
            Kind::Mongo => 27017,
        }
    }

    pub fn dialect(self) -> Dialect {
        match self {
            Kind::Sqlite => Dialect::Sqlite,
            Kind::Postgres => Dialect::Postgres,
            Kind::Mysql => Dialect::Mysql,
            Kind::Duckdb => Dialect::Postgres,
            Kind::Redis | Kind::Clickhouse | Kind::Elastic | Kind::Mongo => Dialect::Generic,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Dialect {
    Generic,
    Sqlite,
    Postgres,
    Mysql,
}

impl Dialect {
    pub fn parse(s: &str) -> Dialect {
        match s.to_ascii_lowercase().as_str() {
            "sqlite" => Dialect::Sqlite,
            "postgres" | "postgresql" | "pg" => Dialect::Postgres,
            "mysql" | "mariadb" => Dialect::Mysql,
            _ => Dialect::Generic,
        }
    }

    pub fn quote_ident(self, name: &str) -> String {
        match self {
            Dialect::Mysql => format!("`{}`", name.replace('`', "``")),
            _ => format!("\"{}\"", name.replace('"', "\"\"")),
        }
    }

    pub fn qualified(self, schema: Option<&str>, name: &str) -> String {
        match schema {
            Some(s) if !(s.is_empty() || self == Dialect::Sqlite && s == "main") => {
                format!("{}.{}", self.quote_ident(s), self.quote_ident(name))
            }
            _ => self.quote_ident(name),
        }
    }

    pub fn literal(self, v: &Cell) -> String {
        match v {
            Cell::Null => "NULL".into(),
            Cell::Bool(b) => match self {
                Dialect::Sqlite => (if *b { "1" } else { "0" }).into(),
                _ => (if *b { "TRUE" } else { "FALSE" }).into(),
            },
            Cell::Int(i) => i.to_string(),
            Cell::Float(f) if f.is_finite() => f.to_string(),
            Cell::Float(_) => "NULL".into(),
            Cell::Text(s) => self.string_literal(s),
            Cell::Bytes(b) => {
                let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
                match self {
                    Dialect::Postgres => format!("'\\x{hex}'::bytea"),
                    _ => format!("X'{hex}'"),
                }
            }
        }
    }

    pub fn string_literal(self, s: &str) -> String {
        let body = s.replace('\'', "''");
        match self {
            Dialect::Mysql => format!("'{}'", body.replace('\\', "\\\\")),
            Dialect::Postgres if s.contains('\\') => format!("'{body}'"),
            _ => format!("'{body}'"),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Cell {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
    Bytes(Vec<u8>),
}

impl Cell {
    pub fn as_text(&self) -> String {
        match self {
            Cell::Null => String::new(),
            Cell::Bool(b) => b.to_string(),
            Cell::Int(i) => i.to_string(),
            Cell::Float(f) => f.to_string(),
            Cell::Text(s) => s.clone(),
            Cell::Bytes(b) => b.iter().map(|x| format!("{x:02x}")).collect(),
        }
    }

    pub fn from_json(v: &serde_json::Value) -> Cell {
        match v {
            serde_json::Value::Null => Cell::Null,
            serde_json::Value::Bool(b) => Cell::Bool(*b),
            serde_json::Value::Number(n) => {
                n.as_i64().map(Cell::Int).or_else(|| n.as_f64().map(Cell::Float)).unwrap_or(Cell::Null)
            }
            serde_json::Value::String(s) => Cell::Text(s.clone()),
            serde_json::Value::Object(o) if o.contains_key("$bytes") => {
                let hex = o["$bytes"].as_str().unwrap_or("");
                Cell::Bytes(
                    (0..hex.len() / 2).filter_map(|i| u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok()).collect(),
                )
            }
            other => Cell::Text(other.to_string()),
        }
    }
}

impl Serialize for Cell {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        match self {
            Cell::Null => s.serialize_none(),
            Cell::Bool(b) => s.serialize_bool(*b),
            Cell::Int(i) if i.unsigned_abs() > (1u64 << 53) => s.serialize_str(&i.to_string()),
            Cell::Int(i) => s.serialize_i64(*i),
            Cell::Float(f) if f.is_finite() => s.serialize_f64(*f),
            Cell::Float(f) => s.serialize_str(&f.to_string()),
            Cell::Text(t) => s.serialize_str(t),
            Cell::Bytes(b) => {
                let shown = &b[..b.len().min(4096)];
                let mut m = s.serialize_map(Some(2))?;
                m.serialize_entry("$bytes", &shown.iter().map(|x| format!("{x:02x}")).collect::<String>())?;
                m.serialize_entry("len", &b.len())?;
                m.end()
            }
        }
    }
}

impl<'de> Deserialize<'de> for Cell {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = serde_json::Value::deserialize(d)?;
        Ok(Cell::from_json(&v))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct Column {
    pub name: String,
    pub type_name: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct QueryResult {
    pub statement: String,
    pub columns: Vec<Column>,
    pub rows: Vec<Vec<Cell>>,
    pub affected: Option<u64>,
    pub truncated: bool,
    pub elapsed_ms: u64,
    pub notices: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct Catalog {
    pub schemas: Vec<Schema>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct Schema {
    pub name: String,
    pub tables: Vec<Table>,
    pub routines: Vec<Routine>,
    pub sequences: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default, PartialEq)]
pub struct Table {
    pub name: String,
    pub kind: String,
    pub columns: Vec<ColumnInfo>,
    pub indexes: Vec<Index>,
    pub foreign_keys: Vec<ForeignKey>,
    pub triggers: Vec<Trigger>,
    pub comment: String,
    pub row_estimate: Option<i64>,
    pub definition: String,
}

impl Table {
    pub fn primary_key(&self) -> Vec<String> {
        let mut pk: Vec<&ColumnInfo> = self.columns.iter().filter(|c| c.primary_key).collect();
        pk.sort_by_key(|c| c.pk_position);
        pk.into_iter().map(|c| c.name.clone()).collect()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Default, PartialEq)]
pub struct ColumnInfo {
    pub name: String,
    pub data_type: String,
    pub nullable: bool,
    pub default: Option<String>,
    pub primary_key: bool,
    pub pk_position: u32,
    pub auto_increment: bool,
    pub comment: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default, PartialEq)]
pub struct Index {
    pub name: String,
    pub columns: Vec<String>,
    pub unique: bool,
    pub primary: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default, PartialEq)]
pub struct ForeignKey {
    pub name: String,
    pub columns: Vec<String>,
    pub ref_schema: String,
    pub ref_table: String,
    pub ref_columns: Vec<String>,
    pub on_delete: String,
    pub on_update: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default, PartialEq)]
pub struct Trigger {
    pub name: String,
    pub timing: String,
    pub event: String,
    pub definition: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default, PartialEq)]
pub struct Routine {
    pub name: String,
    pub kind: String,
    pub arguments: String,
    pub returns: String,
    pub definition: String,
}

pub type DbResult<T> = Result<T, String>;

pub fn is_read_only_statement(sql: &str) -> bool {
    let dml = ["INSERT", "UPDATE", "DELETE", "MERGE", "CREATE", "DROP", "ALTER", "TRUNCATE"];
    match split::first_keyword(sql).as_str() {
        "SELECT" => !split::contains_keyword(sql, &["INTO"]),
        "VALUES" | "SHOW" | "DESCRIBE" | "DESC" | "TABLE" | "SET" | "USE" | "BEGIN" | "COMMIT" | "ROLLBACK"
        | "START" => true,
        "EXPLAIN" => !(split::contains_keyword(sql, &["ANALYZE"]) && split::contains_keyword(sql, &dml)),
        "WITH" => !split::contains_keyword(sql, &dml),
        "PRAGMA" => !sql.contains('='),
        _ => false,
    }
}

pub fn add_limit(sql: &str, dialect: Dialect, limit: usize) -> Option<String> {
    if dialect == Dialect::Generic {
        return None;
    }
    let toks = complete::lex(sql, dialect);
    let first = toks.first()?.upper();
    if first != "SELECT" && first != "WITH" && first != "VALUES" {
        return None;
    }
    let mut depth = 0i32;
    for t in &toks {
        match t.text.as_str() {
            "(" => depth += 1,
            ")" => depth -= 1,
            _ if depth == 0 => {
                if matches!(
                    t.upper().as_str(),
                    "LIMIT"
                        | "FETCH"
                        | "OFFSET"
                        | "INTO"
                        | "FOR"
                        | "PROCEDURE"
                        | "INSERT"
                        | "UPDATE"
                        | "DELETE"
                        | "TOP"
                ) {
                    return None;
                }
            }
            _ => {}
        }
    }
    let body = sql.trim_end().trim_end_matches(';').trim_end();
    let tail_comment = toks.last().is_some_and(|t| t.end < body.len());
    Some(format!("{body}{} LIMIT {}", if tail_comment { "\n" } else { "" }, limit + 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_and_read_only_detection() {
        assert_eq!(add_limit("select * from t;", Dialect::Postgres, 10).unwrap(), "select * from t LIMIT 11");
        assert!(add_limit("select * from t limit 5", Dialect::Postgres, 10).is_none());
        assert!(add_limit("select * from (select 1 limit 1) x", Dialect::Postgres, 10).is_some());
        assert!(add_limit("select 1 -- note", Dialect::Postgres, 10).unwrap().ends_with("\n LIMIT 11"));
        assert!(add_limit("insert into t select 1", Dialect::Postgres, 10).is_none());
        assert!(is_read_only_statement("select 1"));
        assert!(!is_read_only_statement("select * into t2 from t"));
        assert!(!is_read_only_statement("with x as (delete from t) select 1"));
        assert!(!is_read_only_statement("explain analyze delete from t"));
        assert!(is_read_only_statement("explain select 1"));
        assert!(!is_read_only_statement("update t set a = 1"));
    }
}
