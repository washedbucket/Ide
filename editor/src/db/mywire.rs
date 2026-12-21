//! The MySQL and MariaDB client protocol, written here: the version 10 handshake, TLS through the SSL request,
//! `mysql_native_password` and `caching_sha2_password` (fast path, and full authentication over TLS), method
//! switches, text result sets and multiple results. `LOAD DATA LOCAL INFILE` is refused, so a server cannot read
//! files from this computer.

use super::wire::Conn;
use extras::digest::sha1;
use extras::sha2::{Digest, Sha256};
use netwrd::tls::Check;
use std::io;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ssl {
    Disable,
    Prefer,
    Require(Check),
}

pub struct Config {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub password: Option<String>,
    pub database: String,
    pub ssl: Ssl,
    pub timeout: Duration,
}

#[derive(Debug, Default, Clone)]
pub struct Error {
    pub code: u16,
    pub state: String,
    pub message: String,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.code == 0 {
            write!(f, "{}", self.message)
        } else {
            write!(f, "ERROR {} ({}): {}", self.code, self.state, self.message)
        }
    }
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        plain(e.to_string())
    }
}

fn plain(message: impl Into<String>) -> Error {
    Error { message: message.into(), ..Default::default() }
}

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Debug)]
pub struct Column {
    pub name: String,
    pub kind: u8,
    pub charset: u16,
}

impl Column {
    pub fn type_name(&self) -> &'static str {
        let binary = self.charset == 63;
        match self.kind {
            1 => "tinyint",
            2 => "smallint",
            3 => "int",
            9 => "mediumint",
            8 => "bigint",
            13 => "year",
            4 => "float",
            5 => "double",
            0 | 246 => "decimal",
            10 | 14 => "date",
            12 | 18 => "datetime",
            7 | 17 => "timestamp",
            11 | 19 => "time",
            245 => "json",
            16 => "bit",
            247 => "enum",
            248 => "set",
            255 => "geometry",
            249..=252 => {
                if binary {
                    "blob"
                } else {
                    "text"
                }
            }
            15 | 253 => {
                if binary {
                    "varbinary"
                } else {
                    "varchar"
                }
            }
            254 => {
                if binary {
                    "binary"
                } else {
                    "char"
                }
            }
            _ => "unknown",
        }
    }
}

#[derive(Default)]
pub struct Outcome {
    pub columns: Vec<Column>,
    pub rows: Vec<Vec<Option<Vec<u8>>>>,
    pub affected: u64,
    pub warnings: u16,
}

pub struct Client {
    conn: Conn,
    sequence: u8,
    pub connection_id: u32,
    pub server_version: String,
}

const LONG_PASSWORD: u32 = 1;
const FOUND_ROWS: u32 = 2;
const LONG_FLAG: u32 = 4;
const CONNECT_WITH_DB: u32 = 8;
const PROTOCOL_41: u32 = 0x200;
const SSL: u32 = 0x800;
const TRANSACTIONS: u32 = 0x2000;
const SECURE_CONNECTION: u32 = 0x8000;
const MULTI_STATEMENTS: u32 = 0x1_0000;
const MULTI_RESULTS: u32 = 0x2_0000;
const PLUGIN_AUTH: u32 = 0x8_0000;
const LENENC_DATA: u32 = 0x20_0000;
const MORE_RESULTS: u16 = 0x0008;

/// A length-encoded integer, and how many bytes it took.
fn lenenc(data: &[u8]) -> Option<(u64, usize)> {
    match *data.first()? {
        n @ 0..=0xfa => Some((n as u64, 1)),
        0xfc => Some((u16::from_le_bytes(data.get(1..3)?.try_into().ok()?) as u64, 3)),
        0xfd => Some((u32::from_le_bytes([*data.get(1)?, *data.get(2)?, *data.get(3)?, 0]) as u64, 4)),
        0xfe => Some((u64::from_le_bytes(data.get(1..9)?.try_into().ok()?), 9)),
        _ => None,
    }
}

fn lenenc_bytes(data: &[u8]) -> Option<(&[u8], usize)> {
    let (n, used) = lenenc(data)?;
    let end = used.checked_add(n as usize)?;
    Some((data.get(used..end)?, end))
}

fn put_lenenc(out: &mut Vec<u8>, n: usize) {
    if n < 251 {
        out.push(n as u8);
    } else if n < 1 << 16 {
        out.push(0xfc);
        out.extend_from_slice(&(n as u16).to_le_bytes());
    } else {
        out.push(0xfd);
        out.extend_from_slice(&(n as u32).to_le_bytes()[..3]);
    }
}

