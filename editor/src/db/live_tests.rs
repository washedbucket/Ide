//! Tests against real Postgres, MySQL and Redis servers, run only when their addresses are given in the environment.

use super::session::{ExecOptions, Session, run_script};
use super::source::DataSource;
use super::{Cell, Dialect, Kind, complete, data, diff, export, inspect};
use std::sync::Arc;

fn env_source(var: &str, kind: Kind) -> Option<(DataSource, String)> {
    let v = std::env::var(var).ok()?;
    let p: Vec<&str> = v.split(':').collect();
    let s = DataSource {
        kind,
        host: p[0].into(),
        port: p[1].parse().ok()?,
        user: p[2].into(),
        database: p.get(4).unwrap_or(&"").to_string(),
        ssl: "disable".into(),
        ..Default::default()
    };
    Some((s, p[3].into()))
}

fn run(s: &Session, sql: &str) -> super::session::ScriptResult {
    let src = s.source.clone();
    let sql = sql.to_string();
    let r = s
        .call(move |d, t| run_script(d, t, &src, &sql, &ExecOptions { max_rows: 1000, ..Default::default() }))
        .unwrap();
    assert!(r.errors.is_empty(), "{:?}", r.errors);
    r
}

fn exercise(s: Arc<Session>, schema: &str, other_schema: &str) {
    let d = s.dialect;
    let q = |n: &str| d.qualified(Some(schema), n);
    let auto = if d == Dialect::Postgres { "SERIAL" } else { "INT AUTO_INCREMENT" };
    run(&s, &format!("DROP TABLE IF EXISTS {}; DROP TABLE IF EXISTS {}", q("book"), q("author")));
    run(&s, &format!(
        "CREATE TABLE {} (id {auto} PRIMARY KEY, name VARCHAR(100) NOT NULL, born DATE, rating DOUBLE PRECISION, active BOOLEAN DEFAULT TRUE);
         CREATE TABLE {} (id {auto} PRIMARY KEY, author_id INT REFERENCES {}(id) ON DELETE CASCADE, title VARCHAR(200), price DECIMAL(8,2));
         CREATE INDEX book_title_idx ON {} (title);
         INSERT INTO {} (name, born, rating) VALUES ('Ann', '1970-01-02', 4.5), ('Bo', NULL, 3.0);
         INSERT INTO {} (author_id, title, price) VALUES (1, 'First', 9.99), (1, 'Second', 19.50), (2, 'Third', 5.00);",
        q("author"), q("book"), q("author"), q("book"), q("author"), q("book")
    ));
    let r = run(&s, &format!("SELECT id, name, born, rating, active FROM {} ORDER BY id", q("author")));
    let rows = &r.results[0].rows;
    assert_eq!(rows[0][0], Cell::Int(1));
    assert_eq!(rows[0][1], Cell::Text("Ann".into()));
    assert_eq!(rows[0][2], Cell::Text("1970-01-02".into()));
    assert_eq!(rows[0][3], Cell::Float(4.5));
    assert!(matches!(rows[0][4], Cell::Bool(true) | Cell::Int(1)));
    assert_eq!(rows[1][2], Cell::Null);

    let cat = s.catalog(schema, true).unwrap();
    let book = complete::find_table(&cat, Some(schema), "book").unwrap();
    assert_eq!(book.primary_key(), vec!["id"]);
    assert_eq!(book.foreign_keys[0].ref_table, "author");
    assert_eq!(book.foreign_keys[0].on_delete, "CASCADE");
    assert!(book.indexes.iter().any(|i| i.name == "book_title_idx"));
    assert!(book.columns.iter().any(|c| c.name == "id" && c.auto_increment));

    let (sch, name) = (schema.to_string(), "book".to_string());
    let ddl = s.call(move |dr, _| dr.ddl(&sch, &name, "table")).unwrap().unwrap();
    assert!(ddl.contains("CREATE TABLE") && ddl.to_lowercase().contains("book_title_idx"), "{ddl}");

    let sql = format!("SELECT * FROM {} WHERE price > 6", q("book"));
    let plan = s.call(move |dr, _| dr.explain(&sql, false)).unwrap().unwrap();
    assert!(!plan.rows.is_empty());

    let page = data::page_query(d, schema, "book", "price > 1", "id desc", 2, 1).unwrap();
    let r = s.call(move |dr, _| dr.execute(&page, 0)).unwrap().unwrap();
    assert_eq!(r.rows.len(), 2);

    let mut key = std::collections::BTreeMap::new();
    key.insert("id".to_string(), Cell::Int(2));
    let mut set = std::collections::BTreeMap::new();
    set.insert("title".to_string(), Cell::Text("It's second".into()));
    let plan = data::plan_edits(book, schema, &[data::Edit::Update { key, set }], d).unwrap();
    let stmt = plan.statements[0].clone();
    let r = s.call(move |dr, _| dr.execute(&stmt, 0)).unwrap().unwrap();
    assert_eq!(r.affected, Some(1));
    let r = run(&s, &format!("SELECT title FROM {} WHERE id = 2", q("book")));
    assert_eq!(r.results[0].rows[0][0], Cell::Text("It's second".into()));

    let r = run(&s, &format!("SELECT * FROM {} ORDER BY id", q("book")));
    let csv = export::render(&r.results[0], "csv", "", d, "").unwrap();
    assert!(csv.contains("It's second"));
    let sql_dump = export::render(&r.results[0], "sql", &format!("{schema}.book"), d, "").unwrap();
    run(&s, &format!("DELETE FROM {}", q("book")));
    run(&s, &sql_dump);
    let r = run(&s, &format!("SELECT COUNT(*) FROM {}", q("book")));
    assert_eq!(r.results[0].rows[0][0].as_text(), "3");

    let rows = export::parse_csv("title,price\nImported,1.25\n", ',');
    let (stmts, n) = export::import_statements(&rows, &format!("{schema}.book"), true, false, d, true).unwrap();
    assert_eq!(n, 1);
    run(&s, &stmts.join(";\n"));

    let search = data::search_queries(book, schema, "import", d, 5).unwrap();
    let r = s.call(move |dr, _| dr.execute(&search, 0)).unwrap().unwrap();
    assert_eq!(r.rows.len(), 1);

    let bad = inspect::inspect(&format!("delete from {}", q("book")), d, Some(&cat));
    assert!(bad.iter().any(|p| p.code == "no-where"));

    let procs = s.call(|dr, _| dr.processes()).unwrap().unwrap();
    assert!(!procs.rows.is_empty());

    run(
        &s,
        &format!(
            "DROP TABLE IF EXISTS {}; CREATE TABLE {} (id INT PRIMARY KEY, note TEXT)",
            d.qualified(Some(other_schema), "book"),
            d.qualified(Some(other_schema), "book")
        ),
    );
    let a = s.catalog(other_schema, true).unwrap().schemas.remove(0);
    let mut b = s.catalog(schema, true).unwrap().schemas.remove(0);
    b.name = a.name.clone();
    b.tables.retain(|t| t.name == "book");
    let mut bt = b.tables[0].clone();
    bt.foreign_keys.clear();
    b.tables = vec![bt];
    let script = diff::diff_schemas(&a, &b, d);
    assert!(script.iter().any(|x| x.contains("ADD COLUMN")), "{script:?}");
    let src = s.source.clone();
    let joined = script.join("\n");
    let r = s.call(move |dr, t| run_script(dr, t, &src, &joined, &ExecOptions::default())).unwrap();
    assert!(r.errors.is_empty(), "{:?}\n{script:?}", r.errors);
    let after = s.catalog(other_schema, true).unwrap().schemas.remove(0);
    assert!(diff::diff_schemas(&after, &b, d).iter().all(|x| !x.contains("ADD COLUMN")));

    let canceller = s.clone();
    let sleeper = if d == Dialect::Postgres { "SELECT pg_sleep(20)" } else { "SELECT SLEEP(20)" };
    let t0 = std::time::Instant::now();
    let h = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(500));
        canceller.cancel().unwrap();
    });
    let src = s.source.clone();
    let _ = s.call(move |dr, t| run_script(dr, t, &src, sleeper, &ExecOptions::default())).unwrap();
    h.join().unwrap();
    assert!(t0.elapsed().as_secs() < 10, "cancel did not stop the query");
    run(&s, "SELECT 1");
}

