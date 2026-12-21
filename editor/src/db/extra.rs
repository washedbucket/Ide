//! Drivers for databases reached over HTTP: ClickHouse, Elasticsearch and others, with their results turned into
//! the same rows and cells as SQL databases.

use super::driver::{Canceller, Driver, Timer};
use super::{Catalog, Cell, Column, ColumnInfo, DbResult, Kind, QueryResult, Schema, Table};
use extras::encoding::base64 as b64;
use serde_json::{Value, json};
use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn agent() -> crate::net::Agent {
    crate::net::Agent::new(Duration::from_secs(600), 3, "Cascade IDE")
}

fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

fn json_cell(v: &Value) -> Cell {
    match v {
        Value::Null => Cell::Null,
        Value::Bool(b) => Cell::Bool(*b),
        Value::Number(n) => {
            n.as_i64().map(Cell::Int).or_else(|| n.as_f64().map(Cell::Float)).unwrap_or(Cell::Text(n.to_string()))
        }
        Value::String(s) => Cell::Text(s.clone()),
        other => Cell::Text(other.to_string()),
    }
}

fn first_word(sql: &str) -> String {
    super::split::first_keyword(sql)
}

fn http_error(status: u16, body: &str) -> String {
    let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let msg = v["error"]["reason"]
        .as_str()
        .or(v["error"]["details"].as_str())
        .or(v["error"].as_str())
        .or(v["exception"].as_str())
        .map(str::to_string)
        .unwrap_or_else(|| body.trim().chars().take(2000).collect());
    format!("HTTP {status}: {msg}")
}

pub struct ClickHouse {
    base: String,
    user: String,
    password: String,
    database: String,
    read_only: bool,
    agent: crate::net::Agent,
    query_id: Arc<Mutex<String>>,
}

impl ClickHouse {
    pub fn connect(
        host: &str,
        port: u16,
        tls: bool,
        user: &str,
        password: Option<&str>,
        database: &str,
    ) -> DbResult<ClickHouse> {
        let mut c = ClickHouse {
            base: format!("{}://{host}:{port}", if tls { "https" } else { "http" }),
            user: if user.is_empty() { "default".into() } else { user.into() },
            password: password.unwrap_or("").into(),
            database: database.into(),
            read_only: false,
            agent: agent(),
            query_id: Arc::new(Mutex::new(String::new())),
        };
        c.post("SELECT 1", false)?;
        if c.database.is_empty() {
            c.database = "default".into();
        }
        Ok(c)
    }

    fn post(&self, sql: &str, tracked: bool) -> DbResult<String> {
        let qid = format!(
            "cascade-ide-{}",
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos())
        );
        if tracked {
            *self.query_id.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = qid.clone();
        }
        let mut url = format!("{}/?database={}&query_id={qid}", self.base, enc(&self.database));
        if self.read_only {
            url.push_str("&readonly=2");
        }
        let req = crate::net::http::Request::builder()
            .method("POST")
            .uri(url.as_str())
            .header("X-ClickHouse-User", self.user.as_str())
            .header("X-ClickHouse-Key", self.password.as_str())
            .body(sql.to_string())
            .map_err(|e| e.to_string())?;
        let mut r = self.agent.run(req).map_err(|e| format!("ClickHouse: {e}"))?;
        let status = r.status().as_u16();
        let body = r.body_mut().with_config().limit(512 * 1024 * 1024).read_to_string().map_err(|e| e.to_string())?;
        if status >= 400 {
            return Err(body.trim().to_string());
        }
        Ok(body)
    }

    fn rows(&self, sql: &str) -> DbResult<Vec<Vec<Value>>> {
        let body = self.post(&format!("{sql} FORMAT JSONCompact"), false)?;
        let v: Value = serde_json::from_str(&body).map_err(|e| e.to_string())?;
        Ok(v["data"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .map(|r| r.as_array().cloned().unwrap_or_default())
            .collect())
    }
}

fn returns_rows(sql: &str) -> bool {
    matches!(
        first_word(sql).as_str(),
        "SELECT"
            | "WITH"
            | "SHOW"
            | "DESCRIBE"
            | "DESC"
            | "EXPLAIN"
            | "EXISTS"
            | "VALUES"
            | "FROM"
            | "PRAGMA"
            | "TABLE"
            | "SUMMARIZE"
    )
}

