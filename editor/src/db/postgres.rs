//! The PostgreSQL driver, on the protocol written in `pgwire`, with TLS when the data source asks for it.

use super::driver::{Canceller, Driver, Timer, text_cell_for_type};
use super::pgwire::{Client, Config, Message, Ssl};
use super::{
    Catalog, Column, ColumnInfo, DbResult, Dialect, ForeignKey, Index, Kind, QueryResult, Routine, Schema, Table,
    Trigger,
};
use std::sync::Arc;
use std::time::Duration;

pub struct Postgres {
    client: Client,
}

pub struct Params<'a> {
    pub host: &'a str,
    pub port: u16,
    pub user: &'a str,
    pub password: Option<&'a str>,
    pub database: &'a str,
    pub ssl: &'a str,
}

fn err(e: super::pgwire::Error) -> String {
    e.to_string()
}

fn lit(s: &str) -> String {
    Dialect::Postgres.string_literal(s)
}

fn pg_array(s: &str) -> Vec<String> {
    let inner = s.trim().trim_start_matches('{').trim_end_matches('}');
    if inner.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => quoted = !quoted,
            '\\' if quoted => {
                if let Some(n) = chars.next() {
                    cur.push(n);
                }
            }
            ',' if !quoted => out.push(std::mem::take(&mut cur)),
            _ => cur.push(c),
        }
    }
    out.push(cur);
    out
}

impl Postgres {
    pub fn connect(p: &Params) -> DbResult<Postgres> {
        let ssl = match p.ssl {
            "disable" => Ssl::Disable,
            "require" => Ssl::Require(netwrd::tls::Check::Nothing),
            "verify-ca" => Ssl::Require(netwrd::tls::Check::Chain),
            "verify-full" => Ssl::Require(netwrd::tls::Check::Full),
            _ => Ssl::Prefer,
        };
        let config = Config {
            host: p.host.into(),
            port: p.port,
            user: p.user.into(),
            password: p.password.map(str::to_string),
            database: if p.database.is_empty() { p.user } else { p.database }.into(),
            application: "Cascade IDE".into(),
            ssl,
            timeout: Duration::from_secs(10),
        };
        Ok(Postgres { client: Client::connect(&config).map_err(err)? })
    }

    fn text(&mut self, sql: &str) -> DbResult<Vec<Vec<Option<String>>>> {
        let msgs = self.client.simple_query(sql).map_err(err)?;
        Ok(msgs
            .into_iter()
            .filter_map(|m| match m {
                Message::Row(r) => Some(r),
                _ => None,
            })
            .collect())
    }

    fn strings(&mut self, sql: &str) -> DbResult<Vec<Vec<String>>> {
        Ok(self.text(sql)?.into_iter().map(|r| r.into_iter().map(Option::unwrap_or_default).collect()).collect())
    }

    fn drain_notices(&mut self) -> Vec<String> {
        std::mem::take(&mut self.client.notices)
    }
}

impl Driver for Postgres {
    fn kind(&self) -> Kind {
        Kind::Postgres
    }

    fn as_any(&mut self) -> &mut dyn std::any::Any {
        self
    }

    fn server_version(&mut self) -> DbResult<String> {
        Ok(self.strings("SELECT version()")?.first().map(|r| r[0].clone()).unwrap_or_default())
    }