fn error_packet(p: &[u8]) -> Error {
    let code = u16::from_le_bytes([*p.get(1).unwrap_or(&0), *p.get(2).unwrap_or(&0)]);
    let (state, message) = if p.get(3) == Some(&b'#') && p.len() >= 9 {
        (String::from_utf8_lossy(&p[4..9]).into_owned(), &p[9..])
    } else {
        (String::new(), p.get(3..).unwrap_or(&[]))
    };
    Error { code, state, message: String::from_utf8_lossy(message).into_owned() }
}

fn native_password(password: &str, scramble: &[u8]) -> Vec<u8> {
    if password.is_empty() {
        return Vec::new();
    }
    let stage1 = sha1(password.as_bytes());
    let stage2 = sha1(&stage1);
    let mut joined = scramble.to_vec();
    joined.extend_from_slice(&stage2);
    stage1.iter().zip(sha1(&joined)).map(|(a, b)| a ^ b).collect()
}

fn caching_sha2(password: &str, scramble: &[u8]) -> Vec<u8> {
    if password.is_empty() {
        return Vec::new();
    }
    let a: [u8; 32] = Sha256::digest(password.as_bytes()).into();
    let b: [u8; 32] = Sha256::digest(a).into();
    let c: [u8; 32] = Sha256::new().chain_update(b).chain_update(scramble).finalize().into();
    a.iter().zip(c).map(|(x, y)| x ^ y).collect()
}