impl Driver for ClickHouse {
    fn kind(&self) -> Kind {
        Kind::Clickhouse
    }
    fn as_any(&mut self) -> &mut dyn std::any::Any {
        self
    }
    fn server_version(&mut self) -> DbResult<String> {
        Ok(format!("ClickHouse {}", self.post("SELECT version()", false)?.trim()))
    }
    fn execute(&mut self, sql: &str, max_rows: usize) -> DbResult<QueryResult> {
        let timer = Timer::start();
        let s = sql.trim().trim_end_matches(';');
        if first_word(s) == "USE" {
            self.database = s.split_whitespace().nth(1).unwrap_or("default").trim_matches(['`', '"']).to_string();
            return Ok(QueryResult {
                statement: sql.into(),
                affected: Some(0),
                elapsed_ms: timer.ms(),
                ..Default::default()
            });
        }
        if !returns_rows(s) || s.to_ascii_uppercase().contains(" FORMAT ") {
            let body = self.post(s, true)?;
            let mut r =
                QueryResult { statement: sql.into(), affected: Some(0), elapsed_ms: timer.ms(), ..Default::default() };
            if !body.trim().is_empty() {
                r.columns = vec![Column { name: "output".into(), type_name: "String".into() }];
                r.rows = body.lines().map(|l| vec![Cell::Text(l.to_string())]).collect();
            }
            return Ok(r);
        }
        let body = self.post(&format!("{s}\nFORMAT JSONCompact"), true)?;
        let v: Value = serde_json::from_str(&body).map_err(|e| format!("unexpected reply: {e}"))?;
        let columns: Vec<Column> = v["meta"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|m| Column {
                name: m["name"].as_str().unwrap_or("").into(),
                type_name: m["type"].as_str().unwrap_or("").into(),
            })
            .collect();
        let mut rows: Vec<Vec<Cell>> = v["data"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|r| r.as_array().into_iter().flatten().map(json_cell).collect())
            .collect();
        let truncated = max_rows > 0 && rows.len() > max_rows;
        rows.truncate(if max_rows > 0 { max_rows } else { rows.len() });
        Ok(QueryResult {
            statement: sql.into(),
            columns,
            rows,
            truncated,
            elapsed_ms: timer.ms(),
            ..Default::default()
        })
    }
    fn schemas(&mut self) -> DbResult<Vec<String>> {
        Ok(self
            .rows("SELECT name FROM system.databases ORDER BY name")?
            .into_iter()
            .filter_map(|r| r.first().and_then(|v| v.as_str().map(str::to_string)))
            .collect())
    }
    fn current_schema(&mut self) -> DbResult<String> {
        Ok(self.database.clone())
    }
    fn catalog(&mut self, schema: &str) -> DbResult<Catalog> {
        let q = schema.replace('\'', "''");
        let tables = self.rows(&format!(
            "SELECT name, engine, total_rows, comment FROM system.tables WHERE database = '{q}' ORDER BY name"
        ))?;
        let cols = self.rows(&format!("SELECT table, name, type, default_expression, is_in_primary_key, comment FROM system.columns WHERE database = '{q}' ORDER BY table, position"))?;
        let tables = tables
            .into_iter()
            .map(|t| {
                let name = t[0].as_str().unwrap_or("").to_string();
                let engine = t[1].as_str().unwrap_or("");
                Table {
                    kind: if engine.contains("View") { "view".into() } else { "table".into() },
                    columns: cols
                        .iter()
                        .filter(|c| c[0].as_str() == Some(name.as_str()))
                        .map(|c| ColumnInfo {
                            name: c[1].as_str().unwrap_or("").into(),
                            data_type: c[2].as_str().unwrap_or("").into(),
                            nullable: c[2].as_str().unwrap_or("").starts_with("Nullable"),
                            default: c[3].as_str().filter(|d| !d.is_empty()).map(str::to_string),
                            primary_key: c[4].as_u64() == Some(1) || c[4].as_str() == Some("1"),
                            comment: c[5].as_str().unwrap_or("").into(),
                            ..Default::default()
                        })
                        .collect(),
                    row_estimate: t[2].as_i64().or_else(|| t[2].as_str().and_then(|s| s.parse().ok())),
                    comment: t[3].as_str().unwrap_or("").into(),
                    name,
                    ..Default::default()
                }
            })
            .collect();
        Ok(Catalog { schemas: vec![Schema { name: schema.into(), tables, ..Default::default() }] })
    }
    fn ddl(&mut self, schema: &str, name: &str, _kind: &str) -> DbResult<String> {
        let v = self.rows(&format!("SHOW CREATE TABLE `{}`.`{}`", schema.replace('`', ""), name.replace('`', "")))?;
        Ok(v.first().and_then(|r| r.first()).and_then(|x| x.as_str()).unwrap_or("").to_string())
    }
    fn explain(&mut self, sql: &str, analyze: bool) -> DbResult<QueryResult> {
        self.execute(
            &format!("EXPLAIN {}{}", if analyze { "PIPELINE " } else { "" }, sql.trim().trim_end_matches(';')),
            0,
        )
    }
    fn canceller(&self) -> Option<Canceller> {
        let (base, user, pw, qid, agent) =
            (self.base.clone(), self.user.clone(), self.password.clone(), self.query_id.clone(), self.agent.clone());
        Some(Arc::new(move || {
            let id = qid.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
            let req = crate::net::http::Request::builder()
                .method("POST")
                .uri(format!("{base}/").as_str())
                .header("X-ClickHouse-User", user.as_str())
                .header("X-ClickHouse-Key", pw.as_str())
                .body(format!("KILL QUERY WHERE query_id = '{}'", id.replace('\'', "")))
                .map_err(|e| e.to_string())?;
            agent.run(req).map(|_| ()).map_err(|e| e.to_string())
        }))
    }
    fn set_read_only(&mut self) -> DbResult<()> {
        self.read_only = true;
        Ok(())
    }
    fn begin(&mut self) -> DbResult<()> {
        Err("ClickHouse has no transactions; turn auto-commit on".into())
    }
    fn processes(&mut self) -> DbResult<QueryResult> {
        self.execute("SELECT query_id, user, elapsed, read_rows, memory_usage, query FROM system.processes", 0)
    }
    fn kill(&mut self, id: &str, _terminate: bool) -> DbResult<()> {
        self.post(&format!("KILL QUERY WHERE query_id = '{}'", id.replace('\'', "")), false).map(|_| ())
    }
}

