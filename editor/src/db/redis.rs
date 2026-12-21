//! The Redis driver: commands parsed from text, replies read from the wire, and key listings page by page.

use super::driver::{Canceller, Driver, Timer};
use super::{Catalog, Cell, Column, DbResult, Kind, QueryResult, Schema, Table};
use serde::Serialize;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::time::Duration;

#[derive(Clone, Debug, PartialEq)]
pub enum Reply {
    Simple(String),
    Error(String),
    Int(i64),
    Bulk(Option<Vec<u8>>),
    Array(Option<Vec<Reply>>),
}

impl Reply {
    pub fn text(&self) -> String {
        match self {
            Reply::Simple(s) | Reply::Error(s) => s.clone(),
            Reply::Int(i) => i.to_string(),
            Reply::Bulk(Some(b)) => String::from_utf8_lossy(b).into_owned(),
            Reply::Bulk(None) | Reply::Array(None) => "(nil)".into(),
            Reply::Array(Some(items)) => items.iter().map(Reply::text).collect::<Vec<_>>().join("\n"),
        }
    }

    fn cell(&self) -> Cell {
        match self {
            Reply::Int(i) => Cell::Int(*i),
            Reply::Bulk(None) | Reply::Array(None) => Cell::Null,
            Reply::Bulk(Some(b)) => match String::from_utf8(b.clone()) {
                Ok(s) => Cell::Text(s),
                Err(_) => Cell::Bytes(b.clone()),
            },
            other => Cell::Text(other.text()),
        }
    }
}

pub struct Redis {
    reader: BufReader<TcpStream>,
    writer: TcpStream,
    db: u32,
    read_only: bool,
}

pub fn parse_command(line: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut has = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some('"'), '\\') => match chars.next() {
                Some('n') => cur.push('\n'),
                Some('t') => cur.push('\t'),
                Some('r') => cur.push('\r'),
                Some(o) => cur.push(o),
                None => {}
            },
            (Some(_), c) => cur.push(c),
            (None, '"' | '\'') => {
                quote = Some(c);
                has = true;
            }
            (None, c) if c.is_whitespace() => {
                if has || !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                    has = false;
                }
            }
            (None, c) => cur.push(c),
        }
    }
    if quote.is_some() {
        return Err("unbalanced quotes".into());
    }
    if has || !cur.is_empty() {
        out.push(cur);
    }
    Ok(out)
}

const READ_ONLY: &[&str] = &[
    "GET",
    "MGET",
    "STRLEN",
    "GETRANGE",
    "EXISTS",
    "TYPE",
    "TTL",
    "PTTL",
    "KEYS",
    "SCAN",
    "DBSIZE",
    "INFO",
    "PING",
    "ECHO",
    "HGET",
    "HGETALL",
    "HKEYS",
    "HVALS",
    "HLEN",
    "HMGET",
    "HEXISTS",
    "HSCAN",
    "LRANGE",
    "LLEN",
    "LINDEX",
    "SMEMBERS",
    "SCARD",
    "SISMEMBER",
    "SSCAN",
    "SRANDMEMBER",
    "ZRANGE",
    "ZRANGEBYSCORE",
    "ZREVRANGE",
    "ZCARD",
    "ZSCORE",
    "ZRANK",
    "ZSCAN",
    "ZCOUNT",
    "XRANGE",
    "XREVRANGE",
    "XLEN",
    "XINFO",
    "OBJECT",
    "MEMORY",
    "SELECT",
    "CLIENT",
    "TIME",
    "COMMAND",
    "SLOWLOG",
    "CONFIG",
    "PFCOUNT",
    "GETBIT",
    "BITCOUNT",
    "RANDOMKEY",
    "LASTSAVE",
];

#[derive(Serialize)]
pub struct KeyInfo {
    pub key: String,
    pub kind: String,
    pub ttl: i64,
}

#[derive(Serialize)]
pub struct KeyPage {
    pub cursor: String,
    pub keys: Vec<KeyInfo>,
}

