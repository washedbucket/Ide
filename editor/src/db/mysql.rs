//! The MySQL and MariaDB driver, on the protocol written in `mywire`.

use super::driver::{Canceller, Driver, Timer, text_cell_for_type};
use super::mywire::{Client, Config, Ssl};
use super::{
    Catalog, Cell, Column, ColumnInfo, DbResult, Dialect, ForeignKey, Index, Kind, QueryResult, Routine, Schema, Table,
    Trigger,
};
use std::sync::Arc;
use std::time::Duration;

pub struct Mysql {
    conn: Client,
    config: Arc<Config>,
}

pub struct Params<'a> {
    pub host: &'a str,
    pub port: u16,
    pub user: &'a str,
    pub password: Option<&'a str>,
    pub database: &'a str,
    pub ssl: &'a str,
}

fn err(e: super::mywire::Error) -> String {
    e.to_string()
}

fn lit(s: &str) -> String {
    Dialect::Mysql.string_literal(s)
}

fn to_cell(value: Option<Vec<u8>>, ty: &str) -> Cell {
    match value {
        None => Cell::Null,
        Some(bytes) if matches!(ty, "blob" | "varbinary" | "binary" | "geometry" | "bit") => Cell::Bytes(bytes),
        Some(bytes) => text_cell_for_type(ty, Some(&String::from_utf8_lossy(&bytes))),
    }
}

impl Mysql {
    pub fn connect(p: &Params) -> DbResult<Mysql> {
        let ssl = match p.ssl {
            "disable" => Ssl::Disable,
            "prefer" | "" => Ssl::Prefer,
            "verify-ca" => Ssl::Require(netwrd::tls::Check::Chain),
            "verify-full" => Ssl::Require(netwrd::tls::Check::Full),
            _ => Ssl::Require(netwrd::tls::Check::Nothing),
        };
        let config = Arc::new(Config {
            host: p.host.into(),
            port: p.port,
            user: p.user.into(),
            password: p.password.map(str::to_string),
            database: p.database.into(),
            ssl,
            timeout: Duration::from_secs(10),
        });
        Ok(Mysql { conn: Client::connect(&config).map_err(err)?, config })
    }

    fn strings(&mut self, sql: &str) -> DbResult<Vec<Vec<String>>> {
        let outcome = self.conn.query(sql).map_err(err)?;
        Ok(outcome
            .rows
            .into_iter()
            .map(|r| {
                r.into_iter().map(|v| v.map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default()).collect()
            })
            .collect())
    }
}

impl Driver for Mysql {
    fn kind(&self) -> Kind {
        Kind::Mysql
    }

    fn as_any(&mut self) -> &mut dyn std::any::Any {
        self
    }

    fn server_version(&mut self) -> DbResult<String> {
        Ok(self
            .strings("SELECT CONCAT(@@version_comment, ' ', VERSION())")?
            .first()
            .map(|r| r[0].clone())
            .unwrap_or_default())
    }

    fn execute(&mut self, sql: &str, max_rows: usize) -> DbResult<QueryResult> {
        let timer = Timer::start();
        let outcome = self.conn.query(sql).map_err(err)?;
        let columns: Vec<Column> =
            outcome.columns.iter().map(|c| Column { name: c.name.clone(), type_name: c.type_name().into() }).collect();
        let truncated = max_rows > 0 && outcome.rows.len() > max_rows;
        let rows = outcome
            .rows
            .into_iter()
            .take(if max_rows > 0 { max_rows } else { usize::MAX })
            .map(|r| {
                r.into_iter()
                    .enumerate()
                    .map(|(i, v)| to_cell(v, columns.get(i).map_or("", |c| &c.type_name)))
                    .collect()
            })
            .collect();
        let affected = outcome.affected;
        let mut notices = Vec::new();
        if outcome.warnings > 0 {
            for w in self.strings("SHOW WARNINGS").unwrap_or_default() {
                notices.push(w.join(" "));
            }
        }
        let has_rows = !columns.is_empty();
        Ok(QueryResult {
            statement: sql.into(),
            columns,
            rows,
            affected: (!has_rows).then_some(affected),
            truncated,
            elapsed_ms: timer.ms(),
            notices,
        })
    }