pub struct Elastic {
    base: String,
    auth: Option<String>,
    opensearch: bool,
    read_only: bool,
    agent: crate::net::Agent,
    version: String,
}

impl Elastic {
    pub fn connect(host: &str, port: u16, tls: bool, user: &str, password: Option<&str>) -> DbResult<Elastic> {
        let auth = match (user, password) {
            ("", Some(p)) if !p.is_empty() => Some(format!("ApiKey {p}")),
            (u, p) if !u.is_empty() => Some(format!("Basic {}", b64(format!("{u}:{}", p.unwrap_or("")).as_bytes()))),
            _ => None,
        };
        let mut e = Elastic {
            base: format!("{}://{host}:{port}", if tls { "https" } else { "http" }),
            auth,
            opensearch: false,
            read_only: false,
            agent: agent(),
            version: String::new(),
        };
        let info = e.request("GET", "/", None)?;
        e.opensearch = info["version"]["distribution"].as_str() == Some("opensearch");
        e.version = format!(
            "{} {}",
            if e.opensearch { "OpenSearch" } else { "Elasticsearch" },
            info["version"]["number"].as_str().unwrap_or("")
        );
        Ok(e)
    }

    fn request(&self, method: &str, path: &str, body: Option<String>) -> DbResult<Value> {
        let mut b = crate::net::http::Request::builder()
            .method(method)
            .uri(format!("{}{path}", self.base).as_str())
            .header("Accept", "application/json");
        if let Some(a) = &self.auth {
            b = b.header("Authorization", a.as_str());
        }
        let res = match body {
            Some(s) => self.agent.run(
                b.header(
                    "Content-Type",
                    if path.contains("_bulk") { "application/x-ndjson" } else { "application/json" },
                )
                .body(s)
                .map_err(|e| e.to_string())?,
            ),
            None => self.agent.run(b.body(()).map_err(|e| e.to_string())?),
        };
        let mut r = res.map_err(|e| format!("search engine: {e}"))?;
        let status = r.status().as_u16();
        let text = r.body_mut().with_config().limit(256 * 1024 * 1024).read_to_string().map_err(|e| e.to_string())?;
        if status >= 400 {
            return Err(http_error(status, &text));
        }
        Ok(serde_json::from_str(&text).unwrap_or(Value::String(text)))
    }
}

fn flatten_hits(v: &Value) -> Option<(Vec<Column>, Vec<Vec<Cell>>)> {
    let hits = v["hits"]["hits"].as_array()?;
    let mut cols: Vec<String> = vec!["_index".into(), "_id".into()];
    for h in hits {
        for k in h["_source"].as_object().into_iter().flat_map(|o| o.keys()) {
            if !cols.contains(k) {
                cols.push(k.clone());
            }
        }
    }
    let rows = hits
        .iter()
        .map(|h| {
            cols.iter()
                .map(|c| {
                    if c.starts_with('_') && c != "_source" {
                        json_cell(&h[c.as_str()])
                    } else {
                        json_cell(&h["_source"][c.as_str()])
                    }
                })
                .collect()
        })
        .collect();
    Some((cols.into_iter().map(|n| Column { name: n, type_name: String::new() }).collect(), rows))
}

