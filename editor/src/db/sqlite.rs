//! The SQLite driver, on Rustclad: the file is read into a Rustclad database that lives on its own thread, and every
//! change is written back to the SQLite file once its transaction ends.

use super::driver::{Canceller, Driver, Timer};
use super::{
    Catalog, Cell, Column, ColumnInfo, DbResult, ForeignKey, Index, Kind, QueryResult, Schema, Table, Trigger,
};
use rustclad::{Database, Value};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Sender, channel};

struct State {
    db: Database,
    path: Option<PathBuf>,
    read_only: bool,
    dirty: bool,
    backed_up: bool,
}

type Job = Box<dyn FnOnce(&mut State) + Send>;

pub struct Sqlite {
    jobs: Sender<Job>,
}

fn open_state(path: &str, read_only: bool) -> DbResult<State> {
    if path.is_empty() || path == ":memory:" {
        return Ok(State { db: Database::memory(), path: None, read_only, dirty: false, backed_up: false });
    }
    let file = PathBuf::from(path);
    let db = match std::fs::metadata(&file) {
        Ok(m) if m.len() > 0 => Database::import_sqlite(&file)?,
        Ok(_) => Database::memory(),
        Err(_) if read_only => return Err(format!("unable to open database file: {path}")),
        Err(_) => Database::memory(),
    };
    Ok(State { db, path: Some(file), read_only, dirty: false, backed_up: false })
}

fn quote(name: &str) -> String {
    let plain = name.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    let word = matches!(
        name.to_ascii_uppercase().as_str(),
        "ORDER"
            | "GROUP"
            | "TABLE"
            | "INDEX"
            | "SELECT"
            | "FROM"
            | "WHERE"
            | "KEY"
            | "PRIMARY"
            | "REFERENCES"
            | "DEFAULT"
            | "CHECK"
            | "UNIQUE"
            | "CONSTRAINT"
            | "TRIGGER"
            | "VIEW"
            | "LIMIT"
            | "JOIN"
            | "ON"
            | "AS"
            | "IN"
            | "IS"
            | "NOT"
            | "NULL"
            | "AND"
            | "OR"
            | "BY"
            | "TO"
            | "SET"
            | "INTO"
            | "VALUES"
            | "UPDATE"
            | "DELETE"
            | "INSERT"
            | "CREATE"
            | "DROP"
            | "ALTER"
            | "ADD"
            | "COLUMN"
    );
    if plain && !word { name.to_string() } else { format!("\"{}\"", name.replace('"', "\"\"")) }
}

fn is_write(sql: &str) -> bool {
    let up = sql.to_ascii_uppercase();
    up.split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .any(|w| matches!(w, "INSERT" | "UPDATE" | "DELETE" | "CREATE" | "DROP" | "ALTER" | "REPLACE" | "VACUUM"))
}

fn flush(s: &mut State) -> DbResult<()> {
    let Some(path) = s.path.clone() else { return Ok(()) };
    if s.read_only {
        return Ok(());
    }
    if !s.backed_up && path.exists() {
        let mut backup = path.clone().into_os_string();
        backup.push(".bak");
        std::fs::copy(&path, PathBuf::from(backup))
            .map_err(|e| format!("could not back up {}: {e}", path.display()))?;
    }
    s.backed_up = true;
    s.db.export_sqlite(&path)?;
    verify(&path)?;
    s.dirty = false;
    Ok(())
}

fn verify(path: &Path) -> DbResult<()> {
    let image = rustclad::sqlitefile::Image::open(path)?;
    for o in image.objects()? {
        if o.kind == "table" && o.root > 0 {
            image.rows(o.root)?;
        }
    }
    Ok(())
}

fn cell(v: Value) -> Cell {
    match v {
        Value::Null => Cell::Null,
        Value::Int(i) => Cell::Int(i),
        Value::Real(f) => Cell::Float(f),
        Value::Text(t) => Cell::Text(t),
        Value::Blob(b) => Cell::Bytes(b),
    }
}