    fn execute(&mut self, sql: &str, max_rows: usize) -> DbResult<QueryResult> {
        let timer = Timer::start();
        let msgs = self.client.simple_query(sql).map_err(|e| {
            self.drain_notices();
            err(e)
        })?;
        let mut columns: Vec<Column> = Vec::new();
        let mut raw: Vec<Vec<Option<String>>> = Vec::new();
        let mut affected = None;
        let mut has_rows = false;
        let mut truncated = false;
        for m in msgs {
            match m {
                Message::RowDescription(cols) => {
                    has_rows = true;
                    columns = cols.iter().map(|c| Column { name: c.name.clone(), type_name: c.type_name() }).collect();
                    raw.clear();
                }
                Message::Row(r) => {
                    has_rows = true;
                    if max_rows > 0 && raw.len() >= max_rows {
                        truncated = true;
                        continue;
                    }
                    raw.push(r);
                }
                Message::CommandComplete(n) => affected = n,
            }
        }
        let elapsed_ms = timer.ms();
        let notices = self.drain_notices();
        if !has_rows {
            return Ok(QueryResult { statement: sql.into(), affected, elapsed_ms, notices, ..Default::default() });
        }
        let rows = raw
            .into_iter()
            .map(|r| {
                r.iter()
                    .enumerate()
                    .map(|(i, v)| text_cell_for_type(columns.get(i).map_or("", |c| &c.type_name), v.as_deref()))
                    .collect()
            })
            .collect();
        Ok(QueryResult { statement: sql.into(), columns, rows, affected: None, truncated, elapsed_ms, notices })
    }

    fn schemas(&mut self) -> DbResult<Vec<String>> {
        Ok(self
            .strings("SELECT nspname FROM pg_namespace WHERE nspname NOT LIKE 'pg\\_%' AND nspname <> 'information_schema' ORDER BY nspname = 'public' DESC, nspname")?
            .into_iter()
            .map(|r| r[0].clone())
            .collect())
    }

    fn current_schema(&mut self) -> DbResult<String> {
        Ok(self.strings("SELECT current_schema()")?.first().map(|r| r[0].clone()).unwrap_or_else(|| "public".into()))
    }