impl Driver for Elastic {
    fn kind(&self) -> Kind {
        Kind::Elastic
    }
    fn as_any(&mut self) -> &mut dyn std::any::Any {
        self
    }
    fn server_version(&mut self) -> DbResult<String> {
        Ok(self.version.clone())
    }
    fn execute(&mut self, sql: &str, max_rows: usize) -> DbResult<QueryResult> {
        let timer = Timer::start();
        let text = sql.trim();
        let first = text.split_whitespace().next().unwrap_or("").to_ascii_uppercase();
        if matches!(first.as_str(), "GET" | "POST" | "PUT" | "DELETE" | "HEAD") {
            let (line, body) = text.split_once('\n').map_or((text, ""), |(a, b)| (a, b.trim()));
            let path = line.split_whitespace().nth(1).ok_or("write: METHOD /path, then an optional JSON body")?;
            if self.read_only
                && first != "GET"
                && !(first == "POST" && (path.contains("_search") || path.contains("_sql") || path.contains("_count")))
            {
                return Err(format!("{first} {path} is blocked: this data source is read-only"));
            }
            let p = if path.starts_with('/') { path.to_string() } else { format!("/{path}") };
            let v = self.request(&first, &p, (!body.is_empty()).then(|| body.to_string()))?;
            let (columns, rows) = flatten_hits(&v).unwrap_or_else(|| {
                (
                    vec![Column { name: "response".into(), type_name: "json".into() }],
                    vec![vec![Cell::Text(serde_json::to_string_pretty(&v).unwrap_or_default())]],
                )
            });
            return Ok(QueryResult {
                statement: sql.into(),
                columns,
                rows,
                elapsed_ms: timer.ms(),
                ..Default::default()
            });
        }
        if self.read_only && !super::is_read_only_statement(text) {
            return Err("this data source is read-only".into());
        }
        let q = text.trim_end_matches(';');
        let fetch = if max_rows == 0 { 1000 } else { max_rows.min(10_000) };
        let (columns, mut rows) = if self.opensearch {
            let v = self.request(
                "POST",
                "/_plugins/_sql?format=jdbc",
                Some(json!({ "query": q, "fetch_size": fetch }).to_string()),
            )?;
            let cols = v["schema"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|c| Column {
                    name: c["alias"].as_str().or(c["name"].as_str()).unwrap_or("").into(),
                    type_name: c["type"].as_str().unwrap_or("").into(),
                })
                .collect::<Vec<_>>();
            (
                cols,
                v["datarows"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|r| r.as_array().into_iter().flatten().map(json_cell).collect())
                    .collect::<Vec<Vec<Cell>>>(),
            )
        } else {
            let v = self.request(
                "POST",
                "/_sql?format=json",
                Some(json!({ "query": q, "fetch_size": fetch }).to_string()),
            )?;
            let cols = v["columns"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|c| Column {
                    name: c["name"].as_str().unwrap_or("").into(),
                    type_name: c["type"].as_str().unwrap_or("").into(),
                })
                .collect::<Vec<_>>();
            (
                cols,
                v["rows"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|r| r.as_array().into_iter().flatten().map(json_cell).collect())
                    .collect::<Vec<Vec<Cell>>>(),
            )
        };
        let truncated = max_rows > 0 && rows.len() > max_rows;
        if truncated {
            rows.truncate(max_rows);
        }
        Ok(QueryResult {
            statement: sql.into(),
            columns,
            rows,
            truncated,
            elapsed_ms: timer.ms(),
            ..Default::default()
        })
    }
    fn schemas(&mut self) -> DbResult<Vec<String>> {
        Ok(vec!["indices".into()])
    }
    fn current_schema(&mut self) -> DbResult<String> {
        Ok("indices".into())
    }
    fn catalog(&mut self, schema: &str) -> DbResult<Catalog> {
        let idx = self.request("GET", "/_cat/indices?format=json&h=index,docs.count", None)?;
        let mut tables = Vec::new();
        for i in idx.as_array().into_iter().flatten() {
            let name = i["index"].as_str().unwrap_or("").to_string();
            if name.starts_with('.') {
                continue;
            }
            let mapping = self.request("GET", &format!("/{}/_mapping", enc(&name)), None).unwrap_or(Value::Null);
            let props = mapping[name.as_str()]["mappings"]["properties"].as_object().cloned().unwrap_or_default();
            tables.push(Table {
                kind: "index".into(),
                columns: props
                    .iter()
                    .map(|(k, v)| ColumnInfo {
                        name: k.clone(),
                        data_type: v["type"].as_str().unwrap_or("object").into(),
                        nullable: true,
                        ..Default::default()
                    })
                    .collect(),
                row_estimate: i["docs.count"].as_str().and_then(|s| s.parse().ok()),
                name,
                ..Default::default()
            });
        }
        Ok(Catalog { schemas: vec![Schema { name: schema.into(), tables, ..Default::default() }] })
    }
    fn ddl(&mut self, _schema: &str, name: &str, _kind: &str) -> DbResult<String> {
        let m = self.request("GET", &format!("/{}", enc(name)), None)?;
        Ok(format!("PUT /{name}\n{}", serde_json::to_string_pretty(&m[name]).unwrap_or_default()))
    }
    fn explain(&mut self, sql: &str, _analyze: bool) -> DbResult<QueryResult> {
        let path = if self.opensearch { "/_plugins/_sql/_explain" } else { "/_sql/translate" };
        let v = self.request("POST", path, Some(json!({ "query": sql.trim().trim_end_matches(';') }).to_string()))?;
        Ok(QueryResult {
            statement: sql.into(),
            columns: vec![Column { name: "plan".into(), type_name: "json".into() }],
            rows: vec![vec![Cell::Text(serde_json::to_string_pretty(&v).unwrap_or_default())]],
            ..Default::default()
        })
    }
    fn canceller(&self) -> Option<Canceller> {
        None
    }
    fn set_read_only(&mut self) -> DbResult<()> {
        self.read_only = true;
        Ok(())
    }
    fn begin(&mut self) -> DbResult<()> {
        Err("search engines have no transactions; turn auto-commit on".into())
    }
}