fn run(s: &mut State, sql: &str, max_rows: usize) -> DbResult<QueryResult> {
    let timer = Timer::start();
    let writes = is_write(sql);
    if writes && s.read_only {
        return Err("attempt to write a readonly database".into());
    }
    let rows = s.db.execute(sql, &[])?;
    if writes {
        s.dirty = true;
    }
    if s.dirty && !s.db.in_transaction() {
        flush(s)?;
    }
    if rows.columns.is_empty() {
        return Ok(QueryResult {
            statement: sql.into(),
            affected: Some(rows.affected),
            elapsed_ms: timer.ms(),
            ..Default::default()
        });
    }
    let columns: Vec<Column> =
        rows.columns.iter().map(|n| Column { name: n.clone(), type_name: String::new() }).collect();
    let mut truncated = false;
    let mut out = Vec::new();
    for r in rows.rows {
        if max_rows > 0 && out.len() >= max_rows {
            truncated = true;
            break;
        }
        out.push(r.into_iter().map(cell).collect());
    }
    Ok(QueryResult {
        statement: sql.into(),
        columns,
        rows: out,
        truncated,
        elapsed_ms: timer.ms(),
        ..Default::default()
    })
}

fn split_top(body: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut depth, mut start) = (0i32, 0usize);
    let mut quote: Option<char> = None;
    for (i, c) in body.char_indices() {
        match quote {
            Some(q) => {
                if c == q {
                    quote = None;
                }
            }
            None => match c {
                '\'' | '"' | '`' => quote = Some(c),
                '(' => depth += 1,
                ')' => depth -= 1,
                ',' if depth == 0 => {
                    out.push(&body[start..i]);
                    start = i + 1;
                }
                _ => {}
            },
        }
    }
    out.push(&body[start..]);
    out
}

fn column_default(body: &str, column: &str) -> Option<String> {
    let def = split_top(body).into_iter().find(|d| {
        let first = d.split_whitespace().next().unwrap_or("");
        first.trim_matches(|c| c == '"' || c == '`' || c == '[' || c == ']').eq_ignore_ascii_case(column)
    })?;
    let up = def.to_ascii_uppercase();
    let at = up.find(" DEFAULT ")? + " DEFAULT ".len();
    let rest = def[at..].trim_start();
    let end = match rest.chars().next()? {
        '(' => {
            let mut depth = 0;
            rest.char_indices().find_map(|(i, c)| {
                match c {
                    '(' => depth += 1,
                    ')' => depth -= 1,
                    _ => {}
                }
                (depth == 0).then_some(i + 1)
            })?
        }
        q @ ('\'' | '"') => rest[1..].find(q).map(|i| i + 2)?,
        _ => rest.find(char::is_whitespace).unwrap_or(rest.len()),
    };
    Some(rest[..end].to_string())
}

fn action(a: &str) -> String {
    let mut out = String::new();
    for (i, c) in a.chars().enumerate() {
        if c.is_uppercase() && i > 0 {
            out.push(' ');
        }
        out.push(c.to_ascii_uppercase());
    }
    out
}