    fn catalog(&mut self, schema: &str) -> DbResult<Catalog> {
        let s = lit(schema);
        let mut tables: Vec<Table> = self
            .strings(&format!(
                "SELECT c.relname, c.relkind, COALESCE(obj_description(c.oid, 'pg_class'), ''), c.reltuples::bigint,
                        CASE WHEN c.relkind IN ('v','m') THEN pg_get_viewdef(c.oid, true) ELSE '' END
                 FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
                 WHERE n.nspname = {s} AND c.relkind IN ('r','v','m','p','f') ORDER BY c.relname"
            ))?
            .into_iter()
            .map(|r| Table {
                name: r[0].clone(),
                kind: match r[1].as_str() {
                    "v" => "view",
                    "m" => "materialized view",
                    "f" => "foreign table",
                    "p" => "partitioned table",
                    _ => "table",
                }
                .into(),
                comment: r[2].clone(),
                row_estimate: r[3].parse().ok().filter(|n: &i64| *n >= 0),
                definition: r[4].clone(),
                ..Default::default()
            })
            .collect();
        let idx = |tables: &mut Vec<Table>, name: &str| tables.iter().position(|t| t.name == name);
        for r in self.strings(&format!(
            "SELECT c.relname, a.attname, format_type(a.atttypid, a.atttypmod), (NOT a.attnotnull)::text,
                    COALESCE(pg_get_expr(d.adbin, d.adrelid), ''), COALESCE(col_description(c.oid, a.attnum), ''),
                    (a.attidentity <> '' OR COALESCE(pg_get_expr(d.adbin, d.adrelid), '') LIKE 'nextval(%')::text
             FROM pg_attribute a JOIN pg_class c ON c.oid = a.attrelid JOIN pg_namespace n ON n.oid = c.relnamespace
             LEFT JOIN pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum
             WHERE n.nspname = {s} AND a.attnum > 0 AND NOT a.attisdropped AND c.relkind IN ('r','v','m','p','f')
             ORDER BY c.relname, a.attnum"
        ))? {
            if let Some(i) = idx(&mut tables, &r[0]) {
                tables[i].columns.push(ColumnInfo {
                    name: r[1].clone(),
                    data_type: r[2].clone(),
                    nullable: r[3] == "true",
                    default: (!r[4].is_empty()).then(|| r[4].clone()),
                    auto_increment: r[6] == "true",
                    comment: r[5].clone(),
                    ..Default::default()
                });
            }
        }
        for r in self.strings(&format!(
            "SELECT cl.relname, con.conname, con.contype,
                    ARRAY(SELECT a.attname FROM unnest(con.conkey) WITH ORDINALITY k(n, o) JOIN pg_attribute a ON a.attrelid = con.conrelid AND a.attnum = k.n ORDER BY k.o),
                    COALESCE(rn.nspname, ''), COALESCE(rcl.relname, ''),
                    ARRAY(SELECT a.attname FROM unnest(con.confkey) WITH ORDINALITY k(n, o) JOIN pg_attribute a ON a.attrelid = con.confrelid AND a.attnum = k.n ORDER BY k.o),
                    con.confdeltype, con.confupdtype
             FROM pg_constraint con JOIN pg_class cl ON cl.oid = con.conrelid JOIN pg_namespace n ON n.oid = cl.relnamespace
             LEFT JOIN pg_class rcl ON rcl.oid = con.confrelid LEFT JOIN pg_namespace rn ON rn.oid = rcl.relnamespace
             WHERE n.nspname = {s} AND con.contype IN ('p', 'f') ORDER BY cl.relname, con.conname"
        ))? {
            let Some(i) = idx(&mut tables, &r[0]) else { continue };
            let cols = pg_array(&r[3]);
            if r[2] == "p" {
                for (pos, c) in cols.iter().enumerate() {
                    if let Some(col) = tables[i].columns.iter_mut().find(|x| &x.name == c) {
                        col.primary_key = true;
                        col.pk_position = pos as u32 + 1;
                    }
                }
            } else {
                let action = |c: &str| match c {
                    "c" => "CASCADE",
                    "n" => "SET NULL",
                    "d" => "SET DEFAULT",
                    "r" => "RESTRICT",
                    _ => "NO ACTION",
                };
                tables[i].foreign_keys.push(ForeignKey {
                    name: r[1].clone(),
                    columns: cols,
                    ref_schema: r[4].clone(),
                    ref_table: r[5].clone(),
                    ref_columns: pg_array(&r[6]),
                    on_delete: action(&r[7]).into(),
                    on_update: action(&r[8]).into(),
                });
            }
        }
        for r in self.strings(&format!(
            "SELECT t.relname, i.relname, ix.indisunique::text, ix.indisprimary::text,
                    ARRAY(SELECT COALESCE(a.attname, '(expression)') FROM unnest(ix.indkey) WITH ORDINALITY k(n, o) LEFT JOIN pg_attribute a ON a.attrelid = t.oid AND a.attnum = k.n ORDER BY k.o)
             FROM pg_index ix JOIN pg_class t ON t.oid = ix.indrelid JOIN pg_class i ON i.oid = ix.indexrelid JOIN pg_namespace n ON n.oid = t.relnamespace
             WHERE n.nspname = {s} ORDER BY t.relname, i.relname"
        ))? {
            if let Some(i) = idx(&mut tables, &r[0]) {
                tables[i].indexes.push(Index { name: r[1].clone(), unique: r[2] == "true", primary: r[3] == "true", columns: pg_array(&r[4]) });
            }
        }
        for r in self.strings(&format!(
            "SELECT c.relname, t.tgname, pg_get_triggerdef(t.oid, true)
             FROM pg_trigger t JOIN pg_class c ON c.oid = t.tgrelid JOIN pg_namespace n ON n.oid = c.relnamespace
             WHERE n.nspname = {s} AND NOT t.tgisinternal ORDER BY 1, 2"
        ))? {
            if let Some(i) = idx(&mut tables, &r[0]) {
                let up = r[2].to_ascii_uppercase();
                tables[i].triggers.push(Trigger {
                    name: r[1].clone(),
                    timing: ["BEFORE", "AFTER", "INSTEAD OF"].into_iter().find(|w| up.contains(w)).unwrap_or("").into(),
                    event: ["INSERT", "UPDATE", "DELETE", "TRUNCATE"]
                        .into_iter()
                        .filter(|w| up.contains(w))
                        .collect::<Vec<_>>()
                        .join(" OR "),
                    definition: r[2].clone(),
                });
            }
        }
        let routines = self
            .strings(&format!(
                "SELECT p.proname, CASE p.prokind WHEN 'p' THEN 'procedure' ELSE 'function' END,
                        pg_get_function_arguments(p.oid), COALESCE(pg_get_function_result(p.oid), ''), pg_get_functiondef(p.oid)
                 FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace
                 WHERE n.nspname = {s} AND p.prokind IN ('f', 'p') ORDER BY 1"
            ))?
            .into_iter()
            .map(|r| Routine { name: r[0].clone(), kind: r[1].clone(), arguments: r[2].clone(), returns: r[3].clone(), definition: r[4].clone() })
            .collect();
        let sequences = self
            .strings(&format!("SELECT c.relname FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = {s} AND c.relkind = 'S' ORDER BY 1"))?
            .into_iter()
            .map(|r| r[0].clone())
            .collect();
        Ok(Catalog { schemas: vec![Schema { name: schema.into(), tables, routines, sequences }] })
    }