impl Redis {
    pub fn connect(host: &str, port: u16, user: &str, password: Option<&str>, db: &str) -> DbResult<Redis> {
        let addr = std::net::ToSocketAddrs::to_socket_addrs(&(host, port))
            .map_err(|e| e.to_string())?
            .next()
            .ok_or("cannot resolve host")?;
        let stream = TcpStream::connect_timeout(&addr, Duration::from_secs(10)).map_err(|e| e.to_string())?;
        stream.set_read_timeout(Some(Duration::from_secs(60))).ok();
        let writer = stream.try_clone().map_err(|e| e.to_string())?;
        let mut r = Redis { reader: BufReader::new(stream), writer, db: 0, read_only: false };
        if let Some(pw) = password {
            let args: Vec<String> = if user.is_empty() {
                vec!["AUTH".into(), pw.into()]
            } else {
                vec!["AUTH".into(), user.into(), pw.into()]
            };
            ok(r.command(&args)?)?;
        }
        if let Ok(n) = db.parse::<u32>()
            && n > 0
        {
            ok(r.command(&["SELECT".into(), n.to_string()])?)?;
            r.db = n;
        }
        Ok(r)
    }

    pub fn command(&mut self, args: &[String]) -> DbResult<Reply> {
        let mut buf = format!("*{}\r\n", args.len()).into_bytes();
        for a in args {
            buf.extend_from_slice(format!("${}\r\n", a.len()).as_bytes());
            buf.extend_from_slice(a.as_bytes());
            buf.extend_from_slice(b"\r\n");
        }
        self.writer.write_all(&buf).map_err(|e| e.to_string())?;
        read_reply(&mut self.reader)
    }

    pub fn keys(&mut self, pattern: &str, cursor: &str, count: u32) -> DbResult<KeyPage> {
        let reply = ok(self.command(&[
            "SCAN".into(),
            cursor.into(),
            "MATCH".into(),
            if pattern.is_empty() { "*".into() } else { pattern.into() },
            "COUNT".into(),
            count.to_string(),
        ])?)?;
        let Reply::Array(Some(parts)) = reply else {
            return Err("unexpected SCAN reply".into());
        };
        let next = parts.first().map(Reply::text).unwrap_or_else(|| "0".into());
        let names: Vec<String> = match parts.get(1) {
            Some(Reply::Array(Some(k))) => k.iter().map(Reply::text).collect(),
            _ => Vec::new(),
        };
        let mut keys = Vec::new();
        for k in names {
            let kind = self.command(&["TYPE".into(), k.clone()])?.text();
            let ttl = match self.command(&["TTL".into(), k.clone()])? {
                Reply::Int(i) => i,
                _ => -1,
            };
            keys.push(KeyInfo { key: k, kind, ttl });
        }
        keys.sort_by(|a, b| a.key.cmp(&b.key));
        Ok(KeyPage { cursor: next, keys })
    }

    pub fn value(&mut self, key: &str, limit: usize) -> DbResult<QueryResult> {
        let kind = self.command(&["TYPE".into(), key.into()])?.text();
        let n = limit.max(1).to_string();
        let (cols, args): (Vec<&str>, Vec<String>) = match kind.as_str() {
            "string" => (vec!["value"], vec!["GET".into(), key.into()]),
            "list" => (vec!["value"], vec!["LRANGE".into(), key.into(), "0".into(), (limit.max(1) - 1).to_string()]),
            "set" => (vec!["member"], vec!["SRANDMEMBER".into(), key.into(), n]),
            "zset" => (
                vec!["member", "score"],
                vec!["ZRANGE".into(), key.into(), "0".into(), (limit.max(1) - 1).to_string(), "WITHSCORES".into()],
            ),
            "hash" => (vec!["field", "value"], vec!["HGETALL".into(), key.into()]),
            "stream" => {
                (vec!["id", "fields"], vec!["XRANGE".into(), key.into(), "-".into(), "+".into(), "COUNT".into(), n])
            }
            "none" => return Err(format!("key {key} does not exist")),
            other => return Err(format!("unsupported type {other}")),
        };
        let reply = ok(self.command(&args)?)?;
        let columns = cols.iter().map(|c| Column { name: c.to_string(), type_name: kind.clone() }).collect();
        let flat: Vec<Reply> = match reply {
            Reply::Array(Some(v)) => v,
            other => vec![other],
        };
        let rows: Vec<Vec<Cell>> = if cols.len() == 2 && kind != "stream" {
            flat.chunks(2).take(limit.max(1)).map(|c| c.iter().map(Reply::cell).collect()).collect()
        } else if kind == "stream" {
            flat.iter()
                .map(|e| match e {
                    Reply::Array(Some(p)) => vec![
                        p.first().map(Reply::cell).unwrap_or(Cell::Null),
                        Cell::Text(p.get(1).map(Reply::text).unwrap_or_default().replace('\n', " ")),
                    ],
                    other => vec![other.cell(), Cell::Null],
                })
                .collect()
        } else {
            flat.iter().map(|v| vec![v.cell()]).collect()
        };
        Ok(QueryResult { statement: format!("{} {key}", args[0]), columns, rows, ..Default::default() })
    }
}

