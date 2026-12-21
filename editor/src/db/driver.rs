//! The interface every database driver implements, and the timing and cell helpers they share.

use super::{Catalog, DbResult, Kind, QueryResult};
use std::sync::Arc;

pub type Canceller = Arc<dyn Fn() -> DbResult<()> + Send + Sync>;

pub trait Driver: Send {
    fn kind(&self) -> Kind;

    fn as_any(&mut self) -> &mut dyn std::any::Any;

    fn server_version(&mut self) -> DbResult<String>;

    fn execute(&mut self, sql: &str, max_rows: usize) -> DbResult<QueryResult>;

    fn schemas(&mut self) -> DbResult<Vec<String>>;

    fn current_schema(&mut self) -> DbResult<String>;

    fn catalog(&mut self, schema: &str) -> DbResult<Catalog>;

    fn ddl(&mut self, schema: &str, name: &str, kind: &str) -> DbResult<String>;

    fn explain(&mut self, sql: &str, analyze: bool) -> DbResult<QueryResult>;

    fn canceller(&self) -> Option<Canceller>;

    fn set_read_only(&mut self) -> DbResult<()>;

    fn begin(&mut self) -> DbResult<()> {
        self.execute("BEGIN", 0).map(|_| ())
    }

    fn commit(&mut self) -> DbResult<()> {
        self.execute("COMMIT", 0).map(|_| ())
    }

    fn rollback(&mut self) -> DbResult<()> {
        self.execute("ROLLBACK", 0).map(|_| ())
    }

    fn processes(&mut self) -> DbResult<QueryResult> {
        Err("this database does not list sessions".into())
    }

    fn kill(&mut self, _id: &str, _terminate: bool) -> DbResult<()> {
        Err("this database does not support killing sessions".into())
    }
}

pub struct Timer(std::time::Instant);

impl Timer {
    pub fn start() -> Timer {
        Timer(std::time::Instant::now())
    }

    pub fn ms(&self) -> u64 {
        self.0.elapsed().as_millis() as u64
    }
}

pub fn text_cell_for_type(type_name: &str, text: Option<&str>) -> super::Cell {
    use super::Cell;
    let Some(t) = text else {
        return Cell::Null;
    };
    let ty = type_name.to_ascii_lowercase();
    let base = ty.split(['(', ' ']).next().unwrap_or("");
    match base {
        "int2" | "int4" | "int8" | "smallint" | "integer" | "bigint" | "int" | "tinyint" | "mediumint" | "oid"
        | "serial" | "bigserial" | "year" => t.parse().map(Cell::Int).unwrap_or_else(|_| Cell::Text(t.into())),
        "float4" | "float8" | "real" | "double" | "float" => {
            t.parse().map(Cell::Float).unwrap_or_else(|_| Cell::Text(t.into()))
        }
        "bool" | "boolean" => match t {
            "t" | "true" | "1" => Cell::Bool(true),
            "f" | "false" | "0" => Cell::Bool(false),
            _ => Cell::Text(t.into()),
        },
        "bytea" => {
            let hex = t.strip_prefix("\\x").unwrap_or(t);
            Cell::Bytes(
                (0..hex.len() / 2).filter_map(|i| u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok()).collect(),
            )
        }
        _ => Cell::Text(t.into()),
    }
}