fn parse_csv(text: &str) -> Vec<Vec<Option<String>>> {
    let mut rows = Vec::new();
    let mut row: Vec<Option<String>> = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut was_quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if quoted {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    cur.push('"');
                    chars.next();
                } else {
                    quoted = false;
                }
            } else {
                cur.push(c);
            }
            continue;
        }
        match c {
            '"' => {
                quoted = true;
                was_quoted = true;
            }
            ',' => {
                row.push(if cur.is_empty() && !was_quoted { None } else { Some(std::mem::take(&mut cur)) });
                was_quoted = false;
            }
            '\r' => {}
            '\n' => {
                row.push(if cur.is_empty() && !was_quoted { None } else { Some(std::mem::take(&mut cur)) });
                was_quoted = false;
                rows.push(std::mem::take(&mut row));
            }
            _ => cur.push(c),
        }
    }
    if !cur.is_empty() || !row.is_empty() {
        row.push(if cur.is_empty() && !was_quoted { None } else { Some(cur) });
        rows.push(row);
    }
    rows
}

fn guess_cell(s: Option<String>) -> Cell {
    match s {
        None => Cell::Null,
        Some(t) => {
            if let Ok(i) = t.parse::<i64>() {
                Cell::Int(i)
            } else if let Some(f) = (t.contains('.') || t.contains('e')).then(|| t.parse::<f64>().ok()).flatten() {
                Cell::Float(f)
            } else {
                match t.as_str() {
                    "true" => Cell::Bool(true),
                    "false" => Cell::Bool(false),
                    _ => Cell::Text(t),
                }
            }
        }
    }
}

type Rows = Vec<Vec<Option<String>>>;

pub struct DuckDb {
    bin: String,
    file: String,
    read_only: bool,
    child: Arc<Mutex<Option<u32>>>,
}

impl DuckDb {
    pub fn open(file: &str, read_only: bool) -> DbResult<DuckDb> {
        let bin = crate::which::which("duckdb")
            .map_err(|_| "install the DuckDB command-line tool (duckdb) to use DuckDB")?
            .to_string_lossy()
            .into_owned();
        let d = DuckDb { bin, file: file.into(), read_only, child: Arc::new(Mutex::new(None)) };
        Ok(d)
    }

    pub fn query(&self, sql: &str) -> DbResult<(Vec<String>, Rows)> {
        let mut cmd = Command::new(&self.bin);
        cmd.arg("-csv").arg("-header").arg("-nullvalue").arg("\u{1}NULL\u{1}");
        if self.read_only {
            cmd.arg("-readonly");
        }
        if !self.file.is_empty() {
            cmd.arg(&self.file);
        }
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        for (k, _) in std::env::vars() {
            if crate::process::is_secret(&k) {
                cmd.env_remove(k);
            }
        }
        let mut child = cmd.spawn().map_err(|e| format!("duckdb: {e}"))?;
        *self.child.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(child.id());
        if let Some(mut w) = child.stdin.take() {
            w.write_all(sql.as_bytes()).map_err(|e| e.to_string())?;
            w.write_all(b"\n").map_err(|e| e.to_string())?;
        }
        let o = child.wait_with_output().map_err(|e| e.to_string())?;
        *self.child.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = None;
        let err = String::from_utf8_lossy(&o.stderr);
        if !o.status.success() || err.contains("Error:") {
            return Err(err.trim().to_string());
        }
        let text = String::from_utf8_lossy(&o.stdout);
        let mut rows = parse_csv(&text);
        if rows.is_empty() {
            return Ok((Vec::new(), Vec::new()));
        }
        let header = rows.remove(0).into_iter().map(|h| h.unwrap_or_default()).collect();
        let rows =
            rows.into_iter().map(|r| r.into_iter().map(|c| c.filter(|v| v != "\u{1}NULL\u{1}")).collect()).collect();
        Ok((header, rows))
    }
}

