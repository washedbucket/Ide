//! A database session: connecting (through an SSH tunnel when configured), running scripts statement by statement,
//! transactions, and reconnecting after the connection drops.

use super::driver::{Canceller, Driver};
use super::source::DataSource;
use super::tunnel::Tunnel;
use super::{Catalog, Cell, DbResult, Dialect, Kind, QueryResult, split};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};

type Job = Box<dyn FnOnce(&mut dyn Driver, &mut Tx) + Send>;

#[derive(Clone, Debug, Default, Serialize)]
pub struct Tx {
    pub auto_commit: bool,
    pub in_transaction: bool,
}

pub struct Session {
    pub id: u32,
    pub source: DataSource,
    pub dialect: Dialect,
    pub version: String,
    jobs: Sender<Job>,
    cancel: Option<Canceller>,
    pub catalogs: Mutex<HashMap<String, Catalog>>,
    pub tx: Arc<Mutex<Tx>>,
    _tunnel: Option<Tunnel>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct ExecOptions {
    pub max_rows: usize,
    pub params: HashMap<String, Cell>,
    pub confirmed: bool,
    pub continue_on_error: bool,
    pub no_auto_limit: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct ExecError {
    pub index: usize,
    pub line: usize,
    pub statement: String,
    pub message: String,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct ScriptResult {
    pub results: Vec<QueryResult>,
    pub errors: Vec<ExecError>,
    pub in_transaction: bool,
    pub needs_confirmation: Option<String>,
    pub elapsed_ms: u64,
}

pub fn connect_driver(source: &DataSource, password: Option<&str>, host: &str, port: u16) -> DbResult<Box<dyn Driver>> {
    let _ = (password, host, port);
    match source.kind {
        #[cfg(feature = "sqlite")]
        Kind::Sqlite => Ok(Box::new(super::sqlite::Sqlite::open(&source.file, source.read_only)?)),
        #[cfg(feature = "postgres")]
        Kind::Postgres => Ok(Box::new(super::postgres::Postgres::connect(&super::postgres::Params {
            host,
            port,
            user: &source.user,
            password,
            database: &source.database,
            ssl: if source.ssh.is_some() && source.ssl == "prefer" { "disable" } else { &source.ssl },
        })?)),
        #[cfg(feature = "mysql")]
        Kind::Mysql => Ok(Box::new(super::mysql::Mysql::connect(&super::mysql::Params {
            host,
            port,
            user: &source.user,
            password,
            database: &source.database,
            ssl: &source.ssl,
        })?)),
        Kind::Redis => {
            Ok(Box::new(super::redis::Redis::connect(host, port, &source.user, password, &source.database)?))
        }
        Kind::Clickhouse => Ok(Box::new(super::extra::ClickHouse::connect(
            host,
            port,
            matches!(source.ssl.as_str(), "require" | "verify-full" | "verify-ca"),
            &source.user,
            password,
            &source.database,
        )?)),
        Kind::Elastic => Ok(Box::new(super::extra::Elastic::connect(
            host,
            port,
            matches!(source.ssl.as_str(), "require" | "verify-full" | "verify-ca"),
            &source.user,
            password,
        )?)),
        Kind::Duckdb => Ok(Box::new(super::extra::DuckDb::open(&source.file, source.read_only)?)),
        Kind::Mongo => Ok(Box::new(super::extra::Mongo::connect(
            host,
            port,
            &source.user,
            password,
            &source.database,
            source.options.get("params").map(String::as_str).unwrap_or(""),
        )?)),
        #[allow(unreachable_patterns)]
        other => Err(format!("{other:?} support is not compiled into this build of Cascade IDE")),
    }
}

pub fn open_driver(source: &DataSource, password: Option<&str>) -> DbResult<(Box<dyn Driver>, Option<Tunnel>)> {
    let (tunnel, host, port) = match (&source.ssh, source.kind) {
        (Some(ssh), k) if !k.file_based() => {
            let t = Tunnel::open(ssh, &source.host, source.port())?;
            let p = t.port;
            (Some(t), "127.0.0.1".to_string(), p)
        }
        _ => (None, source.host.clone(), source.port()),
    };
    let mut driver = connect_driver(source, password, &host, port)?;
    if source.read_only {
        driver.set_read_only()?;
    }
    if !source.init_sql.trim().is_empty() {
        for st in split::split(&source.init_sql, source.kind.dialect()) {
            driver.execute(&st.text, 0).map_err(|e| format!("startup SQL failed: {e}"))?;
        }
    }
    Ok((driver, tunnel))
}

pub fn connection_lost(e: &str) -> bool {
    let l = e.to_ascii_lowercase();
    [
        "broken pipe",
        "connection reset",
        "connection refused",
        "connection closed",
        "connection was closed",
        "server has gone away",
        "lost connection",
        "unexpected eof",
        "terminating connection",
        "not connected",
        "connection aborted",
    ]
    .iter()
    .any(|k| l.contains(k))
}

struct Reconnect {
    inner: Box<dyn Driver>,
    source: DataSource,
    password: Option<String>,
    _tunnel: Option<Tunnel>,
    in_tx: bool,
}

impl Reconnect {
    fn reopen(&mut self) -> DbResult<()> {
        let (d, t) = open_driver(&self.source, self.password.as_deref())?;
        self.inner = d;
        self._tunnel = t;
        Ok(())
    }

    fn retry<T>(&mut self, retryable: bool, f: impl Fn(&mut dyn Driver) -> DbResult<T>) -> DbResult<T> {
        match f(self.inner.as_mut()) {
            Err(e) if connection_lost(&e) && !self.in_tx => {
                self.reopen().map_err(|re| format!("{e}; reconnecting failed: {re}"))?;
                if retryable {
                    f(self.inner.as_mut())
                } else {
                    Err(format!("{e} — the connection was re-established; run the statement again"))
                }
            }
            other => other,
        }
    }
}

impl Driver for Reconnect {
    fn kind(&self) -> Kind {
        self.inner.kind()
    }
    fn as_any(&mut self) -> &mut dyn std::any::Any {
        self.inner.as_any()
    }
    fn server_version(&mut self) -> DbResult<String> {
        self.retry(true, |d| d.server_version())
    }
    fn execute(&mut self, sql: &str, max_rows: usize) -> DbResult<QueryResult> {
        let ro = self.source.kind.is_sql() && super::is_read_only_statement(sql);
        self.retry(ro, |d| d.execute(sql, max_rows))
    }
    fn schemas(&mut self) -> DbResult<Vec<String>> {
        self.retry(true, |d| d.schemas())
    }
    fn current_schema(&mut self) -> DbResult<String> {
        self.retry(true, |d| d.current_schema())
    }
    fn catalog(&mut self, schema: &str) -> DbResult<Catalog> {
        self.retry(true, |d| d.catalog(schema))
    }
    fn ddl(&mut self, schema: &str, name: &str, kind: &str) -> DbResult<String> {
        self.retry(true, |d| d.ddl(schema, name, kind))
    }
    fn explain(&mut self, sql: &str, analyze: bool) -> DbResult<QueryResult> {
        self.retry(!analyze, |d| d.explain(sql, analyze))
    }
    fn canceller(&self) -> Option<Canceller> {
        self.inner.canceller()
    }
    fn set_read_only(&mut self) -> DbResult<()> {
        self.inner.set_read_only()
    }
    fn begin(&mut self) -> DbResult<()> {
        self.retry(true, |d| d.begin())?;
        self.in_tx = true;
        Ok(())
    }
    fn commit(&mut self) -> DbResult<()> {
        self.in_tx = false;
        self.inner.commit()
    }
    fn rollback(&mut self) -> DbResult<()> {
        self.in_tx = false;
        self.inner.rollback()
    }
    fn processes(&mut self) -> DbResult<QueryResult> {
        self.retry(true, |d| d.processes())
    }
    fn kill(&mut self, id: &str, terminate: bool) -> DbResult<()> {
        self.inner.kill(id, terminate)
    }
}

impl Session {
    pub fn open(id: u32, source: DataSource, password: Option<String>) -> DbResult<Session> {
        let pw = source.resolve_password(password);
        let (inner, tunnel) = open_driver(&source, pw.as_deref())?;
        let mut driver: Box<dyn Driver> =
            Box::new(Reconnect { inner, source: source.clone(), password: pw, _tunnel: tunnel, in_tx: false });
        let tunnel: Option<Tunnel> = None;
        let version = driver.server_version().unwrap_or_default();
        let cancel = driver.canceller();
        let tx = Arc::new(Mutex::new(Tx { auto_commit: source.auto_commit, in_transaction: false }));
        let (jobs, rx) = channel::<Job>();
        let worker_tx = tx.clone();
        std::thread::Builder::new()
            .name(format!("cascade-ide-db-{id}"))
            .spawn(move || {
                for job in rx {
                    let mut t = worker_tx.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
                    let result =
                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| job(driver.as_mut(), &mut t)));
                    if result.is_err() {
                        eprintln!("cascade-ide: database worker recovered from a panic");
                    }
                }
                let t = worker_tx.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
                if t.in_transaction {
                    let _ = driver.rollback();
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Session {
            id,
            dialect: source.kind.dialect(),
            source,
            version,
            jobs,
            cancel,
            catalogs: Mutex::new(HashMap::new()),
            tx,
            _tunnel: tunnel,
        })
    }

    pub fn call<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut dyn Driver, &mut Tx) -> T + Send + 'static,
    ) -> DbResult<T> {
        let (reply, wait) = channel();
        let shared = self.tx.clone();
        self.jobs
            .send(Box::new(move |d, t| {
                let r = f(d, t);
                *shared.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = t.clone();
                let _ = reply.send(r);
            }))
            .map_err(|_| "the connection is closed".to_string())?;
        wait.recv().map_err(|_| "the database worker stopped unexpectedly".to_string())
    }

    pub fn cancel(&self) -> DbResult<()> {
        match &self.cancel {
            Some(c) => c(),
            None => Err("this database cannot cancel running statements".into()),
        }
    }

    pub fn catalog(&self, schema: &str, refresh: bool) -> DbResult<Catalog> {
        if !refresh && let Some(c) = self.catalogs.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(schema)
        {
            return Ok(c.clone());
        }
        let s = schema.to_string();
        let cat = self.call(move |d, _| d.catalog(&s))??;
        self.catalogs.lock().unwrap_or_else(std::sync::PoisonError::into_inner).insert(schema.to_string(), cat.clone());
        Ok(cat)
    }

    pub fn cached_catalog(&self) -> Catalog {
        let map = self.catalogs.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        Catalog { schemas: map.values().flat_map(|c| c.schemas.iter().cloned()).collect() }
    }

    pub fn invalidate(&self) {
        self.catalogs.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clear();
    }
}

pub fn is_tx_control(sql: &str) -> Option<bool> {
    let first = split::first_keyword(sql);
    let second = split::skip_noise(sql).split_whitespace().nth(1).unwrap_or("").to_ascii_uppercase();
    match first.as_str() {
        "BEGIN" => Some(true),
        "START" if second.starts_with("TRANSACTION") => Some(true),
        "COMMIT" | "ROLLBACK" | "END" | "ABORT" => Some(false),
        "MULTI" => Some(true),
        "EXEC" | "DISCARD" => Some(false),
        _ => None,
    }
}

pub fn run_script(d: &mut dyn Driver, tx: &mut Tx, source: &DataSource, sql: &str, opts: &ExecOptions) -> ScriptResult {
    let started = std::time::Instant::now();
    let dialect = source.kind.dialect();
    let whole = source.kind == Kind::Mongo
        || source.kind == Kind::Elastic
            && matches!(
                sql.split_whitespace().next().map(str::to_ascii_uppercase).as_deref(),
                Some("GET" | "POST" | "PUT" | "DELETE" | "HEAD")
            );
    let stmts: Vec<split::Statement> = if whole {
        vec![split::Statement { text: sql.trim().to_string(), start: 0, end: sql.len(), line: 1 }]
    } else if source.kind == Kind::Redis {
        sql.lines()
            .enumerate()
            .filter(|(_, l)| !l.trim().is_empty() && !l.trim_start().starts_with('#'))
            .map(|(i, l)| split::Statement { text: l.trim().to_string(), start: 0, end: 0, line: i + 1 })
            .collect()
    } else {
        split::split(sql, dialect)
    };
    let mut out = ScriptResult::default();
    if source.kind.is_sql() && !whole {
        if source.read_only
            && let Some(s) = stmts.iter().find(|s| !super::is_read_only_statement(&s.text))
        {
            out.errors.push(ExecError {
                index: 0,
                line: s.line,
                statement: s.text.clone(),
                message: "This data source is read-only; the statement would modify data".into(),
            });
            out.in_transaction = tx.in_transaction;
            return out;
        }
        if source.production && !opts.confirmed {
            let reasons: Vec<String> =
                stmts.iter().filter_map(|s| super::inspect::is_destructive(&s.text, dialect)).collect();
            if !reasons.is_empty() {
                out.needs_confirmation =
                    Some(format!("{} is marked as production. {}. Run anyway?", source.label(), reasons.join("; ")));
                out.in_transaction = tx.in_transaction;
                return out;
            }
        }
    }
    for (i, s) in stmts.iter().enumerate() {
        let mut text = s.text.clone();
        if source.kind.is_sql() && !whole && !split::parameters(&text, dialect).is_empty() {
            match split::bind(&text, dialect, &opts.params) {
                Ok(t) => text = t,
                Err(e) => {
                    out.errors.push(ExecError { index: i, line: s.line, statement: s.text.clone(), message: e });
                    break;
                }
            }
        }
        let control = is_tx_control(&text);
        if !tx.auto_commit && !tx.in_transaction && control.is_none() && source.kind.is_sql() && !whole {
            if let Err(e) = d.begin() {
                out.errors.push(ExecError {
                    index: i,
                    line: s.line,
                    statement: s.text.clone(),
                    message: format!("could not start a transaction: {e}"),
                });
                break;
            }
            tx.in_transaction = true;
        }
        let run = if whole || !source.kind.is_sql() || opts.no_auto_limit || opts.max_rows == 0 {
            None
        } else {
            super::add_limit(&text, dialect, opts.max_rows)
        };
        match d.execute(run.as_deref().unwrap_or(&text), opts.max_rows) {
            Ok(mut r) => {
                r.statement = s.text.clone();
                if let Some(c) = control {
                    tx.in_transaction = c;
                }
                out.results.push(r);
            }
            Err(e) => {
                out.errors.push(ExecError { index: i, line: s.line, statement: s.text.clone(), message: e });
                if !opts.continue_on_error {
                    break;
                }
            }
        }
    }
    out.in_transaction = tx.in_transaction;
    out.elapsed_ms = started.elapsed().as_millis() as u64;
    out
}

#[cfg(all(test, feature = "sqlite"))]
mod tests {
    use super::*;

