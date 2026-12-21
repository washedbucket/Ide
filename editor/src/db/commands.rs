//! The database tools' commands for the interface: data sources, drivers, connecting, queries, editing rows, schema
//! diffs, imports and exports, each run off the interface thread.

use super::data::{self, Edit};
use super::history::{self, Entry, Favorite};
use super::session::{ExecOptions, ScriptResult, Session, run_script};
use super::source::{self, DataSource};
use super::{Catalog, Dialect, Kind, QueryResult, complete, diff, export, format, inspect, split};
use crate::ipc::AppState;
use lwlaf::{App as AppHandle, State};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

type R<T> = Result<T, String>;

#[derive(Default)]
pub struct DbState {
    sessions: Mutex<HashMap<u32, Arc<Session>>>,
    next: AtomicU32,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn get_session(db: &DbState, id: u32) -> R<Arc<Session>> {
    lock(&db.sessions).get(&id).cloned().ok_or_else(|| "this connection was closed; connect again".to_string())
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> R<T> + Send + 'static) -> R<T> {
    lwlaf::host::spawn_blocking(f).await.map_err(|e| e.to_string())?
}

fn sources(app: &AppState) -> Vec<DataSource> {
    source::load(crate::ipc::project_root(app).as_deref()).0
}

fn find_source(app: &AppState, id: &str) -> R<DataSource> {
    sources(app).into_iter().find(|s| s.id == id).ok_or_else(|| format!("no data source `{id}`"))
}

pub fn db_drivers() -> Value {
    let tool = |t: &str| crate::which::which(t).is_ok();
    json!([
        { "kind": "sqlite", "name": "SQLite", "available": cfg!(feature = "sqlite"), "dump": true },
        { "kind": "postgres", "name": "PostgreSQL", "available": cfg!(feature = "postgres"), "port": 5432, "dump": tool("pg_dump"), "restore": tool("psql") },
        { "kind": "mysql", "name": "MySQL / MariaDB", "available": cfg!(feature = "mysql"), "port": 3306, "dump": tool("mysqldump") || tool("mariadb-dump"), "restore": tool("mysql") || tool("mariadb") },
        { "kind": "redis", "name": "Redis", "available": true, "port": 6379, "dump": false },
        { "kind": "clickhouse", "name": "ClickHouse (HTTP)", "available": true, "port": 8123, "dump": false },
        { "kind": "duckdb", "name": "DuckDB (duckdb CLI)", "available": tool("duckdb"), "file": true, "dump": false },
        { "kind": "elastic", "name": "Elasticsearch / OpenSearch", "available": true, "port": 9200, "dump": false },
        { "kind": "postgres", "flavor": "cockroachdb", "name": "CockroachDB", "available": cfg!(feature = "postgres"), "port": 26257, "dump": false },
        { "kind": "postgres", "flavor": "yugabytedb", "name": "YugabyteDB", "available": cfg!(feature = "postgres"), "port": 5433, "dump": tool("pg_dump") },
        { "kind": "postgres", "flavor": "redshift", "name": "Amazon Redshift", "available": cfg!(feature = "postgres"), "port": 5439, "dump": false },
        { "kind": "postgres", "flavor": "timescaledb", "name": "TimescaleDB", "available": cfg!(feature = "postgres"), "port": 5432, "dump": tool("pg_dump") },
        { "kind": "postgres", "flavor": "greenplum", "name": "Greenplum", "available": cfg!(feature = "postgres"), "port": 5432, "dump": tool("pg_dump") },
        { "kind": "mysql", "flavor": "mariadb", "name": "MariaDB", "available": cfg!(feature = "mysql"), "port": 3306, "dump": tool("mariadb-dump") || tool("mysqldump") },
        { "kind": "mysql", "flavor": "tidb", "name": "TiDB", "available": cfg!(feature = "mysql"), "port": 4000, "dump": tool("mysqldump") },
        { "kind": "mysql", "flavor": "doris", "name": "Apache Doris / SelectDB", "available": cfg!(feature = "mysql"), "port": 9030, "dump": false },
        { "kind": "mysql", "flavor": "starrocks", "name": "StarRocks", "available": cfg!(feature = "mysql"), "port": 9030, "dump": false },
        { "kind": "mysql", "flavor": "oceanbase", "name": "OceanBase (MySQL mode)", "available": cfg!(feature = "mysql"), "port": 2881, "dump": false },
        { "kind": "mysql", "flavor": "manticore", "name": "Manticore Search", "available": cfg!(feature = "mysql"), "port": 9306, "dump": false },
        { "kind": "elastic", "flavor": "opensearch", "name": "OpenSearch", "available": true, "port": 9200, "dump": false },
        { "kind": "mongo", "name": "MongoDB (mongosh)", "available": tool("mongosh"), "port": 27017, "dump": tool("mongodump"), "restore": tool("mongorestore") },
    ])
}

pub fn db_sources(app: State<AppState>) -> Value {
    let (list, errors) = source::load(crate::ipc::project_root(&app).as_deref());
    json!({ "sources": list, "errors": errors })
}

pub fn db_source_save(app: State<AppState>, mut source: DataSource) -> R<DataSource> {
    let root = crate::ipc::project_root(&app);
    if source.kind == Kind::Sqlite && source.file.trim().is_empty() {
        return Err("choose a database file".into());
    }
    if !source.kind.file_based() && source.host.trim().is_empty() {
        return Err("enter a host".into());
    }
    if source.scope != "project" {
        source.scope = "global".into();
    }
    if source.id.is_empty() {
        source.id = source::new_id(&source.label());
    }
    if source.name.is_empty() {
        source.name = source.label();
    }
    let mut all = source::load(root.as_deref()).0;
    all.retain(|s| s.id != source.id);
    all.push(source.clone());
    for scope in ["global", "project"] {
        if scope == "project" && root.is_none() {
            continue;
        }
        source::save(&all, scope, root.as_deref())?;
    }
    Ok(source)
}

pub fn db_source_delete(app: State<AppState>, id: String) -> R<()> {
    let root = crate::ipc::project_root(&app);
    let mut all = source::load(root.as_deref()).0;
    let Some(s) = all.iter().find(|s| s.id == id).cloned() else {
        return Err(format!("no data source `{id}`"));
    };
    all.retain(|x| x.id != id);
    source::save(&all, &s.scope, root.as_deref())
}

pub fn db_detect(app: State<AppState>) -> R<Vec<data::Detected>> {
    let root = crate::ipc::project_root(&app).ok_or("open a folder first")?;
    let known = sources(&app);
    Ok(data::detect(&root)
        .into_iter()
        .filter(|d| {
            !known.iter().any(|k| {
                k.kind == d.source.kind
                    && k.host == d.source.host
                    && k.port() == d.source.port()
                    && k.database == d.source.database
                    && k.file == d.source.file
            })
        })
        .collect())
}

pub async fn db_test(source: DataSource, password: Option<String>) -> R<Value> {
    blocking(move || {
        let started = std::time::Instant::now();
        let pw = source.resolve_password(password);
        let (mut d, _t) = super::session::open_driver(&source, pw.as_deref())?;
        let version = d.server_version()?;
        Ok(json!({ "version": version, "ms": started.elapsed().as_millis() as u64 }))
    })
    .await
}

fn session_info(s: &Session) -> Value {
    let tx = lock(&s.tx).clone();
    json!({ "session": s.id, "source": s.source, "version": s.version, "dialect": s.dialect, "auto_commit": tx.auto_commit, "in_transaction": tx.in_transaction })
}

pub async fn db_connect(
    app: State<'_, AppState>,
    db: State<'_, DbState>,
    id: Option<String>,
    source: Option<DataSource>,
    password: Option<String>,
) -> R<Value> {
    let src = match (id, source) {
        (Some(id), _) => find_source(&app, &id)?,
        (None, Some(s)) => s,
        _ => return Err("pass a data source id or definition".into()),
    };
    let sid = db.next.fetch_add(1, Ordering::Relaxed) + 1;
    let s = blocking(move || Session::open(sid, src, password)).await?;
    let s = Arc::new(s);
    let s2 = s.clone();
    let (schemas, current) = blocking(move || s2.call(|d, _| (d.schemas(), d.current_schema()))).await?;
    lock(&db.sessions).insert(sid, s.clone());
    let mut info = session_info(&s);
    info["schemas"] = json!(schemas.unwrap_or_default());
    info["current_schema"] = json!(current.unwrap_or_default());
    Ok(info)
}

pub fn db_disconnect(db: State<DbState>, session: u32) -> bool {
    lock(&db.sessions).remove(&session).is_some()
}

pub fn db_sessions(db: State<DbState>) -> Vec<Value> {
    lock(&db.sessions).values().map(|s| session_info(s)).collect()
}

pub async fn db_run(
    db: State<'_, DbState>,
    session: u32,
    sql: String,
    options: Option<ExecOptions>,
) -> R<ScriptResult> {
    let s = get_session(&db, session)?;
    let mut opts = options.unwrap_or_default();
    if opts.max_rows == 0 && !opts.no_auto_limit {
        opts.max_rows = 500;
    }
    let s2 = s.clone();
    let text = sql.clone();
    let result = blocking(move || {
        let src = s2.source.clone();
        s2.call(move |d, t| run_script(d, t, &src, &text, &opts))
    })
    .await?;
    let ddl = result.results.iter().any(|r| {
        matches!(
            split::first_keyword(&r.statement).as_str(),
            "CREATE" | "DROP" | "ALTER" | "RENAME" | "COMMENT" | "TRUNCATE"
        )
    });
    if ddl {
        s.invalidate();
    }
    let mut entries: Vec<Entry> = result
        .results
        .iter()
        .map(|r| Entry {
            time: history::now(),
            source_id: s.source.id.clone(),
            source: s.source.label(),
            sql: r.statement.clone(),
            ok: true,
            rows: r.affected.or(Some(r.rows.len() as u64)),
            ms: r.elapsed_ms,
            error: String::new(),
        })
        .collect();
    entries.extend(result.errors.iter().map(|e| Entry {
        time: history::now(),
        source_id: s.source.id.clone(),
        source: s.source.label(),
        sql: e.statement.clone(),
        ok: false,
        rows: None,
        ms: 0,
        error: e.message.clone(),
    }));
    if result.needs_confirmation.is_none() {
        std::thread::spawn(move || history::record(&entries));
    }
    Ok(result)
}

pub fn db_cancel(db: State<DbState>, session: u32) -> R<()> {
    get_session(&db, session)?.cancel()
}

pub async fn db_transaction(
    db: State<'_, DbState>,
    session: u32,
    action: String,
    auto_commit: Option<bool>,
) -> R<Value> {
    let s = get_session(&db, session)?;
    let s2 = s.clone();
    blocking(move || {
        s2.call(move |d, t| -> R<()> {
            match action.as_str() {
                "begin" if !t.in_transaction => {
                    d.begin()?;
                    t.in_transaction = true;
                }
                "commit" if t.in_transaction => {
                    d.commit()?;
                    t.in_transaction = false;
                }
                "rollback" if t.in_transaction => {
                    d.rollback()?;
                    t.in_transaction = false;
                }
                "mode" => {
                    if let Some(a) = auto_commit {
                        if a && t.in_transaction {
                            d.commit()?;
                            t.in_transaction = false;
                        }
                        t.auto_commit = a;
                    }
                }
                _ => {}
            }
            Ok(())
        })?
    })
    .await?;
    Ok(session_info(&s))
}

pub async fn db_explain(db: State<'_, DbState>, session: u32, sql: String, analyze: bool) -> R<QueryResult> {
    let s = get_session(&db, session)?;
    if analyze && s.source.production {
        return Err("EXPLAIN ANALYZE runs the statement; it is disabled for production data sources".into());
    }
    blocking(move || s.call(move |d, _| d.explain(sql.trim().trim_end_matches(';'), analyze))?).await
}

pub async fn db_schemas(db: State<'_, DbState>, session: u32) -> R<Vec<String>> {
    let s = get_session(&db, session)?;
    blocking(move || s.call(|d, _| d.schemas())?).await
}

pub async fn db_catalog(db: State<'_, DbState>, session: u32, schema: String, refresh: Option<bool>) -> R<Catalog> {
    let s = get_session(&db, session)?;
    blocking(move || s.catalog(&schema, refresh.unwrap_or(false))).await
}

pub async fn db_ddl(db: State<'_, DbState>, session: u32, schema: String, name: String, kind: String) -> R<String> {
    let s = get_session(&db, session)?;
    blocking(move || s.call(move |d, _| d.ddl(&schema, &name, &kind))?).await
}

fn find_table(s: &Session, schema: &str, table: &str) -> R<super::Table> {
    let cat = s.catalog(schema, false)?;
    complete::find_table(&cat, Some(schema), table).cloned().ok_or_else(|| format!("no table {schema}.{table}"))
}

#[allow(clippy::too_many_arguments)]
pub async fn db_table_data(
    db: State<'_, DbState>,
    session: u32,
    schema: String,
    table: String,
    offset: Option<usize>,
    limit: Option<usize>,
    filter: Option<String>,
    order: Option<String>,
    count: Option<bool>,
) -> R<Value> {
    let s = get_session(&db, session)?;
    blocking(move || {
        let d = s.dialect;
        let limit = limit.unwrap_or(200).clamp(1, 100_000);
        let q = data::page_query(d, &schema, &table, filter.as_deref().unwrap_or(""), order.as_deref().unwrap_or(""), limit + 1, offset.unwrap_or(0))?;
        let c = if count.unwrap_or(false) { Some(data::count_query(d, &schema, &table, filter.as_deref().unwrap_or(""))?) } else { None };
        let (mut result, total) = s.call(move |drv, _| -> R<(QueryResult, Option<i64>)> {
            let r = drv.execute(&q, limit)?;
            let total = match c {
                Some(cq) => drv.execute(&cq, 1)?.rows.first().and_then(|r| match r.first() {
                    Some(super::Cell::Int(n)) => Some(*n),
                    Some(other) => other.as_text().parse().ok(),
                    None => None,
                }),
                None => None,
            };
            Ok((r, total))
        })??;
        result.statement = format!("{schema}.{table}");
        let key = find_table(&s, &schema, &table).map(|t| {
            let pk = t.primary_key();
            if pk.is_empty() { t.indexes.iter().find(|i| i.unique).map(|i| i.columns.clone()).unwrap_or_default() } else { pk }
        });
        Ok(json!({ "result": result, "total": total, "key_columns": key.unwrap_or_default(), "read_only": s.source.read_only }))
    })
    .await
}

pub async fn db_edit(
    db: State<'_, DbState>,
    session: u32,
    schema: String,
    table: String,
    edits: Vec<Edit>,
    preview: bool,
) -> R<Value> {
    let s = get_session(&db, session)?;
    if s.source.read_only {
        return Err("this data source is read-only".into());
    }
    blocking(move || {
        let t = find_table(&s, &schema, &table)?;
        let plan = data::plan_edits(&t, &schema, &edits, s.dialect)?;
        if preview || plan.statements.is_empty() {
            return Ok(json!({ "statements": plan.statements, "applied": false, "warning": plan.warning }));
        }
        let stmts = plan.statements.clone();
        let expect = plan.expect_one.clone();
        s.call(move |d, tx| -> R<()> {
            let own = !tx.in_transaction;
            if own {
                d.begin()?;
            }
            for (sql, one) in stmts.iter().zip(expect) {
                let r = d.execute(sql, 0);
                let bad = match &r {
                    Ok(q) if one && q.affected.is_some_and(|n| n != 1) => Some(format!(
                        "expected to change 1 row but changed {}; nothing was saved",
                        q.affected.unwrap_or(0)
                    )),
                    Ok(_) => None,
                    Err(e) => Some(e.clone()),
                };
                if let Some(e) = bad {
                    if own {
                        let _ = d.rollback();
                    }
                    return Err(format!("{e}\n{sql}"));
                }
            }
            if own {
                d.commit()?;
            }
            Ok(())
        })??;
        Ok(json!({ "statements": plan.statements, "applied": true, "warning": plan.warning }))
    })
    .await
}

pub fn db_render(
    result: QueryResult,
    format: String,
    table: Option<String>,
    dialect: Option<String>,
    null_text: Option<String>,
) -> R<String> {
    export::render(
        &result,
        &format,
        table.as_deref().unwrap_or(""),
        Dialect::parse(dialect.as_deref().unwrap_or("")),
        null_text.as_deref().unwrap_or(""),
    )
}

pub fn db_export_formats() -> Value {
    json!(
        export::FORMATS.iter().map(|(id, name, ext)| json!({ "id": id, "name": name, "ext": ext })).collect::<Vec<_>>()
    )
}

#[allow(clippy::too_many_arguments)]
pub async fn db_export(
    db: State<'_, DbState>,
    session: u32,
    sql: Option<String>,
    schema: Option<String>,
    table: Option<String>,
    format: String,
    path: String,
    max_rows: Option<usize>,
) -> R<Value> {
    let s = get_session(&db, session)?;
    blocking(move || {
        let d = s.dialect;
        let (query, name) = match (&sql, &table) {
            (Some(q), _) if !q.trim().is_empty() => {
                (q.trim().trim_end_matches(';').to_string(), table.clone().unwrap_or_default())
            }
            (_, Some(t)) => (
                format!("SELECT * FROM {}", d.qualified(schema.as_deref(), t)),
                match &schema {
                    Some(sc) => format!("{sc}.{t}"),
                    None => t.clone(),
                },
            ),
            _ => return Err("pass a query or a table".into()),
        };
        if split::split(&query, d).len() > 1 {
            return Err("export runs a single statement".into());
        }
        if s.source.read_only && !super::is_read_only_statement(&query) {
            return Err("this data source is read-only".into());
        }
        let cap = max_rows.unwrap_or(1_000_000);
        let r = s.call(move |drv, _| drv.execute(&query, cap))??;
        let bytes = if format == "xlsx" {
            super::tools::xlsx_write(&r, if name.is_empty() { "Result" } else { &name })
        } else {
            export::render(&r, &format, &name, d, "")?.into_bytes()
        };
        let p = PathBuf::from(&path);
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::write(&p, bytes).map_err(|e| format!("cannot write {path}: {e}"))?;
        Ok(json!({ "rows": r.rows.len(), "truncated": r.truncated, "path": path }))
    })
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn db_import(
    db: State<'_, DbState>,
    session: u32,
    schema: Option<String>,
    table: String,
    path: String,
    header: Option<bool>,
    create: Option<bool>,
    delimiter: Option<String>,
    empty_as_null: Option<bool>,
) -> R<Value> {
    let s = get_session(&db, session)?;
    if s.source.read_only {
        return Err("this data source is read-only".into());
    }
    blocking(move || {
        let rows = if path.to_ascii_lowercase().ends_with(".xlsx") {
            super::tools::xlsx_read(&std::fs::read(&path).map_err(|e| format!("cannot read {path}: {e}"))?)?
        } else {
            let text = std::fs::read_to_string(&path).map_err(|e| format!("cannot read {path}: {e}"))?;
            let sep =
                delimiter.and_then(|d| d.chars().next()).unwrap_or(if path.ends_with(".tsv") { '\t' } else { ',' });
            export::parse_csv(&text, sep)
        };
        let target = match &schema {
            Some(sc) if !(sc.is_empty() || s.dialect == Dialect::Sqlite && sc == "main") => format!("{sc}.{table}"),
            _ => table.clone(),
        };
        let (stmts, count) = export::import_statements(
            &rows,
            &target,
            header.unwrap_or(true),
            create.unwrap_or(false),
            s.dialect,
            empty_as_null.unwrap_or(true),
        )?;
        s.call(move |d, tx| -> R<()> {
            let own = !tx.in_transaction;
            if own {
                d.begin()?;
            }
            for st in &stmts {
                if let Err(e) = d.execute(st, 0) {
                    if own {
                        let _ = d.rollback();
                    }
                    return Err(format!("import failed, nothing was saved: {e}"));
                }
            }
            if own {
                d.commit()?;
            }
            Ok(())
        })??;
        s.invalidate();
        Ok(json!({ "rows": count }))
    })
    .await
}

pub fn db_complete(
    db: State<DbState>,
    session: Option<u32>,
    sql: String,
    offset: usize,
    dialect: Option<String>,
) -> Value {
    let (d, cat) = match session.and_then(|id| lock(&db.sessions).get(&id).cloned()) {
        Some(s) => (s.dialect, s.cached_catalog()),
        None => (Dialect::parse(dialect.as_deref().unwrap_or("")), Catalog::default()),
    };
    let byte = crate::ipc::utf16_to_byte(&sql, offset);
    let (start, items) = complete::complete(&sql, byte, d, &cat);
    json!({ "start": crate::ipc::byte_to_utf16(&sql, start), "items": items })
}

pub fn db_inspect(
    db: State<DbState>,
    session: Option<u32>,
    sql: String,
    dialect: Option<String>,
) -> Vec<inspect::Problem> {
    let s = session.and_then(|id| lock(&db.sessions).get(&id).cloned());
    let d = s.as_ref().map_or_else(|| Dialect::parse(dialect.as_deref().unwrap_or("")), |s| s.dialect);
    let cat = s.as_ref().map(|s| s.cached_catalog()).filter(|c| !c.schemas.is_empty());
    inspect::inspect(&sql, d, cat.as_ref())
        .into_iter()
        .map(|mut p| {
            p.start = crate::ipc::byte_to_utf16(&sql, p.start);
            p.end = crate::ipc::byte_to_utf16(&sql, p.end);
            if let Some(f) = &mut p.fix {
                f.start = crate::ipc::byte_to_utf16(&sql, f.start);
                f.end = crate::ipc::byte_to_utf16(&sql, f.end);
            }
            p
        })
        .collect()
}

pub fn db_format(sql: String, dialect: Option<String>, upper: Option<bool>, indent: Option<usize>) -> String {
    format::format(
        &sql,
        Dialect::parse(dialect.as_deref().unwrap_or("")),
        &format::Options { upper: upper.unwrap_or(true), indent: indent.unwrap_or(4).clamp(1, 8) },
    )
}

pub fn db_statement_at(sql: String, offset: usize, dialect: Option<String>) -> Option<Value> {
    let byte = crate::ipc::utf16_to_byte(&sql, offset);
    split::statement_at(&sql, Dialect::parse(dialect.as_deref().unwrap_or("")), byte).map(|s| {
        json!({ "text": s.text, "start": crate::ipc::byte_to_utf16(&sql, s.start), "end": crate::ipc::byte_to_utf16(&sql, s.end), "line": s.line })
    })
}

pub fn db_parameters(sql: String, dialect: Option<String>) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for p in split::parameters(&sql, Dialect::parse(dialect.as_deref().unwrap_or(""))) {
        if !names.contains(&p.name) {
            names.push(p.name);
        }
    }
    names
}

pub fn db_history(source_id: Option<String>, query: Option<String>, limit: Option<usize>) -> Vec<Entry> {
    history::list(source_id.as_deref(), query.as_deref(), limit.unwrap_or(200).min(5000))
}

pub fn db_history_clear() -> R<()> {
    history::clear()
}

pub fn db_favorites() -> Vec<Favorite> {
    history::favorites()
}

pub fn db_favorite_save(favorite: Favorite, remove: Option<bool>) -> R<Vec<Favorite>> {
    history::save_favorite(favorite, remove.unwrap_or(false))
}

pub async fn db_diff(
    db: State<'_, DbState>,
    session_a: u32,
    schema_a: String,
    session_b: u32,
    schema_b: String,
) -> R<Value> {
    let a = get_session(&db, session_a)?;
    let b = get_session(&db, session_b)?;
    blocking(move || {
        let from = a.catalog(&schema_a, true)?.schemas.into_iter().next().unwrap_or_default();
        let mut to = b.catalog(&schema_b, true)?.schemas.into_iter().next().unwrap_or_default();
        to.name = from.name.clone();
        let statements = diff::diff_schemas(&from, &to, a.dialect);
        let note = (a.dialect != b.dialect).then(|| {
            "The two databases use different SQL dialects; review types before running the script".to_string()
        });
        Ok(json!({ "statements": statements, "script": statements.join("\n\n"), "note": note }))
    })
    .await
}

pub async fn db_erd(db: State<'_, DbState>, session: u32, schema: String) -> R<String> {
    let s = get_session(&db, session)?;
    blocking(move || Ok(diff::mermaid(&s.catalog(&schema, false)?.schemas.into_iter().next().unwrap_or_default())))
        .await
}

pub async fn db_search(
    db: State<'_, DbState>,
    session: u32,
    schema: String,
    text: String,
    per_table: Option<usize>,
) -> R<Vec<Value>> {
    let s = get_session(&db, session)?;
    if text.trim().is_empty() {
        return Ok(Vec::new());
    }
    blocking(move || {
        let cat = s.catalog(&schema, false)?;
        let queries: Vec<(String, String)> = cat
            .schemas
            .iter()
            .flat_map(|sc| sc.tables.iter())
            .filter_map(|t| {
                data::search_queries(t, &schema, &text, s.dialect, per_table.unwrap_or(20)).map(|q| (t.name.clone(), q))
            })
            .collect();
        s.call(move |d, _| {
            queries
                .into_iter()
                .filter_map(|(t, q)| match d.execute(&q, 0) {
                    Ok(r) if !r.rows.is_empty() => Some(json!({ "table": t, "result": r })),
                    _ => None,
                })
                .collect::<Vec<_>>()
        })
    })
    .await
}

pub async fn db_processes(db: State<'_, DbState>, session: u32) -> R<QueryResult> {
    let s = get_session(&db, session)?;
    blocking(move || s.call(|d, _| d.processes())?).await
}

pub async fn db_kill(db: State<'_, DbState>, session: u32, id: String, terminate: Option<bool>) -> R<()> {
    let s = get_session(&db, session)?;
    blocking(move || s.call(move |d, _| d.kill(&id, terminate.unwrap_or(false)))?).await
}

pub async fn db_template(
    db: State<'_, DbState>,
    session: u32,
    schema: String,
    table: String,
    kind: String,
) -> R<String> {
    let s = get_session(&db, session)?;
    blocking(move || data::template(&find_table(&s, &schema, &table)?, &schema, &kind, s.dialect)).await
}

pub fn db_rename(
    db: State<DbState>,
    session: u32,
    schema: String,
    table: String,
    column: Option<String>,
    new_name: String,
) -> R<String> {
    let s = get_session(&db, session)?;
    data::rename_sql(&schema, &table, column.as_deref(), &new_name, s.dialect)
}

pub async fn db_redis_keys(
    db: State<'_, DbState>,
    session: u32,
    pattern: Option<String>,
    cursor: Option<String>,
    count: Option<u32>,
) -> R<Value> {
    let s = get_session(&db, session)?;
    if s.source.kind != Kind::Redis {
        return Err("not a Redis connection".into());
    }
    blocking(move || {
        s.call(move |d, _| -> R<Value> {
            let r = redis_of(d)?;
            let page = r.keys(
                pattern.as_deref().unwrap_or("*"),
                cursor.as_deref().unwrap_or("0"),
                count.unwrap_or(200).min(5000),
            )?;
            serde_json::to_value(page).map_err(|e| e.to_string())
        })?
    })
    .await
}

pub async fn db_redis_value(db: State<'_, DbState>, session: u32, key: String, limit: Option<usize>) -> R<QueryResult> {
    let s = get_session(&db, session)?;
    if s.source.kind != Kind::Redis {
        return Err("not a Redis connection".into());
    }
    blocking(move || s.call(move |d, _| redis_of(d)?.value(&key, limit.unwrap_or(500)))?).await
}

fn redis_of(d: &mut dyn super::driver::Driver) -> R<&mut super::redis::Redis> {
    if d.kind() != Kind::Redis {
        return Err("not a Redis connection".into());
    }
    d.as_any().downcast_mut::<super::redis::Redis>().ok_or_else(|| "not a Redis connection".to_string())
}

fn dump_command(src: &DataSource, path: &Path, restore: bool) -> R<(String, Vec<(String, String)>)> {
    let q = |s: &str| crate::languages::shell_quote(s);
    let file = q(&path.to_string_lossy());
    let port = src.port().to_string();
    match (src.kind, restore) {
        (Kind::Postgres, false) => {
            crate::which::which("pg_dump")
                .map_err(|_| "pg_dump is not installed (PostgreSQL client tools)".to_string())?;
            Ok((
                format!(
                    "pg_dump --no-password -h {} -p {port} -U {} -f {file} {}",
                    q(&src.host),
                    q(&src.user),
                    q(&src.database)
                ),
                vec![],
            ))
        }
        (Kind::Postgres, true) => {
            crate::which::which("psql").map_err(|_| "psql is not installed (PostgreSQL client tools)".to_string())?;
            Ok((
                format!(
                    "psql --no-password -v ON_ERROR_STOP=1 -h {} -p {port} -U {} -d {} -f {file}",
                    q(&src.host),
                    q(&src.user),
                    q(&src.database)
                ),
                vec![],
            ))
        }
        (Kind::Mysql, false) => {
            let bin = if crate::which::which("mysqldump").is_ok() {
                "mysqldump"
            } else if crate::which::which("mariadb-dump").is_ok() {
                "mariadb-dump"
            } else {
                return Err("mysqldump is not installed".into());
            };
            Ok((
                format!(
                    "{bin} --single-transaction --routines --triggers -h {} -P {port} -u {} --result-file={file} {}",
                    q(&src.host),
                    q(&src.user),
                    q(&src.database)
                ),
                vec![],
            ))
        }
        (Kind::Mysql, true) => {
            let bin = if crate::which::which("mysql").is_ok() {
                "mysql"
            } else if crate::which::which("mariadb").is_ok() {
                "mariadb"
            } else {
                return Err("the mysql client is not installed".into());
            };
            Ok((
                format!("{bin} -h {} -P {port} -u {} {} < {file}", q(&src.host), q(&src.user), q(&src.database)),
                vec![],
            ))
        }
        _ => Err(
            "dump and restore through external tools are available for PostgreSQL and MySQL; SQLite is dumped natively"
                .into(),
        ),
    }
}

pub async fn db_dump(
    app_handle: AppHandle,
    app: State<'_, AppState>,
    id: String,
    path: String,
    restore: Option<bool>,
    password: Option<String>,
) -> R<Value> {
    let src = find_source(&app, &id)?;
    let restore = restore.unwrap_or(false);
    if restore && src.read_only {
        return Err("this data source is read-only".into());
    }
    if src.ssh.is_some() {
        return Err("dump over an SSH tunnel is not supported yet; run the tool on the server".into());
    }
    if src.kind == Kind::Sqlite {
        let s = Arc::new(
            blocking({
                let src = src.clone();
                move || Session::open(0, src, None)
            })
            .await?,
        );
        return blocking(move || {
            if restore {
                let sql = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
                let src = s.source.clone();
                let r = s.call(move |d, t| {
                    run_script(d, t, &src, &sql, &ExecOptions { no_auto_limit: true, ..Default::default() })
                })?;
                if let Some(e) = r.errors.first() {
                    return Err(format!("restore stopped at line {}: {}", e.line, e.message));
                }
                return Ok(json!({ "statements": r.results.len() }));
            }
            let text = s.call(sqlite_dump)??;
            std::fs::write(&path, text).map_err(|e| e.to_string())?;
            Ok(json!({ "path": path }))
        })
        .await;
    }
    let (cmd, mut env) = dump_command(&src, Path::new(&path), restore)?;
    if let Some(pw) = src.resolve_password(password) {
        env.push((if src.kind == Kind::Postgres { "PGPASSWORD" } else { "MYSQL_PWD" }.to_string(), pw));
    }
    if src.kind == Kind::Postgres && src.ssl != "prefer" {
        env.push(("PGSSLMODE".into(), src.ssl.clone()));
    }
    let cwd = crate::ipc::project_root(&app).unwrap_or_else(std::env::temp_dir);
    let label = if restore { "Database restore" } else { "Database dump" };
    let job = crate::ipc::start_tool_job(&app_handle, &app, cmd, label, &cwd, env);
    Ok(json!({ "job": job }))
}

fn sqlite_dump(d: &mut dyn super::driver::Driver, _t: &mut super::session::Tx) -> R<String> {
    let mut out = String::from("PRAGMA foreign_keys = OFF;\nBEGIN TRANSACTION;\n");
    let objects = d.execute("SELECT type, name, sql FROM sqlite_master WHERE sql IS NOT NULL AND name NOT LIKE 'sqlite_%' ORDER BY CASE type WHEN 'table' THEN 0 WHEN 'index' THEN 1 WHEN 'view' THEN 2 ELSE 3 END, name", 0)?;
    let mut later = Vec::new();
    for row in &objects.rows {
        let (kind, name, sql) = (row[0].as_text(), row[1].as_text(), row[2].as_text());
        if kind != "table" {
            later.push(format!("{sql};"));
            continue;
        }
        out.push_str(&format!("{sql};\n"));
        let data = d.execute(&format!("SELECT * FROM {}", Dialect::Sqlite.quote_ident(&name)), 0)?;
        out.push_str(&export::render(&data, "sql", &name, Dialect::Sqlite, "")?);
    }
    for l in later {
        out.push_str(&l);
        out.push('\n');
    }
    out.push_str("COMMIT;\nPRAGMA foreign_keys = ON;\n");
    Ok(out)
}

pub async fn db_preview_file(path: String, limit: Option<usize>) -> R<QueryResult> {
    blocking(move || super::extra::preview_file(&path, limit.unwrap_or(1000).min(100_000))).await
}

#[allow(clippy::too_many_arguments)]
pub async fn db_transfer(
    db: State<'_, DbState>,
    source: u32,
    schema: String,
    table: String,
    target: u32,
    target_schema: Option<String>,
    target_table: Option<String>,
    create: bool,
    max_rows: Option<usize>,
) -> R<Value> {
    let (src, dst) = (get_session(&db, source)?, get_session(&db, target)?);
    if dst.source.read_only {
        return Err("the target data source is read-only".into());
    }
    blocking(move || {
        let (sd, dd) = (src.dialect, dst.dialect);
        let (sc, tb) = (schema.clone(), table.clone());
        let t = src.call(move |d, _| super::tools::find_table(d, &sc, &tb))??;
        let tname = target_table.filter(|x| !x.is_empty()).unwrap_or_else(|| table.clone());
        let tschema = target_schema.filter(|x| !x.is_empty());
        let target_q = dd.qualified(tschema.as_deref(), &tname);
        let create_sql = create.then(|| super::tools::create_table_sql(&t, tschema.as_deref(), &tname, dd));
        let order = super::tools::order_clause(&t, sd);
        let cap = max_rows.unwrap_or(10_000_000);
        let mut copied = 0usize;
        let mut first = true;
        loop {
            let (sc, tb, ord) = (schema.clone(), table.clone(), order.clone());
            let off = copied;
            let page = src.call(move |d, _| super::tools::read_page(d, sd, &sc, &tb, &ord, 2000, off))??;
            if page.rows.is_empty() && !first {
                break;
            }
            let cols: Vec<String> = page.columns.iter().map(|c| c.name.clone()).collect();
            let stmts = super::tools::transfer_batches(&cols, &page.rows, &target_q, dd);
            let n = page.rows.len();
            let create_now = if first { create_sql.clone() } else { None };
            dst.call(move |d, tx| -> R<()> {
                if let Some(c) = create_now {
                    d.execute(&c, 0).map_err(|e| format!("creating the target table failed: {e}"))?;
                }
                let own = !tx.in_transaction && d.begin().is_ok();
                for st in &stmts {
                    if let Err(e) = d.execute(st, 0) {
                        if own {
                            let _ = d.rollback();
                        }
                        return Err(format!("insert failed: {e}"));
                    }
                }
                if own {
                    d.commit()?;
                }
                Ok(())
            })??;
            first = false;
            copied += n;
            if n < 2000 || copied >= cap {
                break;
            }
        }
        dst.invalidate();
        Ok(json!({ "rows": copied, "created": create }))
    })
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn db_compare_data(
    db: State<'_, DbState>,
    source: u32,
    schema: String,
    table: String,
    target: u32,
    target_schema: Option<String>,
    target_table: Option<String>,
    keys: Vec<String>,
    delete_extra: bool,
    max_rows: Option<usize>,
) -> R<super::tools::CompareResult> {
    let (src, dst) = (get_session(&db, source)?, get_session(&db, target)?);
    blocking(move || {
        let cap = max_rows.unwrap_or(200_000).min(2_000_000);
        let (sd, dd) = (src.dialect, dst.dialect);
        let tschema = target_schema.filter(|x| !x.is_empty()).unwrap_or_else(|| schema.clone());
        let tname = target_table.filter(|x| !x.is_empty()).unwrap_or_else(|| table.clone());
        let (sc, tb) = (schema.clone(), table.clone());
        let t = src.call(move |d, _| super::tools::find_table(d, &sc, &tb))??;
        let keys = super::tools::key_columns(&t, &keys);
        if keys.is_empty() {
            return Err("the table has no primary key; choose key columns".into());
        }
        let order = keys.iter().map(|k| sd.quote_ident(k)).collect::<Vec<_>>().join(", ");
        let order_t = keys.iter().map(|k| dd.quote_ident(k)).collect::<Vec<_>>().join(", ");
        let (sc, tb) = (schema.clone(), table.clone());
        let a = src.call(move |d, _| super::tools::read_page(d, sd, &sc, &tb, &order, cap + 1, 0))??;
        let (ts, tn) = (tschema.clone(), tname.clone());
        let b = dst.call(move |d, _| super::tools::read_page(d, dd, &ts, &tn, &order_t, cap + 1, 0))??;
        let truncated = a.rows.len() > cap || b.rows.len() > cap;
        let cols = |r: &QueryResult| r.columns.iter().map(|c| c.name.clone()).collect::<Vec<_>>();
        let target_q = dd.qualified(Some(&tschema), &tname);
        let mut r = super::tools::compare_rows(
            &cols(&a),
            &a.rows[..a.rows.len().min(cap)],
            &cols(&b),
            &b.rows[..b.rows.len().min(cap)],
            &keys,
            &target_q,
            dd,
            delete_extra,
        )?;
        r.truncated = truncated;
        Ok(r)
    })
    .await
}

pub async fn db_import_connections(path: Option<String>) -> R<Vec<DataSource>> {
    blocking(move || {
        let p = match path.filter(|p| !p.is_empty()) {
            Some(p) => PathBuf::from(p),
            None => super::tools::dbeaver_paths()
                .into_iter()
                .next()
                .ok_or("DBeaver was not found; choose a data-sources.json or Navicat .ncx file")?,
        };
        super::tools::import_connections(&p)
    })
    .await
}

pub async fn db_export_sources(
    app: State<'_, AppState>,
    path: String,
    passphrase: String,
    ids: Vec<String>,
    include_passwords: bool,
) -> R<usize> {
    let root = crate::ipc::project_root(&app);
    blocking(move || {
        let (list, _) = source::load(root.as_deref());
        let chosen: Vec<DataSource> = list.into_iter().filter(|s| ids.is_empty() || ids.contains(&s.id)).collect();
        let entries: Vec<Value> = chosen.iter().map(|s| json!({ "source": s, "password": if include_passwords { crate::features::credentials::get(&format!("db:{}", s.id)) } else { None } })).collect();
        let data = serde_json::to_vec(&json!({ "version": 1, "sources": entries })).map_err(|e| e.to_string())?;
        let enc = super::tools::encrypt(&data, &passphrase)?;
        std::fs::write(&path, enc).map_err(|e| format!("cannot write {path}: {e}"))?;
        Ok(chosen.len())
    })
    .await
}

pub async fn db_import_sources(path: String, passphrase: String) -> R<Vec<DataSource>> {
    blocking(move || {
        let data =
            super::tools::decrypt(&std::fs::read(&path).map_err(|e| format!("cannot read {path}: {e}"))?, &passphrase)?;
        let v: Value = serde_json::from_slice(&data).map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for e in v["sources"].as_array().into_iter().flatten() {
            let s: DataSource = serde_json::from_value(e["source"].clone()).map_err(|e| e.to_string())?;
            if let Some(pw) = e["password"].as_str() {
                crate::features::credentials::set(&format!("db:{}", s.id), "database", pw)?;
            }
            out.push(s);
        }
        Ok(out)
    })
    .await
}

fn services_file() -> PathBuf {
    crate::settings::config_dir().join("services.json")
}

fn load_services() -> Vec<Value> {
    std::fs::read_to_string(services_file()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

pub fn mw_services() -> Vec<Value> {
    load_services()
}

pub async fn mw_save_service(
    name: String,
    kind: String,
    url: String,
    user: String,
    password: Option<String>,
    vhost: Option<String>,
    namespace: Option<String>,
) -> R<()> {
    if name.is_empty() || name.len() > 100 || name.chars().any(char::is_control) {
        return Err("enter a name".into());
    }
    if !matches!(kind.as_str(), "rabbitmq" | "consul" | "etcd" | "nacos" | "kafka" | "mqtt" | "zookeeper") {
        return Err(format!("unsupported service {kind}"));
    }
    blocking(move || {
        let mut list = load_services();
        list.retain(|s| s["name"] != name.as_str());
        list.push(json!({ "name": name, "kind": kind, "url": url, "user": user, "vhost": vhost.unwrap_or_default(), "namespace": namespace.unwrap_or_default() }));
        if let Some(pw) = password.filter(|p| !p.is_empty()) {
            crate::features::credentials::set(&format!("svc:{name}"), "service", &pw)?;
        }
        if let Some(p) = services_file().parent() {
            std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
        }
        std::fs::write(services_file(), serde_json::to_string_pretty(&list).map_err(|e| e.to_string())?).map_err(|e| e.to_string())
    })
    .await
}

pub async fn mw_delete_service(name: String) -> R<()> {
    blocking(move || {
        let mut list = load_services();
        list.retain(|s| s["name"] != name.as_str());
        let _ = crate::features::credentials::delete(&format!("svc:{name}"));
        std::fs::write(services_file(), serde_json::to_string_pretty(&list).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())
    })
    .await
}

pub async fn mw_call(name: String, action: String, args: Value) -> R<Value> {
    blocking(move || {
        let s = load_services()
            .into_iter()
            .find(|s| s["name"] == name.as_str())
            .ok_or_else(|| format!("no service named {name}"))?;
        let mut e: super::middleware::Endpoint = serde_json::from_value(s).map_err(|e| e.to_string())?;
        e.password = crate::features::credentials::get(&format!("svc:{name}")).unwrap_or_default();
        super::middleware::call(&e, &action, &args)
    })
    .await
}

pub fn unknown_tables(sql: &str, cat: &Catalog) -> Vec<Value> {
    let known: std::collections::HashSet<String> =
        cat.schemas.iter().flat_map(|s| s.tables.iter().map(|t| t.name.to_lowercase())).collect();
    if known.is_empty() {
        return Vec::new();
    }
    let re = regex::Regex::new(
        r#"(?i)\b(?:from|join|into|update|table)\s+((?:[`"\[]?[\w$]+[`"\]]?\.)?[`"\[]?([\w$]+)[`"\]]?)"#,
    )
    .expect("valid regex");
    let ctes: std::collections::HashSet<String> =
        regex::Regex::new(r"(?i)(?:\bwith|,)\s+(?:recursive\s+)?([\w$]+)\s+as\s*\(")
            .expect("valid regex")
            .captures_iter(sql)
            .map(|c| c[1].to_lowercase())
            .collect();
    re.captures_iter(sql)
        .filter_map(|c| {
            let whole = c.get(1)?;
            let name = c.get(2)?.as_str();
            let lower = name.to_lowercase();
            if known.contains(&lower) || ctes.contains(&lower) || matches!(lower.as_str(), "select" | "lateral" | "unnest" | "dual" | "if" | "only") || name.chars().all(|ch| ch.is_ascii_digit()) {
                return None;
            }
            let start16 = sql[..whole.start()].encode_utf16().count();
            Some(json!({ "offset": start16, "length": whole.as_str().encode_utf16().count(), "message": format!("Unknown table `{name}`") }))
        })
        .collect()
}

pub async fn db_check_sql(db: State<'_, DbState>, session: Option<u32>, sql: String) -> R<Vec<Value>> {
    let Some(s) = session.and_then(|id| lock(&db.sessions).get(&id).cloned()) else { return Ok(Vec::new()) };
    blocking(move || {
        let mut cat = s.cached_catalog();
        if cat.schemas.is_empty() {
            let current = s.call(|d, _| d.current_schema()).ok().and_then(Result::ok).unwrap_or_default();
            cat = s.catalog(&current, false).unwrap_or_default();
        }
        Ok(unknown_tables(&sql, &cat))
    })
    .await
}

/// This module's commands, by the names the frontend calls.
pub(crate) fn lwlaf_commands(builder: lwlaf::Builder) -> lwlaf::Builder {
    use lwlaf::host;
    let builder = builder.command("db_drivers", |_args, _app| host::json(db_drivers()));
    let builder = builder.command("db_sources", |_args, app| host::json(db_sources(app.state::<AppState>())));
    let builder = builder.command("db_source_save", |args, app| {
        host::reply(db_source_save(app.state::<AppState>(), host::arg::<DataSource>(&args, "source")?))
    });
    let builder = builder.command("db_source_delete", |args, app| {
        host::reply(db_source_delete(app.state::<AppState>(), host::arg::<String>(&args, "id")?))
    });
    let builder = builder.command("db_detect", |_args, app| host::reply(db_detect(app.state::<AppState>())));
    let builder = builder.command("db_test", |args, _app| {
        host::reply(host::block_on(db_test(
            host::arg::<DataSource>(&args, "source")?,
            host::arg::<Option<String>>(&args, "password")?,
        )))
    });
    let builder = builder.command("db_connect", |args, app| {
        host::reply(host::block_on(db_connect(
            app.state::<AppState>(),
            app.state::<DbState>(),
            host::arg::<Option<String>>(&args, "id")?,
            host::arg::<Option<DataSource>>(&args, "source")?,
            host::arg::<Option<String>>(&args, "password")?,
        )))
    });
    let builder = builder.command("db_disconnect", |args, app| {
        host::json(db_disconnect(app.state::<DbState>(), host::arg::<u32>(&args, "session")?))
    });
    let builder = builder.command("db_sessions", |_args, app| host::json(db_sessions(app.state::<DbState>())));
    let builder = builder.command("db_run", |args, app| {
        host::reply(host::block_on(db_run(
            app.state::<DbState>(),
            host::arg::<u32>(&args, "session")?,
            host::arg::<String>(&args, "sql")?,
            host::arg::<Option<ExecOptions>>(&args, "options")?,
        )))
    });
    let builder = builder.command("db_cancel", |args, app| {
        host::reply(db_cancel(app.state::<DbState>(), host::arg::<u32>(&args, "session")?))
    });
    let builder = builder.command("db_transaction", |args, app| {
        host::reply(host::block_on(db_transaction(
            app.state::<DbState>(),
            host::arg::<u32>(&args, "session")?,
            host::arg::<String>(&args, "action")?,
            host::arg::<Option<bool>>(&args, "autoCommit")?,
        )))
    });
    let builder = builder.command("db_explain", |args, app| {
        host::reply(host::block_on(db_explain(
            app.state::<DbState>(),
            host::arg::<u32>(&args, "session")?,
            host::arg::<String>(&args, "sql")?,
            host::arg::<bool>(&args, "analyze")?,
        )))
    });
    let builder = builder.command("db_schemas", |args, app| {
        host::reply(host::block_on(db_schemas(app.state::<DbState>(), host::arg::<u32>(&args, "session")?)))
    });
    let builder = builder.command("db_catalog", |args, app| {
        host::reply(host::block_on(db_catalog(
            app.state::<DbState>(),
            host::arg::<u32>(&args, "session")?,
            host::arg::<String>(&args, "schema")?,
            host::arg::<Option<bool>>(&args, "refresh")?,
        )))
    });
    let builder = builder.command("db_ddl", |args, app| {
        host::reply(host::block_on(db_ddl(
            app.state::<DbState>(),
            host::arg::<u32>(&args, "session")?,
            host::arg::<String>(&args, "schema")?,
            host::arg::<String>(&args, "name")?,
            host::arg::<String>(&args, "kind")?,
        )))
    });
    let builder = builder.command("db_table_data", |args, app| {
        host::reply(host::block_on(db_table_data(
            app.state::<DbState>(),
            host::arg::<u32>(&args, "session")?,
            host::arg::<String>(&args, "schema")?,
            host::arg::<String>(&args, "table")?,
            host::arg::<Option<usize>>(&args, "offset")?,
            host::arg::<Option<usize>>(&args, "limit")?,
            host::arg::<Option<String>>(&args, "filter")?,
            host::arg::<Option<String>>(&args, "order")?,
            host::arg::<Option<bool>>(&args, "count")?,
        )))
    });
    let builder = builder.command("db_edit", |args, app| {
        host::reply(host::block_on(db_edit(
            app.state::<DbState>(),
            host::arg::<u32>(&args, "session")?,
            host::arg::<String>(&args, "schema")?,
            host::arg::<String>(&args, "table")?,
            host::arg::<Vec<Edit>>(&args, "edits")?,
            host::arg::<bool>(&args, "preview")?,
        )))
    });
    let builder = builder.command("db_render", |args, _app| {
        host::reply(db_render(
            host::arg::<QueryResult>(&args, "result")?,
            host::arg::<String>(&args, "format")?,
            host::arg::<Option<String>>(&args, "table")?,
            host::arg::<Option<String>>(&args, "dialect")?,
            host::arg::<Option<String>>(&args, "nullText")?,
        ))
    });
    let builder = builder.command("db_export_formats", |_args, _app| host::json(db_export_formats()));
    let builder = builder.command("db_export", |args, app| {
        host::reply(host::block_on(db_export(
            app.state::<DbState>(),
            host::arg::<u32>(&args, "session")?,
            host::arg::<Option<String>>(&args, "sql")?,
            host::arg::<Option<String>>(&args, "schema")?,
            host::arg::<Option<String>>(&args, "table")?,
            host::arg::<String>(&args, "format")?,
            host::arg::<String>(&args, "path")?,
            host::arg::<Option<usize>>(&args, "maxRows")?,
        )))
    });
    let builder = builder.command("db_import", |args, app| {
        host::reply(host::block_on(db_import(
            app.state::<DbState>(),
            host::arg::<u32>(&args, "session")?,
            host::arg::<Option<String>>(&args, "schema")?,
            host::arg::<String>(&args, "table")?,
            host::arg::<String>(&args, "path")?,
            host::arg::<Option<bool>>(&args, "header")?,
            host::arg::<Option<bool>>(&args, "create")?,
            host::arg::<Option<String>>(&args, "delimiter")?,
            host::arg::<Option<bool>>(&args, "emptyAsNull")?,
        )))
    });
    let builder = builder.command("db_complete", |args, app| {
        host::json(db_complete(
            app.state::<DbState>(),
            host::arg::<Option<u32>>(&args, "session")?,
            host::arg::<String>(&args, "sql")?,
            host::arg::<usize>(&args, "offset")?,
            host::arg::<Option<String>>(&args, "dialect")?,
        ))
    });
    let builder = builder.command("db_inspect", |args, app| {
        host::json(db_inspect(
            app.state::<DbState>(),
            host::arg::<Option<u32>>(&args, "session")?,
            host::arg::<String>(&args, "sql")?,
            host::arg::<Option<String>>(&args, "dialect")?,
        ))
    });
    let builder = builder.command("db_format", |args, _app| {
        host::json(db_format(
            host::arg::<String>(&args, "sql")?,
            host::arg::<Option<String>>(&args, "dialect")?,
            host::arg::<Option<bool>>(&args, "upper")?,
            host::arg::<Option<usize>>(&args, "indent")?,
        ))
    });
    let builder = builder.command("db_statement_at", |args, _app| {
        host::json(db_statement_at(
            host::arg::<String>(&args, "sql")?,
            host::arg::<usize>(&args, "offset")?,
            host::arg::<Option<String>>(&args, "dialect")?,
        ))
    });
    let builder = builder.command("db_parameters", |args, _app| {
        host::json(db_parameters(host::arg::<String>(&args, "sql")?, host::arg::<Option<String>>(&args, "dialect")?))
    });
    let builder = builder.command("db_history", |args, _app| {
        host::json(db_history(
            host::arg::<Option<String>>(&args, "sourceId")?,
            host::arg::<Option<String>>(&args, "query")?,
            host::arg::<Option<usize>>(&args, "limit")?,
        ))
    });
    let builder = builder.command("db_history_clear", |_args, _app| host::reply(db_history_clear()));
    let builder = builder.command("db_favorites", |_args, _app| host::json(db_favorites()));
    let builder = builder.command("db_favorite_save", |args, _app| {
        host::reply(db_favorite_save(
            host::arg::<Favorite>(&args, "favorite")?,
            host::arg::<Option<bool>>(&args, "remove")?,
        ))
    });
    let builder = builder.command("db_diff", |args, app| {
        host::reply(host::block_on(db_diff(
            app.state::<DbState>(),
            host::arg::<u32>(&args, "sessionA")?,
            host::arg::<String>(&args, "schemaA")?,
            host::arg::<u32>(&args, "sessionB")?,
            host::arg::<String>(&args, "schemaB")?,
        )))
    });
    let builder = builder.command("db_erd", |args, app| {
        host::reply(host::block_on(db_erd(
            app.state::<DbState>(),
            host::arg::<u32>(&args, "session")?,
            host::arg::<String>(&args, "schema")?,
        )))
    });
    let builder = builder.command("db_search", |args, app| {
        host::reply(host::block_on(db_search(
            app.state::<DbState>(),
            host::arg::<u32>(&args, "session")?,
            host::arg::<String>(&args, "schema")?,
            host::arg::<String>(&args, "text")?,
            host::arg::<Option<usize>>(&args, "perTable")?,
        )))
    });
    let builder = builder.command("db_processes", |args, app| {
        host::reply(host::block_on(db_processes(app.state::<DbState>(), host::arg::<u32>(&args, "session")?)))
    });
    let builder = builder.command("db_kill", |args, app| {
        host::reply(host::block_on(db_kill(
            app.state::<DbState>(),
            host::arg::<u32>(&args, "session")?,
            host::arg::<String>(&args, "id")?,
            host::arg::<Option<bool>>(&args, "terminate")?,
        )))
    });
    let builder = builder.command("db_template", |args, app| {
        host::reply(host::block_on(db_template(
            app.state::<DbState>(),
            host::arg::<u32>(&args, "session")?,
            host::arg::<String>(&args, "schema")?,
            host::arg::<String>(&args, "table")?,
            host::arg::<String>(&args, "kind")?,
        )))
    });
    let builder = builder.command("db_rename", |args, app| {
        host::reply(db_rename(
            app.state::<DbState>(),
            host::arg::<u32>(&args, "session")?,
            host::arg::<String>(&args, "schema")?,
            host::arg::<String>(&args, "table")?,
            host::arg::<Option<String>>(&args, "column")?,
            host::arg::<String>(&args, "newName")?,
        ))
    });
    let builder = builder.command("db_redis_keys", |args, app| {
        host::reply(host::block_on(db_redis_keys(
            app.state::<DbState>(),
            host::arg::<u32>(&args, "session")?,
            host::arg::<Option<String>>(&args, "pattern")?,
            host::arg::<Option<String>>(&args, "cursor")?,
            host::arg::<Option<u32>>(&args, "count")?,
        )))
    });
    let builder = builder.command("db_redis_value", |args, app| {
        host::reply(host::block_on(db_redis_value(
            app.state::<DbState>(),
            host::arg::<u32>(&args, "session")?,
            host::arg::<String>(&args, "key")?,
            host::arg::<Option<usize>>(&args, "limit")?,
        )))
    });
    let builder = builder.command("db_dump", |args, app| {
        host::reply(host::block_on(db_dump(
            app.clone(),
            app.state::<AppState>(),
            host::arg::<String>(&args, "id")?,
            host::arg::<String>(&args, "path")?,
            host::arg::<Option<bool>>(&args, "restore")?,
            host::arg::<Option<String>>(&args, "password")?,
        )))
    });
    let builder = builder.command("db_preview_file", |args, _app| {
        host::reply(host::block_on(db_preview_file(
            host::arg::<String>(&args, "path")?,
            host::arg::<Option<usize>>(&args, "limit")?,
        )))
    });
    let builder = builder.command("db_transfer", |args, app| {
        host::reply(host::block_on(db_transfer(
            app.state::<DbState>(),
            host::arg::<u32>(&args, "source")?,
            host::arg::<String>(&args, "schema")?,
            host::arg::<String>(&args, "table")?,
            host::arg::<u32>(&args, "target")?,
            host::arg::<Option<String>>(&args, "targetSchema")?,
            host::arg::<Option<String>>(&args, "targetTable")?,
            host::arg::<bool>(&args, "create")?,
            host::arg::<Option<usize>>(&args, "maxRows")?,
        )))
    });
    let builder = builder.command("db_compare_data", |args, app| {
        host::reply(host::block_on(db_compare_data(
            app.state::<DbState>(),
            host::arg::<u32>(&args, "source")?,
            host::arg::<String>(&args, "schema")?,
            host::arg::<String>(&args, "table")?,
            host::arg::<u32>(&args, "target")?,
            host::arg::<Option<String>>(&args, "targetSchema")?,
            host::arg::<Option<String>>(&args, "targetTable")?,
            host::arg::<Vec<String>>(&args, "keys")?,
            host::arg::<bool>(&args, "deleteExtra")?,
            host::arg::<Option<usize>>(&args, "maxRows")?,
        )))
    });
    let builder = builder.command("db_import_connections", |args, _app| {
        host::reply(host::block_on(db_import_connections(host::arg::<Option<String>>(&args, "path")?)))
    });
    let builder = builder.command("db_export_sources", |args, app| {
        host::reply(host::block_on(db_export_sources(
            app.state::<AppState>(),
            host::arg::<String>(&args, "path")?,
            host::arg::<String>(&args, "passphrase")?,
            host::arg::<Vec<String>>(&args, "ids")?,
            host::arg::<bool>(&args, "includePasswords")?,
        )))
    });
    let builder = builder.command("db_import_sources", |args, _app| {
        host::reply(host::block_on(db_import_sources(
            host::arg::<String>(&args, "path")?,
            host::arg::<String>(&args, "passphrase")?,
        )))
    });
    let builder = builder.command("mw_services", |_args, _app| host::json(mw_services()));
    let builder = builder.command("mw_save_service", |args, _app| {
        host::reply(host::block_on(mw_save_service(
            host::arg::<String>(&args, "name")?,
            host::arg::<String>(&args, "kind")?,
            host::arg::<String>(&args, "url")?,
            host::arg::<String>(&args, "user")?,
            host::arg::<Option<String>>(&args, "password")?,
            host::arg::<Option<String>>(&args, "vhost")?,
            host::arg::<Option<String>>(&args, "namespace")?,
        )))
    });
    let builder = builder.command("mw_delete_service", |args, _app| {
        host::reply(host::block_on(mw_delete_service(host::arg::<String>(&args, "name")?)))
    });
    let builder = builder.command("mw_call", |args, _app| {
        host::reply(host::block_on(mw_call(
            host::arg::<String>(&args, "name")?,
            host::arg::<String>(&args, "action")?,
            host::arg::<Value>(&args, "args")?,
        )))
    });

    builder.command("db_check_sql", |args, app| {
        host::reply(host::block_on(db_check_sql(
            app.state::<DbState>(),
            host::arg::<Option<u32>>(&args, "session")?,
            host::arg::<String>(&args, "sql")?,
        )))
    })
}

#[cfg(test)]
mod check_tests {
    use super::*;

    #[test]
    fn flags_unknown_tables_only() {
        let cat = Catalog {
            schemas: vec![super::super::Schema {
                name: "main".into(),
                tables: vec![super::super::Table { name: "users".into(), ..Default::default() }],
                ..Default::default()
            }],
        };
        let sql = "WITH recent AS (SELECT * FROM users) SELECT * FROM recent JOIN main.users u ON 1=1 JOIN orderz o ON o.id = u.id";
        let r = unknown_tables(sql, &cat);
        assert_eq!(r.len(), 1, "{r:?}");
        assert_eq!(r[0]["message"], "Unknown table `orderz`");
        assert_eq!(&sql[r[0]["offset"].as_u64().unwrap() as usize..][..6], "orderz");
        assert!(unknown_tables(sql, &Catalog::default()).is_empty());
    }
}