    fn schemas(&mut self) -> DbResult<Vec<String>> {
        Ok(self
            .strings("SELECT schema_name FROM information_schema.schemata WHERE schema_name NOT IN ('information_schema','performance_schema','mysql','sys') ORDER BY schema_name")?
            .into_iter()
            .map(|r| r[0].clone())
            .collect())
    }

    fn current_schema(&mut self) -> DbResult<String> {
        Ok(self.strings("SELECT COALESCE(DATABASE(), '')")?.first().map(|r| r[0].clone()).unwrap_or_default())
    }

    fn catalog(&mut self, schema: &str) -> DbResult<Catalog> {
        let s = lit(schema);
        let mut tables: Vec<Table> = self
            .strings(&format!("SELECT table_name, table_type, COALESCE(table_comment, ''), COALESCE(table_rows, -1) FROM information_schema.tables WHERE table_schema = {s} ORDER BY table_name"))?
            .into_iter()
            .map(|r| Table {
                name: r[0].clone(),
                kind: if r[1].contains("VIEW") { "view".into() } else { "table".into() },
                comment: r[2].clone(),
                row_estimate: r[3].parse().ok().filter(|n: &i64| *n >= 0),
                ..Default::default()
            })
            .collect();
        let pos = |t: &Vec<Table>, n: &str| t.iter().position(|x| x.name == n);
        for r in self.strings(&format!(
            "SELECT table_name, column_name, column_type, is_nullable, column_default, column_key, extra, COALESCE(column_comment, '') , (column_default IS NULL)
             FROM information_schema.columns WHERE table_schema = {s} ORDER BY table_name, ordinal_position"
        ))? {
            if let Some(i) = pos(&tables, &r[0]) {
                tables[i].columns.push(ColumnInfo {
                    name: r[1].clone(),
                    data_type: r[2].clone(),
                    nullable: r[3] == "YES",
                    default: (r[8] != "1").then(|| r[4].clone()),
                    auto_increment: r[6].contains("auto_increment"),
                    comment: r[7].clone(),
                    ..Default::default()
                });
            }
        }
        for r in self.strings(&format!(
            "SELECT table_name, index_name, non_unique, column_name FROM information_schema.statistics WHERE table_schema = {s} ORDER BY table_name, index_name, seq_in_index"
        ))? {
            let Some(i) = pos(&tables, &r[0]) else { continue };
            let primary = r[1] == "PRIMARY";
            if primary && let Some(c) = tables[i].columns.iter_mut().find(|c| c.name == r[3]) {
                c.primary_key = true;
            }
            match tables[i].indexes.iter_mut().find(|x| x.name == r[1]) {
                Some(ix) => ix.columns.push(r[3].clone()),
                None => tables[i].indexes.push(Index { name: r[1].clone(), columns: vec![r[3].clone()], unique: r[2] == "0", primary }),
            }
        }
        for t in &mut tables {
            if let Some(pk) = t.indexes.iter().find(|x| x.primary).cloned() {
                for (n, name) in pk.columns.iter().enumerate() {
                    if let Some(c) = t.columns.iter_mut().find(|c| &c.name == name) {
                        c.pk_position = n as u32 + 1;
                    }
                }
            }
        }
        for r in self.strings(&format!(
            "SELECT k.table_name, k.constraint_name, k.column_name, k.referenced_table_schema, k.referenced_table_name, k.referenced_column_name, rc.delete_rule, rc.update_rule
             FROM information_schema.key_column_usage k JOIN information_schema.referential_constraints rc
               ON rc.constraint_schema = k.constraint_schema AND rc.constraint_name = k.constraint_name
             WHERE k.table_schema = {s} AND k.referenced_table_name IS NOT NULL ORDER BY k.table_name, k.constraint_name, k.ordinal_position"
        ))? {
            let Some(i) = pos(&tables, &r[0]) else { continue };
            match tables[i].foreign_keys.iter_mut().find(|f| f.name == r[1]) {
                Some(f) => {
                    f.columns.push(r[2].clone());
                    f.ref_columns.push(r[5].clone());
                }
                None => tables[i].foreign_keys.push(ForeignKey {
                    name: r[1].clone(),
                    columns: vec![r[2].clone()],
                    ref_schema: r[3].clone(),
                    ref_table: r[4].clone(),
                    ref_columns: vec![r[5].clone()],
                    on_delete: r[6].clone(),
                    on_update: r[7].clone(),
                }),
            }
        }
        for r in self.strings(&format!(
            "SELECT event_object_table, trigger_name, action_timing, event_manipulation, action_statement FROM information_schema.triggers WHERE trigger_schema = {s}"
        ))? {
            if let Some(i) = pos(&tables, &r[0]) {
                tables[i].triggers.push(Trigger { name: r[1].clone(), timing: r[2].clone(), event: r[3].clone(), definition: r[4].clone() });
            }
        }
        let routines = self
            .strings(&format!(
                "SELECT routine_name, LOWER(routine_type), COALESCE(dtd_identifier, ''), COALESCE(routine_definition, '') FROM information_schema.routines WHERE routine_schema = {s} ORDER BY routine_name"
            ))?
            .into_iter()
            .map(|r| Routine { name: r[0].clone(), kind: r[1].clone(), arguments: String::new(), returns: r[2].clone(), definition: r[3].clone() })
            .collect();
        Ok(Catalog { schemas: vec![Schema { name: schema.into(), tables, routines, sequences: Vec::new() }] })
    }