impl Driver for DuckDb {
    fn kind(&self) -> Kind {
        Kind::Duckdb
    }
    fn as_any(&mut self) -> &mut dyn std::any::Any {
        self
    }
    fn server_version(&mut self) -> DbResult<String> {
        let (_, r) = self.query("SELECT version();")?;
        Ok(format!("DuckDB {}", r.first().and_then(|x| x.first().cloned().flatten()).unwrap_or_default()))
    }
    fn execute(&mut self, sql: &str, max_rows: usize) -> DbResult<QueryResult> {
        let timer = Timer::start();
        if self.read_only
            && !super::is_read_only_statement(sql)
            && !matches!(first_word(sql).as_str(), "FROM" | "SUMMARIZE" | "PRAGMA")
        {
            return Err("this data source is read-only".into());
        }
        let s = sql.trim().trim_end_matches(';');
        let (cols, rows) = self.query(&format!("{s};"))?;
        let mut rows: Vec<Vec<Cell>> = rows.into_iter().map(|r| r.into_iter().map(guess_cell).collect()).collect();
        let truncated = max_rows > 0 && rows.len() > max_rows;
        if truncated {
            rows.truncate(max_rows);
        }
        Ok(QueryResult {
            statement: sql.into(),
            affected: if cols.is_empty() { Some(0) } else { None },
            columns: cols.into_iter().map(|n| Column { name: n, type_name: String::new() }).collect(),
            rows,
            truncated,
            elapsed_ms: timer.ms(),
            ..Default::default()
        })
    }
    fn schemas(&mut self) -> DbResult<Vec<String>> {
        Ok(self.query("SELECT schema_name FROM information_schema.schemata WHERE catalog_name = current_database() ORDER BY 1;")?.1.into_iter().filter_map(|r| r.into_iter().next().flatten()).collect())
    }
    fn current_schema(&mut self) -> DbResult<String> {
        Ok("main".into())
    }
    fn catalog(&mut self, schema: &str) -> DbResult<Catalog> {
        let q = schema.replace('\'', "''");
        let (_, tables) = self.query(&format!(
            "SELECT table_name, table_type FROM information_schema.tables WHERE table_schema = '{q}' ORDER BY 1;"
        ))?;
        let (_, cols) = self.query(&format!("SELECT table_name, column_name, data_type, is_nullable, column_default FROM information_schema.columns WHERE table_schema = '{q}' ORDER BY table_name, ordinal_position;"))?;
        let tables = tables
            .into_iter()
            .map(|t| {
                let name = t.first().cloned().flatten().unwrap_or_default();
                Table {
                    kind: if t.get(1).cloned().flatten().unwrap_or_default().contains("VIEW") {
                        "view".into()
                    } else {
                        "table".into()
                    },
                    columns: cols
                        .iter()
                        .filter(|c| c.first().cloned().flatten().as_deref() == Some(name.as_str()))
                        .map(|c| ColumnInfo {
                            name: c[1].clone().unwrap_or_default(),
                            data_type: c[2].clone().unwrap_or_default(),
                            nullable: c[3].as_deref() == Some("YES"),
                            default: c[4].clone(),
                            ..Default::default()
                        })
                        .collect(),
                    name,
                    ..Default::default()
                }
            })
            .collect();
        Ok(Catalog { schemas: vec![Schema { name: schema.into(), tables, ..Default::default() }] })
    }
    fn ddl(&mut self, schema: &str, name: &str, _kind: &str) -> DbResult<String> {
        let (_, r) = self.query(&format!("SELECT sql FROM duckdb_tables() WHERE schema_name = '{}' AND table_name = '{}' UNION ALL SELECT sql FROM duckdb_views() WHERE schema_name = '{0}' AND view_name = '{1}';", schema.replace('\'', "''"), name.replace('\'', "''")))?;
        Ok(r.first().and_then(|x| x.first().cloned().flatten()).unwrap_or_default())
    }
    fn explain(&mut self, sql: &str, analyze: bool) -> DbResult<QueryResult> {
        self.execute(
            &format!("EXPLAIN {}{}", if analyze { "ANALYZE " } else { "" }, sql.trim().trim_end_matches(';')),
            0,
        )
    }
    fn canceller(&self) -> Option<Canceller> {
        let c = self.child.clone();
        Some(Arc::new(move || {
            if let Some(pid) = *c.lock().unwrap_or_else(std::sync::PoisonError::into_inner) {
                let _ = if cfg!(windows) {
                    Command::new("taskkill").args(["/PID", &pid.to_string(), "/F"]).status()
                } else {
                    Command::new("kill").arg(pid.to_string()).status()
                };
            }
            Ok(())
        }))
    }
    fn set_read_only(&mut self) -> DbResult<()> {
        self.read_only = true;
        Ok(())
    }
    fn begin(&mut self) -> DbResult<()> {
        Err("each DuckDB statement runs in its own process here; turn auto-commit on".into())
    }
}

pub fn preview_file(path: &str, limit: usize) -> DbResult<QueryResult> {
    let p = std::path::Path::new(path);
    if !p.is_file() {
        return Err(format!("{path} is not a file"));
    }
    let lit = path.replace('\'', "''");
    let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    let src = match ext.as_str() {
        "parquet" => format!("read_parquet('{lit}')"),
        "csv" | "tsv" | "txt" => format!("read_csv_auto('{lit}')"),
        "json" | "jsonl" | "ndjson" => format!("read_json_auto('{lit}')"),
        "xlsx" => format!("read_xlsx('{lit}')"),
        _ => format!("'{lit}'"),
    };
    let mut d = DuckDb::open("", true)?;
    d.execute(&format!("SELECT * FROM {src} LIMIT {limit}"), limit)
}

pub struct Mongo {
    bin: String,
    uri: String,
    database: String,
    read_only: bool,
}