fn ok(reply: Reply) -> DbResult<Reply> {
    match reply {
        Reply::Error(e) => Err(e),
        other => Ok(other),
    }
}

pub fn read_reply(r: &mut impl BufRead) -> DbResult<Reply> {
    let mut line = String::new();
    r.read_line(&mut line).map_err(|e| e.to_string())?;
    if line.is_empty() {
        return Err("connection closed".into());
    }
    let body = line.trim_end_matches(['\r', '\n']);
    let (tag, rest) = body.split_at(1);
    match tag {
        "+" => Ok(Reply::Simple(rest.into())),
        "-" => Ok(Reply::Error(rest.into())),
        ":" => rest.parse().map(Reply::Int).map_err(|_| "bad integer reply".into()),
        "$" => {
            let n: i64 = rest.parse().map_err(|_| "bad bulk length".to_string())?;
            if n < 0 {
                return Ok(Reply::Bulk(None));
            }
            let mut buf = vec![0u8; n as usize + 2];
            r.read_exact(&mut buf).map_err(|e| e.to_string())?;
            buf.truncate(n as usize);
            Ok(Reply::Bulk(Some(buf)))
        }
        "*" => {
            let n: i64 = rest.parse().map_err(|_| "bad array length".to_string())?;
            if n < 0 {
                return Ok(Reply::Array(None));
            }
            let mut items = Vec::with_capacity(n.min(4096) as usize);
            for _ in 0..n {
                items.push(read_reply(r)?);
            }
            Ok(Reply::Array(Some(items)))
        }
        _ => Err(format!("unexpected reply: {body}")),
    }
}

impl Driver for Redis {
    fn kind(&self) -> Kind {
        Kind::Redis
    }

    fn as_any(&mut self) -> &mut dyn std::any::Any {
        self
    }

    fn server_version(&mut self) -> DbResult<String> {
        let info = self.command(&["INFO".into(), "server".into()])?.text();
        Ok(info
            .lines()
            .find_map(|l| l.strip_prefix("redis_version:"))
            .map(|v| format!("Redis {}", v.trim()))
            .unwrap_or_else(|| "Redis".into()))
    }

    fn execute(&mut self, sql: &str, max_rows: usize) -> DbResult<QueryResult> {
        let timer = Timer::start();
        let args = parse_command(sql.trim().trim_end_matches(';'))?;
        let Some(first) = args.first() else {
            return Err("empty command".into());
        };
        let name = first.to_ascii_uppercase();
        if self.read_only && !READ_ONLY.contains(&name.as_str()) {
            return Err(format!("{name} is blocked: this data source is read-only"));
        }
        let reply = self.command(&args)?;
        if let Reply::Error(e) = reply {
            return Err(e);
        }
        if name == "SELECT"
            && let Some(n) = args.get(1).and_then(|n| n.parse().ok())
        {
            self.db = n;
        }
        let mut rows: Vec<Vec<Cell>> = match &reply {
            Reply::Array(Some(items)) => {
                items.iter().enumerate().map(|(i, v)| vec![Cell::Int(i as i64 + 1), v.cell()]).collect()
            }
            other => vec![vec![Cell::Int(1), other.cell()]],
        };
        let truncated = max_rows > 0 && rows.len() > max_rows;
        if truncated {
            rows.truncate(max_rows);
        }
        Ok(QueryResult {
            statement: sql.into(),
            columns: vec![
                Column { name: "#".into(), type_name: "int".into() },
                Column { name: "reply".into(), type_name: "text".into() },
            ],
            rows,
            truncated,
            elapsed_ms: timer.ms(),
            ..Default::default()
        })
    }