    fn ddl(&mut self, schema: &str, name: &str, kind: &str) -> DbResult<String> {
        let what = match kind {
            "view" => "VIEW",
            "procedure" => "PROCEDURE",
            "function" => "FUNCTION",
            "trigger" => "TRIGGER",
            _ => "TABLE",
        };
        let q = Dialect::Mysql.qualified(Some(schema), name);
        let rows = self.strings(&format!("SHOW CREATE {what} {q}"))?;
        let r = rows.first().ok_or_else(|| format!("no object named {name}"))?;
        let idx = if what == "TABLE" || what == "VIEW" { 1 } else { 2 };
        Ok(format!("{};", r.get(idx).cloned().unwrap_or_default()))
    }

    fn explain(&mut self, sql: &str, analyze: bool) -> DbResult<QueryResult> {
        let mut r = if analyze && super::is_read_only_statement(sql) {
            self.execute(&format!("EXPLAIN ANALYZE {sql}"), 0)?
        } else {
            self.execute(&format!("EXPLAIN {sql}"), 0)?
        };
        r.statement = sql.into();
        Ok(r)
    }

    fn canceller(&self) -> Option<Canceller> {
        let (id, config) = (self.conn.connection_id, self.config.clone());
        Some(Arc::new(move || {
            let mut c = Client::connect(&config).map_err(err)?;
            c.query_drop(&format!("KILL QUERY {id}")).map_err(err)
        }))
    }

    fn set_read_only(&mut self) -> DbResult<()> {
        self.conn.query_drop("SET SESSION TRANSACTION READ ONLY").map_err(err)
    }

    fn begin(&mut self) -> DbResult<()> {
        self.conn.query_drop("START TRANSACTION").map_err(err)
    }

    fn processes(&mut self) -> DbResult<QueryResult> {
        self.execute("SHOW FULL PROCESSLIST", 0)
    }

    fn kill(&mut self, id: &str, terminate: bool) -> DbResult<()> {
        let pid: u64 = id.parse().map_err(|_| "invalid process id".to_string())?;
        self.conn.query_drop(&if terminate { format!("KILL {pid}") } else { format!("KILL QUERY {pid}") }).map_err(err)
    }
}