fn catalog(s: &mut State) -> DbResult<Catalog> {
    let mut tables = Vec::new();
    for name in s.db.tables() {
        let t = s.db.table(&name).ok_or("the table vanished")?;
        let columns: Vec<ColumnInfo> = t
            .columns
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let pk_at = t.primary.iter().position(|p| p.eq_ignore_ascii_case(&c.name));
                let rowid = t.rowid == Some(i);
                ColumnInfo {
                    name: c.name.clone(),
                    data_type: c.type_name.clone(),
                    nullable: !c.not_null && pk_at.is_none() && !rowid,
                    default: column_default(&t.body, &c.name),
                    primary_key: pk_at.is_some() || rowid,
                    pk_position: pk_at.map_or(u32::from(rowid), |p| p as u32 + 1),
                    auto_increment: rowid,
                    comment: String::new(),
                }
            })
            .collect();
        let mut auto = 0;
        let mut indexes = Vec::new();
        for ix in s.db.indexes_of(&t.name) {
            let (name, primary) = if ix.auto {
                auto += 1;
                (format!("sqlite_autoindex_{}_{auto}", t.name), ix.columns == t.primary)
            } else {
                (ix.name.clone(), false)
            };
            indexes.push(Index { name, columns: ix.columns.clone(), unique: ix.unique, primary });
        }
        let foreign_keys = t
            .foreign
            .iter()
            .enumerate()
            .map(|(i, f)| ForeignKey {
                name: format!("fk_{}_{i}", t.name),
                columns: f.columns.clone(),
                ref_schema: "main".into(),
                ref_table: f.table.clone(),
                ref_columns: f.targets.clone(),
                on_delete: action(&format!("{:?}", f.on_delete)),
                on_update: "NO ACTION".into(),
            })
            .collect();
        let triggers = s
            .db
            .extras
            .iter()
            .filter(|o| o.kind == "trigger" && o.table.eq_ignore_ascii_case(&t.name))
            .map(|o| {
                let sql = o.sql.clone().unwrap_or_default();
                let up = sql.to_ascii_uppercase();
                let timing =
                    ["BEFORE", "AFTER", "INSTEAD OF"].into_iter().find(|w| up.contains(w)).unwrap_or("").to_string();
                let event = ["INSERT", "UPDATE", "DELETE"]
                    .into_iter()
                    .find(|w| up.contains(&format!(" {w} ")))
                    .unwrap_or("")
                    .to_string();
                Trigger { name: o.name.clone(), timing, event, definition: sql }
            })
            .collect();
        let row_estimate = s.db.execute(&format!("SELECT COUNT(*) FROM {}", quote(&t.name)), &[]).ok().and_then(|r| {
            match r.rows.first().and_then(|x| x.first()) {
                Some(Value::Int(n)) => Some(*n),
                _ => None,
            }
        });
        tables.push(Table {
            name: t.name.clone(),
            kind: "table".into(),
            columns,
            indexes,
            foreign_keys,
            triggers,
            comment: String::new(),
            row_estimate,
            definition: format!("CREATE TABLE {} ({})", quote(&t.name), t.body),
        });
    }
    for o in s.db.extras.iter().filter(|o| o.kind == "view") {
        tables.push(Table {
            name: o.name.clone(),
            kind: "view".into(),
            columns: Vec::new(),
            indexes: Vec::new(),
            foreign_keys: Vec::new(),
            triggers: Vec::new(),
            comment: String::new(),
            row_estimate: None,
            definition: o.sql.clone().unwrap_or_default(),
        });
    }
    tables.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(Catalog { schemas: vec![Schema { name: "main".into(), tables, routines: Vec::new(), sequences: Vec::new() }] })
}

fn ddl(s: &mut State, name: &str) -> DbResult<String> {
    let mut out = Vec::new();
    if let Some(t) = s.db.table(name) {
        out.push(format!("CREATE TABLE {} ({});", quote(&t.name), t.body));
        for ix in s.db.indexes_of(&t.name).into_iter().filter(|i| !i.auto) {
            let cols: Vec<String> = ix.columns.iter().map(|c| quote(c)).collect();
            out.push(format!(
                "CREATE {}INDEX {} ON {} ({});",
                if ix.unique { "UNIQUE " } else { "" },
                quote(&ix.name),
                quote(&t.name),
                cols.join(", ")
            ));
        }
        for o in s.db.extras.iter().filter(|o| o.kind == "trigger" && o.table.eq_ignore_ascii_case(&t.name)) {
            out.push(format!("{};", o.sql.clone().unwrap_or_default()));
        }
    } else if let Some(o) = s.db.extras.iter().find(|o| o.name.eq_ignore_ascii_case(name)) {
        out.push(format!("{};", o.sql.clone().unwrap_or_default()));
    }
    if out.is_empty() {
        return Err(format!("no object named {name}"));
    }
    Ok(out.join("\n\n"))
}

impl Sqlite {
    pub fn open(path: &str, read_only: bool) -> DbResult<Sqlite> {
        let (jobs, queue) = channel::<Job>();
        let (ready_tx, ready_rx) = channel::<DbResult<()>>();
        let path = path.to_string();
        std::thread::Builder::new()
            .name("sqlite".into())
            .spawn(move || match open_state(&path, read_only) {
                Ok(mut state) => {
                    let _ = ready_tx.send(Ok(()));
                    while let Ok(job) = queue.recv() {
                        job(&mut state);
                    }
                }
                Err(e) => {
                    let _ = ready_tx.send(Err(e));
                }
            })
            .map_err(|e| e.to_string())?;
        ready_rx.recv().map_err(|_| "the database thread stopped".to_string())??;
        Ok(Sqlite { jobs })
    }