    fn schemas(&mut self) -> DbResult<Vec<String>> {
        let info = self.command(&["INFO".into(), "keyspace".into()])?.text();
        let mut dbs: Vec<String> = info
            .lines()
            .filter_map(|l| l.split(':').next().filter(|d| d.starts_with("db")).map(str::to_string))
            .collect();
        let cur = format!("db{}", self.db);
        if !dbs.contains(&cur) {
            dbs.insert(0, cur);
        }
        Ok(dbs)
    }

    fn current_schema(&mut self) -> DbResult<String> {
        Ok(format!("db{}", self.db))
    }

    fn catalog(&mut self, schema: &str) -> DbResult<Catalog> {
        let size = match self.command(&["DBSIZE".into()])? {
            Reply::Int(i) => Some(i),
            _ => None,
        };
        Ok(Catalog {
            schemas: vec![Schema {
                name: schema.into(),
                tables: vec![Table {
                    name: "keys".into(),
                    kind: "keyspace".into(),
                    row_estimate: size,
                    ..Default::default()
                }],
                ..Default::default()
            }],
        })
    }

    fn ddl(&mut self, _schema: &str, _name: &str, _kind: &str) -> DbResult<String> {
        Err("Redis has no DDL".into())
    }

    fn explain(&mut self, _sql: &str, _analyze: bool) -> DbResult<QueryResult> {
        Err("Redis has no query plans".into())
    }

    fn canceller(&self) -> Option<Canceller> {
        None
    }

    fn set_read_only(&mut self) -> DbResult<()> {
        self.read_only = true;
        Ok(())
    }

    fn begin(&mut self) -> DbResult<()> {
        self.command(&["MULTI".into()]).map(|_| ())
    }

    fn commit(&mut self) -> DbResult<()> {
        self.command(&["EXEC".into()]).map(|_| ())
    }

    fn rollback(&mut self) -> DbResult<()> {
        self.command(&["DISCARD".into()]).map(|_| ())
    }

    fn processes(&mut self) -> DbResult<QueryResult> {
        let text = self.command(&["CLIENT".into(), "LIST".into()])?.text();
        let rows: Vec<Vec<Cell>> = text
            .lines()
            .map(|l| {
                let get =
                    |k: &str| l.split(' ').find_map(|p| p.strip_prefix(&format!("{k}="))).unwrap_or("").to_string();
                vec![
                    Cell::Text(get("id")),
                    Cell::Text(get("addr")),
                    Cell::Text(get("name")),
                    Cell::Text(get("db")),
                    Cell::Text(get("age")),
                    Cell::Text(get("cmd")),
                ]
            })
            .collect();
        let columns = ["id", "addr", "name", "db", "age", "cmd"]
            .iter()
            .map(|n| Column { name: n.to_string(), type_name: "text".into() })
            .collect();
        Ok(QueryResult { statement: "CLIENT LIST".into(), columns, rows, ..Default::default() })
    }

    fn kill(&mut self, id: &str, _terminate: bool) -> DbResult<()> {
        ok(self.command(&["CLIENT".into(), "KILL".into(), "ID".into(), id.into()])?).map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_commands_and_replies() {
        assert_eq!(parse_command(r#"SET "my key" 'a b' x\y"#).unwrap(), vec!["SET", "my key", "a b", "x\\y"]);
        assert_eq!(parse_command(r#"SET k "line\nnext" """#).unwrap(), vec!["SET", "k", "line\nnext", ""]);
        let raw = b"*3\r\n$3\r\nfoo\r\n:42\r\n$-1\r\n";
        let r = read_reply(&mut &raw[..]).unwrap();
        assert_eq!(r, Reply::Array(Some(vec![Reply::Bulk(Some(b"foo".to_vec())), Reply::Int(42), Reply::Bulk(None)])));
    }
}