    fn ddl(&mut self, schema: &str, name: &str, kind: &str) -> DbResult<String> {
        if kind == "function" || kind == "procedure" {
            let rows = self.strings(&format!(
                "SELECT pg_get_functiondef(p.oid) FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace WHERE n.nspname = {} AND p.proname = {}",
                lit(schema),
                lit(name)
            ))?;
            return Ok(rows.into_iter().map(|r| format!("{};", r[0].trim_end())).collect::<Vec<_>>().join("\n\n"));
        }
        let cat = self.catalog(schema)?;
        let table =
            cat.schemas[0].tables.iter().find(|t| t.name == name).ok_or_else(|| format!("no object named {name}"))?;
        Ok(super::diff::create_sql(table, schema, Dialect::Postgres))
    }

    fn explain(&mut self, sql: &str, analyze: bool) -> DbResult<QueryResult> {
        let q =
            format!("EXPLAIN ({}VERBOSE, COSTS, FORMAT TEXT) {sql}", if analyze { "ANALYZE, BUFFERS, " } else { "" });
        let mut r = if analyze && !super::is_read_only_statement(sql) {
            self.client.simple_query("BEGIN").map_err(err)?;
            let r = self.execute(&q, 0);
            let _ = self.client.simple_query("ROLLBACK");
            r?
        } else {
            self.execute(&q, 0)?
        };
        r.statement = sql.into();
        Ok(r)
    }

    fn canceller(&self) -> Option<Canceller> {
        let cancel = self.client.canceller();
        Some(Arc::new(move || cancel().map_err(err)))
    }

    fn set_read_only(&mut self) -> DbResult<()> {
        self.client.simple_query("SET SESSION CHARACTERISTICS AS TRANSACTION READ ONLY").map(|_| ()).map_err(err)
    }

    fn processes(&mut self) -> DbResult<QueryResult> {
        self.execute(
            "SELECT pid, usename AS user, datname AS database, client_addr, application_name, state, backend_start, query_start, wait_event, left(query, 300) AS query FROM pg_stat_activity WHERE backend_type = 'client backend' ORDER BY query_start DESC NULLS LAST",
            0,
        )
    }

    fn kill(&mut self, id: &str, terminate: bool) -> DbResult<()> {
        let pid: i64 = id.parse().map_err(|_| "invalid process id".to_string())?;
        let f = if terminate { "pg_terminate_backend" } else { "pg_cancel_backend" };
        self.strings(&format!("SELECT {f}({pid})")).map(|_| ())
    }
}