    fn call<R: Send + 'static>(&self, f: impl FnOnce(&mut State) -> R + Send + 'static) -> DbResult<R> {
        let (tx, rx) = channel();
        self.jobs
            .send(Box::new(move |s| {
                let _ = tx.send(f(s));
            }))
            .map_err(|_| "the database thread stopped".to_string())?;
        rx.recv().map_err(|_| "the database thread stopped".to_string())
    }
}

impl Driver for Sqlite {
    fn kind(&self) -> Kind {
        Kind::Sqlite
    }

    fn as_any(&mut self) -> &mut dyn std::any::Any {
        self
    }

    fn server_version(&mut self) -> DbResult<String> {
        Ok("Rustclad, SQLite file format 3".into())
    }

    fn execute(&mut self, sql: &str, max_rows: usize) -> DbResult<QueryResult> {
        let sql = sql.to_string();
        self.call(move |s| run(s, &sql, max_rows))?
    }

    fn schemas(&mut self) -> DbResult<Vec<String>> {
        Ok(vec!["main".into()])
    }

    fn current_schema(&mut self) -> DbResult<String> {
        Ok("main".into())
    }

    fn catalog(&mut self, _schema: &str) -> DbResult<Catalog> {
        self.call(catalog)?
    }

    fn ddl(&mut self, _schema: &str, name: &str, _kind: &str) -> DbResult<String> {
        let name = name.to_string();
        self.call(move |s| ddl(s, &name))?
    }

    fn explain(&mut self, sql: &str, _analyze: bool) -> DbResult<QueryResult> {
        let mut r = self.execute(&format!("EXPLAIN {sql}"), 0)?;
        r.statement = sql.into();
        Ok(r)
    }

    fn canceller(&self) -> Option<Canceller> {
        None
    }

    fn set_read_only(&mut self) -> DbResult<()> {
        self.call(|s| s.read_only = true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn executes_and_introspects() {
        let mut db = Sqlite::open(":memory:", false).unwrap();
        db.execute("CREATE TABLE author (id INTEGER PRIMARY KEY, name TEXT NOT NULL)", 0).unwrap();
        db.execute("CREATE TABLE book (id INTEGER PRIMARY KEY, author_id INTEGER REFERENCES author(id) ON DELETE CASCADE, title TEXT, price REAL, cover BLOB)", 0).unwrap();
        db.execute("CREATE INDEX book_title ON book(title)", 0).unwrap();
        let r = db.execute("INSERT INTO author (name) VALUES ('Ann'), ('Bo')", 0).unwrap();
        assert_eq!(r.affected, Some(2));
        db.execute("INSERT INTO book VALUES (1, 1, 'A', 9.5, x'00ff')", 0).unwrap();
        let r = db.execute("SELECT * FROM book", 0).unwrap();
        assert_eq!(r.columns.len(), 5);
        assert_eq!(r.rows[0][3], Cell::Float(9.5));
        assert_eq!(r.rows[0][4], Cell::Bytes(vec![0, 255]));
        let r = db.execute("SELECT * FROM author", 1).unwrap();
        assert!(r.truncated && r.rows.len() == 1);
        let cat = db.catalog("main").unwrap();
        let book = cat.schemas[0].tables.iter().find(|t| t.name == "book").unwrap();
        assert_eq!(book.primary_key(), vec!["id"]);
        assert_eq!(book.foreign_keys[0].ref_table, "author");
        assert_eq!(book.foreign_keys[0].on_delete, "CASCADE");
        assert!(book.indexes.iter().any(|i| i.name == "book_title" && i.columns == vec!["title"]));
        assert_eq!(book.row_estimate, Some(1));
        assert!(db.ddl("main", "book", "table").unwrap().contains("CREATE INDEX book_title"));
        assert!(!db.explain("SELECT * FROM book WHERE title = 'A'", false).unwrap().rows.is_empty());
    }
}