#[test]
fn live_postgres() {
    let Some((src, pw)) = env_source("CASCADE_IDE_TEST_PG", Kind::Postgres) else { return };
    let s = Arc::new(Session::open(1, src, Some(pw)).unwrap());
    assert!(s.version.contains("PostgreSQL"));
    run(&s, "CREATE SCHEMA IF NOT EXISTS other");
    let r = run(&s, "DO $$ BEGIN RAISE NOTICE 'hello %', 42; END $$;");
    assert!(r.results[0].notices.iter().any(|n| n.contains("hello 42")), "{:?}", r.results[0].notices);
    exercise(s, "public", "other");
}

#[test]
fn live_mysql() {
    let Some((src, pw)) = env_source("CASCADE_IDE_TEST_MYSQL", Kind::Mysql) else { return };
    let s = Arc::new(Session::open(2, src, Some(pw)).unwrap());
    run(&s, "CREATE DATABASE IF NOT EXISTS other");
    let db = s.source.database.clone();
    exercise(s, &db, "other");
}

#[test]
fn live_redis() {
    let Some((src, pw)) = env_source("CASCADE_IDE_TEST_REDIS", Kind::Redis) else { return };
    let s = Session::open(3, src, Some(pw)).unwrap();
    assert!(s.version.starts_with("Redis"));
    run(
        &s,
        "SET \"user:1\" 'Ann Smith'\nHSET user:2 name Bo age 30\nRPUSH queue a b c\nZADD scores 10 x 20 y\nEXPIRE user:1 600",
    );
    let r = run(&s, "GET user:1");
    assert_eq!(r.results[0].rows[0][1], Cell::Text("Ann Smith".into()));
    let page = s
        .call(|d, _| d.as_any().downcast_mut::<super::redis::Redis>().unwrap().keys("user:*", "0", 100))
        .unwrap()
        .unwrap();
    assert_eq!(page.keys.len(), 2);
    assert!(page.keys.iter().any(|k| k.key == "user:1" && k.ttl > 0 && k.kind == "string"));
    let v =
        s.call(|d, _| d.as_any().downcast_mut::<super::redis::Redis>().unwrap().value("user:2", 100)).unwrap().unwrap();
    assert_eq!(v.columns.len(), 2);
    assert!(v.rows.iter().any(|r| r[0] == Cell::Text("age".into()) && r[1] == Cell::Text("30".into())));
    let z =
        s.call(|d, _| d.as_any().downcast_mut::<super::redis::Redis>().unwrap().value("scores", 100)).unwrap().unwrap();
    assert_eq!(z.rows[1], vec![Cell::Text("y".into()), Cell::Text("20".into())]);
    let mut ro = s.source.clone();
    ro.read_only = true;
    let ro2 = Session::open(
        4,
        ro,
        Some(std::env::var("CASCADE_IDE_TEST_REDIS").unwrap().split(':').nth(3).unwrap().to_string()),
    )
    .unwrap();
    let src = ro2.source.clone();
    let r = ro2.call(move |d, t| run_script(d, t, &src, "DEL user:1", &ExecOptions::default())).unwrap();
    assert!(r.errors[0].message.contains("read-only"));
    run(&s, "DEL user:1 user:2 queue scores");
}