impl Client {
    fn read(&mut self) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        loop {
            let mut head = [0u8; 4];
            self.conn.read_exact(&mut head)?;
            let length = u32::from_le_bytes([head[0], head[1], head[2], 0]) as usize;
            self.sequence = head[3].wrapping_add(1);
            let start = out.len();
            if start + length > 1 << 30 {
                return Err(plain("the server sent a packet over 1 GB"));
            }
            out.resize(start + length, 0);
            self.conn.read_exact(&mut out[start..])?;
            if length < 0xff_ffff {
                return Ok(out);
            }
        }
    }

    fn write(&mut self, payload: &[u8]) -> Result<()> {
        let mut chunks = payload.chunks(0xff_ffff).peekable();
        let mut buffer = Vec::with_capacity(payload.len() + 8);
        if chunks.peek().is_none() {
            buffer.extend_from_slice(&[0, 0, 0, self.sequence]);
            self.sequence = self.sequence.wrapping_add(1);
        }
        let last_full = payload.len().is_multiple_of(0xff_ffff) && !payload.is_empty();
        for chunk in chunks {
            buffer.extend_from_slice(&(chunk.len() as u32).to_le_bytes()[..3]);
            buffer.push(self.sequence);
            buffer.extend_from_slice(chunk);
            self.sequence = self.sequence.wrapping_add(1);
        }
        if last_full {
            buffer.extend_from_slice(&[0, 0, 0, self.sequence]);
            self.sequence = self.sequence.wrapping_add(1);
        }
        self.conn.write_all(&buffer)?;
        Ok(())
    }

    pub fn connect(config: &Config) -> Result<Client> {
        let conn = Conn::open(&config.host, config.port, config.timeout)?;
        let mut client = Client { conn, sequence: 0, connection_id: 0, server_version: String::new() };
        let hello = client.read()?;
        if hello.first() == Some(&0xff) {
            return Err(error_packet(&hello));
        }
        if hello.first() != Some(&10) {
            return Err(plain("the server does not speak protocol version 10"));
        }
        let mut at = 1;
        let end = hello[at..].iter().position(|b| *b == 0).ok_or_else(|| plain("a broken handshake"))?;
        client.server_version = String::from_utf8_lossy(&hello[at..at + end]).into_owned();
        at += end + 1;
        let fixed = hello.get(at..at + 4 + 8 + 1 + 2 + 1 + 2 + 2 + 1 + 10).ok_or_else(|| plain("a short handshake"))?;
        client.connection_id = u32::from_le_bytes(fixed[..4].try_into().expect("4"));
        let mut scramble = fixed[4..12].to_vec();
        let capabilities = u16::from_le_bytes([fixed[13], fixed[14]]) as u32
            | (u16::from_le_bytes([fixed[18], fixed[19]]) as u32) << 16;
        let data_length = fixed[20] as usize;
        at += fixed.len();
        let rest_length = data_length.saturating_sub(8).max(13);
        if let Some(part) = hello.get(at..at + rest_length) {
            scramble.extend_from_slice(part.strip_suffix(&[0]).unwrap_or(part));
            at += rest_length;
        }
        let mut plugin = hello
            .get(at..)
            .map(|p| String::from_utf8_lossy(p.split(|b| *b == 0).next().unwrap_or(&[])).into_owned())
            .unwrap_or_default();
        if plugin.is_empty() {
            plugin = "mysql_native_password".into();
        }
        let mut ours = LONG_PASSWORD
            | FOUND_ROWS
            | LONG_FLAG
            | PROTOCOL_41
            | TRANSACTIONS
            | SECURE_CONNECTION
            | MULTI_STATEMENTS
            | MULTI_RESULTS
            | PLUGIN_AUTH
            | LENENC_DATA;
        if !config.database.is_empty() {
            ours |= CONNECT_WITH_DB;
        }
        let tls = match config.ssl {
            Ssl::Disable => None,
            Ssl::Prefer if capabilities & SSL != 0 => Some(Check::Nothing),
            Ssl::Prefer => None,
            Ssl::Require(_) if capabilities & SSL == 0 => {
                return Err(plain("the server does not offer TLS, and the connection requires it"));
            }
            Ssl::Require(check) => Some(check),
        };
        if let Some(check) = tls {
            ours |= SSL;
            let mut request = Vec::with_capacity(32);
            request.extend_from_slice(&(ours & capabilities | SSL).to_le_bytes());
            request.extend_from_slice(&(16u32 << 20).to_le_bytes());
            request.push(255);
            request.extend_from_slice(&[0; 23]);
            client.write(&request)?;
            client.conn.upgrade_in_place(&config.host, check, b"mysql")?;
        }
        let password = config.password.clone().unwrap_or_default();
        let auth = if plugin == "caching_sha2_password" {
            caching_sha2(&password, &scramble)
        } else {
            native_password(&password, &scramble)
        };
        let mut response = Vec::new();
        response.extend_from_slice(&(ours & (capabilities | SSL)).to_le_bytes());
        response.extend_from_slice(&(16u32 << 20).to_le_bytes());
        response.push(255);
        response.extend_from_slice(&[0; 23]);
        response.extend_from_slice(config.user.as_bytes());
        response.push(0);
        put_lenenc(&mut response, auth.len());
        response.extend_from_slice(&auth);
        if !config.database.is_empty() {
            response.extend_from_slice(config.database.as_bytes());
            response.push(0);
        }
        response.extend_from_slice(plugin.as_bytes());
        response.push(0);
        client.write(&response)?;
        client.finish_auth(&password, plugin)?;
        Ok(client)
    }

    fn finish_auth(&mut self, password: &str, mut plugin: String) -> Result<()> {
        for _ in 0..8 {
            let packet = self.read()?;
            match packet.first() {
                Some(0x00) => return Ok(()),
                Some(0xff) => return Err(error_packet(&packet)),
                Some(0xfe) => {
                    // The server wants another method: its name, then a fresh scramble.
                    let rest = &packet[1..];
                    let end = rest.iter().position(|b| *b == 0).unwrap_or(rest.len());
                    plugin = String::from_utf8_lossy(&rest[..end]).into_owned();
                    let mut scramble = rest.get(end + 1..).unwrap_or(&[]).to_vec();
                    if scramble.last() == Some(&0) {
                        scramble.pop();
                    }
                    let answer = match plugin.as_str() {
                        "mysql_native_password" => native_password(password, &scramble),
                        "caching_sha2_password" => caching_sha2(password, &scramble),
                        // Only over TLS: the password would otherwise cross the network as it is.
                        "mysql_clear_password" if self.conn.is_tls() => [password.as_bytes(), &[0]].concat(),
                        other => {
                            return Err(plain(format!(
                                "the server asks for the {other} sign-in method, which is not supported"
                            )));
                        }
                    };
                    self.write(&answer)?;
                }
                Some(0x01) if plugin == "caching_sha2_password" => match packet.get(1) {
                    Some(3) => {}
                    Some(4) if self.conn.is_tls() => self.write(&[password.as_bytes(), &[0]].concat())?,
                    // Current limit: without TLS the full sign-in needs the server's RSA key (RSA-OAEP); add it when
                    // servers without TLS must be reached with caching_sha2 accounts not yet in the server's cache.
                    Some(4) => {
                        return Err(plain(
                            "the server needs a full sign-in, which this client only does over TLS (set the connection to use TLS)",
                        ));
                    }
                    _ => return Err(plain("an unexpected caching_sha2_password message")),
                },
                _ => return Err(plain("an unexpected message while signing in")),
            }
        }
        Err(plain("the server kept asking for sign-in methods"))
    }

    /// Runs `sql` and returns its first result; any further results are read and dropped.
    pub fn query(&mut self, sql: &str) -> Result<Outcome> {
        self.sequence = 0;
        let mut command = vec![3u8];
        command.extend_from_slice(sql.as_bytes());
        self.write(&command)?;
        let mut first: Option<Outcome> = None;
        loop {
            let (outcome, more) = self.result()?;
            if first.is_none() {
                first = Some(outcome);
            }
            if !more {
                return Ok(first.unwrap_or_default());
            }
        }
    }

    pub fn query_drop(&mut self, sql: &str) -> Result<()> {
        self.query(sql).map(|_| ())
    }

    /// One result: an OK, an error, or columns and rows. Also whether more follow.
    fn result(&mut self) -> Result<(Outcome, bool)> {
        let packet = self.read()?;
        match packet.first() {
            Some(0x00) => {
                let (affected, used) = lenenc(&packet[1..]).ok_or_else(|| plain("a broken OK packet"))?;
                let (_, used2) = lenenc(&packet[1 + used..]).ok_or_else(|| plain("a broken OK packet"))?;
                let at = 1 + used + used2;
                let status = u16::from_le_bytes([*packet.get(at).unwrap_or(&0), *packet.get(at + 1).unwrap_or(&0)]);
                let warnings =
                    u16::from_le_bytes([*packet.get(at + 2).unwrap_or(&0), *packet.get(at + 3).unwrap_or(&0)]);
                return Ok((Outcome { affected, warnings, ..Default::default() }, status & MORE_RESULTS != 0));
            }
            Some(0xff) => return Err(error_packet(&packet)),
            Some(0xfb) => {
                // LOCAL INFILE: answer with an empty file, so nothing on this computer is sent.
                self.write(&[])?;
                let (mut outcome, more) = self.result()?;
                outcome.warnings += 1;
                return Ok((outcome, more));
            }
            _ => {}
        }
        let (count, _) = lenenc(&packet).ok_or_else(|| plain("a broken result header"))?;
        let mut columns = Vec::with_capacity(count.min(4096) as usize);
        for _ in 0..count {
            let p = self.read()?;
            let mut at = 0;
            let mut strings = Vec::new();
            for _ in 0..6 {
                let (s, used) = lenenc_bytes(&p[at..]).ok_or_else(|| plain("a broken column definition"))?;
                strings.push(String::from_utf8_lossy(s).into_owned());
                at += used;
            }
            let fixed = p.get(at + 1..at + 1 + 12).ok_or_else(|| plain("a short column definition"))?;
            columns.push(Column {
                name: strings[4].clone(),
                charset: u16::from_le_bytes([fixed[0], fixed[1]]),
                kind: fixed[6],
            });
        }
        let eof = self.read()?;
        if eof.first() != Some(&0xfe) {
            return Err(plain("the column list did not end as expected"));
        }
        let mut rows = Vec::new();
        loop {
            let p = self.read()?;
            if p.first() == Some(&0xfe) && p.len() < 9 {
                let status = u16::from_le_bytes([*p.get(3).unwrap_or(&0), *p.get(4).unwrap_or(&0)]);
                let warnings = u16::from_le_bytes([*p.get(1).unwrap_or(&0), *p.get(2).unwrap_or(&0)]);
                return Ok((Outcome { columns, rows, affected: 0, warnings }, status & MORE_RESULTS != 0));
            }
            if p.first() == Some(&0xff) {
                return Err(error_packet(&p));
            }
            let mut at = 0;
            let mut row = Vec::with_capacity(columns.len());
            for _ in 0..columns.len() {
                if p.get(at) == Some(&0xfb) {
                    row.push(None);
                    at += 1;
                } else {
                    let (value, used) = lenenc_bytes(&p[at..]).ok_or_else(|| plain("a broken row"))?;
                    row.push(Some(value.to_vec()));
                    at += used;
                }
            }
            rows.push(row);
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.sequence = 0;
        let _ = self.write(&[1]);
    }
}