    fn sqlite_source() -> DataSource {
        DataSource { kind: Kind::Sqlite, file: ":memory:".into(), ..Default::default() }
    }

    #[test]
    fn scripts_limits_params_transactions_and_safety() {
        let s = Session::open(1, sqlite_source(), None).unwrap();
        let src = s.source.clone();
        let r = s
            .call(move |d, t| {
                run_script(d, t, &src, "create table t(id integer primary key, v text); insert into t(v) values ('a'),('b'),('c'); select * from t order by id;", &ExecOptions { max_rows: 2, ..Default::default() })
            })
            .unwrap();
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert_eq!(r.results.len(), 3);
        assert_eq!(r.results[1].affected, Some(3));
        assert!(r.results[2].truncated && r.results[2].rows.len() == 2);
        let src = s.source.clone();
        let r = s
            .call(move |d, t| {
                let mut o = ExecOptions { max_rows: 10, ..Default::default() };
                o.params.insert("name".into(), Cell::Text("b".into()));
                run_script(d, t, &src, "select id from t where v = :name", &o)
            })
            .unwrap();
        assert_eq!(r.results[0].rows[0][0], Cell::Int(2));
        let src = s.source.clone();
        let r = s
            .call(move |d, t| run_script(d, t, &src, "select 1; select * from nope; select 2", &ExecOptions::default()))
            .unwrap();
        assert_eq!(r.results.len(), 1);
        assert_eq!(r.errors[0].index, 1);
        s.tx.lock().unwrap().auto_commit = false;
        let src = s.source.clone();
        let r = s.call(move |d, t| run_script(d, t, &src, "delete from t", &ExecOptions::default())).unwrap();
        assert!(r.in_transaction);
        let src = s.source.clone();
        let r = s
            .call(move |d, t| run_script(d, t, &src, "rollback; select count(*) from t", &ExecOptions::default()))
            .unwrap();
        assert!(r.in_transaction);
        assert_eq!(r.results[1].rows[0][0], Cell::Int(3));
        let mut prod = sqlite_source();
        prod.production = true;
        let r = s.call(move |d, t| run_script(d, t, &prod, "drop table t", &ExecOptions::default())).unwrap();
        assert!(r.needs_confirmation.is_some());
        let mut ro = sqlite_source();
        ro.read_only = true;
        let r = s
            .call(move |d, t| run_script(d, t, &ro, "insert into t(v) values ('x')", &ExecOptions::default()))
            .unwrap();
        assert!(r.errors[0].message.contains("read-only"));
    }
}