impl Mongo {
    pub fn connect(
        host: &str,
        port: u16,
        user: &str,
        password: Option<&str>,
        database: &str,
        options: &str,
    ) -> DbResult<Mongo> {
        let bin = crate::which::which("mongosh")
            .map_err(|_| "install mongosh to use MongoDB")?
            .to_string_lossy()
            .into_owned();
        let auth =
            if user.is_empty() { String::new() } else { format!("{}:{}@", enc(user), enc(password.unwrap_or(""))) };
        let uri = if host.starts_with("mongodb://") || host.starts_with("mongodb+srv://") {
            host.to_string()
        } else if host.contains(".mongodb.net") {
            format!(
                "mongodb+srv://{auth}{host}/{}{}",
                enc(database),
                if options.is_empty() { String::new() } else { format!("?{options}") }
            )
        } else {
            format!(
                "mongodb://{auth}{host}:{port}/{}{}",
                enc(database),
                if options.is_empty() { String::new() } else { format!("?{options}") }
            )
        };
        let m = Mongo {
            bin,
            uri,
            database: if database.is_empty() { "test".into() } else { database.into() },
            read_only: false,
        };
        m.eval("db.runCommand({ ping: 1 })")?;
        Ok(m)
    }

    fn eval(&self, js: &str) -> DbResult<Value> {
        let dir = crate::settings::config_dir().join("tmp");
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let file = dir.join(format!(
            "mongo-{}-{}.js",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos())
        ));
        let script = format!(
            "const __conn = connect({uri:?});\ndb = __conn.getSiblingDB({db:?});\nconst __out = (() => {{ {js} }})();\nprint('\\u0001' + EJSON.stringify(__out === undefined ? null : __out, {{ relaxed: true }}));\n",
            uri = self.uri,
            db = self.database
        );
        {
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                let mut f = std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(&file)
                    .map_err(|e| e.to_string())?;
                f.write_all(script.as_bytes()).map_err(|e| e.to_string())?;
            }
            #[cfg(not(unix))]
            std::fs::write(&file, &script).map_err(|e| e.to_string())?;
        }
        let o =
            Command::new(&self.bin).arg("--nodb").arg("--quiet").arg("--norc").arg(&file).stdin(Stdio::null()).output();
        let _ = std::fs::remove_file(&file);
        let o = o.map_err(|e| format!("mongosh: {e}"))?;
        let out = String::from_utf8_lossy(&o.stdout);
        let Some(i) = out.rfind('\u{1}') else {
            let err = format!("{}{}", String::from_utf8_lossy(&o.stderr), out);
            return Err(err
                .lines()
                .filter(|l| !l.trim().is_empty())
                .take(20)
                .collect::<Vec<_>>()
                .join("\n")
                .replace(&self.uri, "<uri>"));
        };
        serde_json::from_str(out[i + 1..].trim()).map_err(|e| e.to_string())
    }
}

const MONGO_WRITE: &[&str] = &[
    "insert",
    "update",
    "delete",
    "remove",
    "drop",
    "replace",
    "create",
    "rename",
    "bulkWrite",
    "findOneAndUpdate",
    "findOneAndDelete",
    "findOneAndReplace",
    "dropDatabase",
    "createIndex",
    "dropIndex",
];

impl Driver for Mongo {
    fn kind(&self) -> Kind {
        Kind::Mongo
    }
    fn as_any(&mut self) -> &mut dyn std::any::Any {
        self
    }
    fn server_version(&mut self) -> DbResult<String> {
        Ok(format!("MongoDB {}", self.eval("return db.version();")?.as_str().unwrap_or("")))
    }
    fn execute(&mut self, sql: &str, max_rows: usize) -> DbResult<QueryResult> {
        let timer = Timer::start();
        let stmt = sql.trim().trim_end_matches(';');
        if let Some(name) = stmt.strip_prefix("use ") {
            self.database = name.trim().to_string();
            return Ok(QueryResult {
                statement: sql.into(),
                affected: Some(0),
                elapsed_ms: timer.ms(),
                ..Default::default()
            });
        }
        if self.read_only && MONGO_WRITE.iter().any(|w| stmt.contains(&format!(".{w}"))) {
            return Err("this data source is read-only".into());
        }
        let limit = if max_rows == 0 { 1000 } else { max_rows + 1 };
        let v = self.eval(&format!("let r = ({stmt});\nif (r && typeof r.toArray === 'function') {{ if (typeof r.limit === 'function') r = r.limit({limit}); r = r.toArray(); }}\nreturn r;"))?;
        let docs: Vec<Value> = match v {
            Value::Array(a) => a,
            other => vec![other],
        };
        let mut cols: Vec<String> = Vec::new();
        for d in &docs {
            if let Some(o) = d.as_object() {
                for k in o.keys() {
                    if !cols.contains(k) {
                        cols.push(k.clone());
                    }
                }
            }
        }
        if let Some(i) = cols.iter().position(|c| c == "_id") {
            let id = cols.remove(i);
            cols.insert(0, id);
        }
        let (columns, mut rows): (Vec<Column>, Vec<Vec<Cell>>) = if cols.is_empty() {
            (
                vec![Column { name: "result".into(), type_name: "json".into() }],
                docs.iter().map(|d| vec![json_cell(d)]).collect(),
            )
        } else {
            (
                cols.iter().map(|c| Column { name: c.clone(), type_name: String::new() }).collect(),
                docs.iter()
                    .map(|d| {
                        cols.iter()
                            .map(|c| {
                                if c == "_id" {
                                    d[c.as_str()]["$oid"]
                                        .as_str()
                                        .map(|s| Cell::Text(s.into()))
                                        .unwrap_or_else(|| json_cell(&d[c.as_str()]))
                                } else {
                                    json_cell(&d[c.as_str()])
                                }
                            })
                            .collect()
                    })
                    .collect(),
            )
        };
        let truncated = max_rows > 0 && rows.len() > max_rows;
        if truncated {
            rows.truncate(max_rows);
        }
        Ok(QueryResult {
            statement: sql.into(),
            columns,
            rows,
            truncated,
            elapsed_ms: timer.ms(),
            ..Default::default()
        })
    }
    fn schemas(&mut self) -> DbResult<Vec<String>> {
        let v =
            self.eval("return db.adminCommand({ listDatabases: 1, nameOnly: true }).databases.map(d => d.name);")?;
        let mut list: Vec<String> =
            v.as_array().into_iter().flatten().filter_map(|x| x.as_str().map(str::to_string)).collect();
        if !list.contains(&self.database) {
            list.insert(0, self.database.clone());
        }
        Ok(list)
    }
    fn current_schema(&mut self) -> DbResult<String> {
        Ok(self.database.clone())
    }
    fn catalog(&mut self, schema: &str) -> DbResult<Catalog> {
        let v = self.eval(&format!("const d = db.getSiblingDB({schema:?}); return d.getCollectionInfos().map(c => {{ const s = c.type === 'view' ? null : d.getCollection(c.name).findOne(); return {{ name: c.name, type: c.type, keys: s ? Object.keys(s).map(k => [k, Array.isArray(s[k]) ? 'array' : (s[k] === null ? 'null' : (s[k] && s[k]._bsontype) || typeof s[k])]) : [], count: c.type === 'view' ? null : d.getCollection(c.name).estimatedDocumentCount() }}; }});"))?;
        let tables = v
            .as_array()
            .into_iter()
            .flatten()
            .map(|c| Table {
                name: c["name"].as_str().unwrap_or("").into(),
                kind: if c["type"] == "view" { "view".into() } else { "collection".into() },
                columns: c["keys"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|k| ColumnInfo {
                        name: k[0].as_str().unwrap_or("").into(),
                        data_type: k[1].as_str().unwrap_or("").into(),
                        nullable: true,
                        primary_key: k[0] == "_id",
                        ..Default::default()
                    })
                    .collect(),
                row_estimate: c["count"].as_i64(),
                ..Default::default()
            })
            .collect();
        Ok(Catalog { schemas: vec![Schema { name: schema.into(), tables, ..Default::default() }] })
    }
    fn ddl(&mut self, schema: &str, name: &str, _kind: &str) -> DbResult<String> {
        let v = self.eval(&format!("const d = db.getSiblingDB({schema:?}); return {{ info: d.getCollectionInfos({{ name: {name:?} }})[0], indexes: d.getCollection({name:?}).getIndexes() }};"))?;
        Ok(serde_json::to_string_pretty(&v).unwrap_or_default())
    }
    fn explain(&mut self, sql: &str, _analyze: bool) -> DbResult<QueryResult> {
        let stmt = sql.trim().trim_end_matches(';');
        let v = self.eval(&format!("return ({stmt}).explain('executionStats');"))?;
        Ok(QueryResult {
            statement: sql.into(),
            columns: vec![Column { name: "plan".into(), type_name: "json".into() }],
            rows: vec![vec![Cell::Text(serde_json::to_string_pretty(&v).unwrap_or_default())]],
            ..Default::default()
        })
    }
    fn canceller(&self) -> Option<Canceller> {
        None
    }
    fn set_read_only(&mut self) -> DbResult<()> {
        self.read_only = true;
        Ok(())
    }
    fn begin(&mut self) -> DbResult<()> {
        Err("use session.startTransaction() in a script; turn auto-commit on".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_and_cells() {
        let rows = parse_csv("a,b,c\n1,\"x,y\",\n2.5,\"q\"\"t\",true\n");
        assert_eq!(rows[1], vec![Some("1".into()), Some("x,y".into()), None]);
        assert_eq!(rows[2][1].as_deref(), Some("q\"t"));
        assert!(matches!(guess_cell(Some("2.5".into())), Cell::Float(_)));
        assert!(matches!(guess_cell(Some("7".into())), Cell::Int(7)));
        assert!(matches!(guess_cell(None), Cell::Null));
        assert!(returns_rows("with x as (select 1) select * from x"));
        assert!(!returns_rows("insert into t values (1)"));
    }

    #[test]
    fn hits_flatten() {
        let v = json!({ "hits": { "hits": [{ "_index": "i", "_id": "1", "_source": { "a": 1, "b": "x" } }, { "_index": "i", "_id": "2", "_source": { "a": 2, "c": true } }] } });
        let (cols, rows) = flatten_hits(&v).unwrap();
        assert_eq!(cols.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), vec!["_index", "_id", "a", "b", "c"]);
        assert!(matches!(rows[1][4], Cell::Bool(true)));
    }
}
