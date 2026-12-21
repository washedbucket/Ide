//! The PostgreSQL protocol (version 3), written here: start-up, TLS through `SSLRequest`, cleartext, MD5 and
//! SCRAM-SHA-256 passwords (with `tls-server-end-point` channel binding over TLS), the simple query protocol,
//! notices, and cancel requests.

use super::wire::Conn;
use extras::digest::{hex, md5};
use extras::sha2::{Digest, Sha256, Sha384, Sha512};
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
    pub application: String,
    pub ssl: Ssl,
    pub timeout: Duration,
}

/// An error the server sent, or one on the way.
#[derive(Debug, Default, Clone)]
pub struct Error {
    pub severity: String,
    pub code: String,
    pub message: String,
    pub detail: Option<String>,
    pub hint: Option<String>,
    pub position: Option<String>,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.code.is_empty() {
            return write!(f, "{}", self.message);
        }
        write!(f, "{}: {}", self.severity, self.message)?;
        if let Some(d) = &self.detail {
            write!(f, "\nDetail: {d}")?;
        }
        if let Some(h) = &self.hint {
            write!(f, "\nHint: {h}")?;
        }
        if let Some(p) = &self.position {
            write!(f, "\n@position {p}")?;
        }
        write!(f, " [SQLSTATE {}]", self.code)
    }
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Error { message: e.to_string(), ..Default::default() }
    }
}

fn plain(message: impl Into<String>) -> Error {
    Error { message: message.into(), ..Default::default() }
}

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Debug)]
pub struct Column {
    pub name: String,
    pub type_oid: u32,
}

impl Column {
    /// The type's name, for the common built-in types (the rest by number).
    pub fn type_name(&self) -> String {
        match self.type_oid {
            16 => "bool",
            17 => "bytea",
            18 => "char",
            19 => "name",
            20 => "int8",
            21 => "int2",
            23 => "int4",
            25 => "text",
            26 => "oid",
            114 => "json",
            142 => "xml",
            700 => "float4",
            701 => "float8",
            790 => "money",
            1042 => "bpchar",
            1043 => "varchar",
            1082 => "date",
            1083 => "time",
            1114 => "timestamp",
            1184 => "timestamptz",
            1186 => "interval",
            1266 => "timetz",
            1700 => "numeric",
            2950 => "uuid",
            3802 => "jsonb",
            869 => "inet",
            650 => "cidr",
            _ => return format!("oid:{}", self.type_oid),
        }
        .to_string()
    }
}

pub enum Message {
    RowDescription(Vec<Column>),
    Row(Vec<Option<String>>),
    /// Rows the command touched, when it says.
    CommandComplete(Option<u64>),
}

pub struct Client {
    conn: Conn,
    /// For cancel requests: the server's process id and secret.
    key: (u32, u32),
    config: ConfigCopy,
    pub notices: Vec<String>,
    pub server_version: String,
}

#[derive(Clone)]
struct ConfigCopy {
    host: String,
    port: u16,
    ssl: Ssl,
    timeout: Duration,
}

fn message(kind: u8, body: &[u8]) -> Vec<u8> {
    let mut out = vec![kind];
    out.extend_from_slice(&((body.len() + 4) as u32).to_be_bytes());
    out.extend_from_slice(body);
    out
}

fn cstr(out: &mut Vec<u8>, s: &str) {
    out.extend_from_slice(s.as_bytes());
    out.push(0);
}

/// Splits NUL-terminated strings off the front.
fn take_cstr(data: &mut &[u8]) -> String {
    let end = data.iter().position(|b| *b == 0).unwrap_or(data.len());
    let s = String::from_utf8_lossy(&data[..end]).into_owned();
    *data = data.get(end + 1..).unwrap_or(&[]);
    s
}

fn fields(mut body: &[u8]) -> Error {
    let mut e = Error::default();
    while let Some((&kind, rest)) = body.split_first() {
        if kind == 0 {
            break;
        }
        body = rest;
        let value = take_cstr(&mut body);
        match kind {
            b'S' => e.severity = value,
            b'C' => e.code = value,
            b'M' => e.message = value,
            b'D' => e.detail = Some(value),
            b'H' => e.hint = Some(value),
            b'P' => e.position = Some(value),
            _ => {}
        }
    }
    e
}

fn hmac(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut k = [0u8; 64];
    if key.len() > 64 {
        k[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let inner = Sha256::new().chain_update(k.map(|b| b ^ 0x36)).chain_update(data).finalize();
    Sha256::new().chain_update(k.map(|b| b ^ 0x5c)).chain_update(inner).finalize().into()
}

/// What the server's certificate is hashed with for `tls-server-end-point` (RFC 5929).
fn end_point(der: &[u8]) -> Vec<u8> {
    const SHA384: [&[u8]; 2] =
        [&[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x0c], &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, 0x03]];
    const SHA512: [&[u8]; 2] =
        [&[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x0d], &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, 0x04]];
    let has = |oid: &[u8]| der.windows(oid.len()).any(|w| w == oid);
    if SHA384.iter().any(|o| has(o)) {
        Sha384::digest(der).to_vec()
    } else if SHA512.iter().any(|o| has(o)) {
        Sha512::digest(der).to_vec()
    } else {
        Sha256::digest(der).to_vec()
    }
}

impl Client {
    fn open(config: &ConfigCopy) -> Result<Conn> {
        let mut conn = Conn::open(&config.host, config.port, config.timeout)?;
        if config.ssl != Ssl::Disable {
            // SSLRequest: a length of 8 and the code 80877103.
            conn.write_all(&[0, 0, 0, 8, 4, 210, 22, 47])?;
            let mut answer = [0u8; 1];
            conn.read_exact(&mut answer)?;
            match (answer[0], config.ssl) {
                (b'S', Ssl::Require(check)) => conn = conn.upgrade(&config.host, check, b"postgresql")?,
                (b'S', _) => conn = conn.upgrade(&config.host, Check::Nothing, b"postgresql")?,
                (_, Ssl::Require(_)) => {
                    return Err(plain("the server does not offer TLS, and the connection requires it"));
                }
                _ => {}
            }
        }
        Ok(conn)
    }

    pub fn connect(config: &Config) -> Result<Client> {
        let copy =
            ConfigCopy { host: config.host.clone(), port: config.port, ssl: config.ssl, timeout: config.timeout };
        let conn = Client::open(&copy)?;
        let mut client = Client { conn, key: (0, 0), config: copy, notices: Vec::new(), server_version: String::new() };
        let mut startup = Vec::new();
        startup.extend_from_slice(&196_608u32.to_be_bytes());
        for (k, v) in [
            ("user", config.user.as_str()),
            ("database", config.database.as_str()),
            ("application_name", config.application.as_str()),
            ("client_encoding", "UTF8"),
        ] {
            cstr(&mut startup, k);
            cstr(&mut startup, v);
        }
        startup.push(0);
        let mut first = ((startup.len() + 4) as u32).to_be_bytes().to_vec();
        first.extend_from_slice(&startup);
        client.conn.write_all(&first)?;
        client.authenticate(config)?;
        Ok(client)
    }

    fn read(&mut self) -> Result<(u8, Vec<u8>)> {
        let mut head = [0u8; 5];
        self.conn.read_exact(&mut head)?;
        let length = u32::from_be_bytes(head[1..].try_into().expect("4 bytes")) as usize;
        if !(4..=1 << 30).contains(&length) {
            return Err(plain("the server sent a message of an impossible length"));
        }
        let mut body = vec![0u8; length - 4];
        self.conn.read_exact(&mut body)?;
        Ok((head[0], body))
    }

    fn authenticate(&mut self, config: &Config) -> Result<()> {
        let password = || config.password.clone().ok_or_else(|| plain("the server asks for a password"));
        let mut scram: Option<(String, String, Vec<u8>)> = None;
        loop {
            let (kind, body) = self.read()?;
            match kind {
                b'R' => {
                    let code = u32::from_be_bytes(
                        body.get(..4).ok_or_else(|| plain("a short authentication message"))?.try_into().expect("4"),
                    );
                    match code {
                        0 => {}
                        3 => {
                            let mut p = Vec::new();
                            cstr(&mut p, &password()?);
                            self.conn.write_all(&message(b'p', &p))?;
                        }
                        5 => {
                            let salt = body.get(4..8).ok_or_else(|| plain("a short MD5 request"))?;
                            let inner = hex(&md5(format!("{}{}", password()?, config.user).as_bytes()));
                            let mut outer = inner.into_bytes();
                            outer.extend_from_slice(salt);
                            let mut p = Vec::new();
                            cstr(&mut p, &format!("md5{}", hex(&md5(&outer))));
                            self.conn.write_all(&message(b'p', &p))?;
                        }
                        10 => {
                            let mut list = &body[4..];
                            let mut mechanisms = Vec::new();
                            while !list.is_empty() && list[0] != 0 {
                                mechanisms.push(take_cstr(&mut list));
                            }
                            // Channel binding ties the password exchange to this TLS session, so a proxy in the
                            // middle cannot relay it.
                            let plus = self
                                .conn
                                .peer_certificate()
                                .filter(|_| mechanisms.iter().any(|m| m == "SCRAM-SHA-256-PLUS"));
                            let (mechanism, gs2, binding) = match plus {
                                Some(certificate) => (
                                    "SCRAM-SHA-256-PLUS",
                                    "p=tls-server-end-point,,".to_string(),
                                    end_point(certificate),
                                ),
                                None if mechanisms.iter().any(|m| m == "SCRAM-SHA-256") => (
                                    "SCRAM-SHA-256",
                                    if self.conn.is_tls() { "y,," } else { "n,," }.to_string(),
                                    Vec::new(),
                                ),
                                None => {
                                    return Err(plain(format!(
                                        "the server offers no supported password method ({})",
                                        mechanisms.join(", ")
                                    )));
                                }
                            };
                            let mut nonce = [0u8; 18];
                            extras::random::fill(&mut nonce).map_err(|e| plain(e.to_string()))?;
                            let nonce = extras::encoding::base64(&nonce);
                            let first_bare = format!("n=,r={nonce}");
                            let first = format!("{gs2}{first_bare}");
                            let mut p = Vec::new();
                            cstr(&mut p, mechanism);
                            p.extend_from_slice(&(first.len() as u32).to_be_bytes());
                            p.extend_from_slice(first.as_bytes());
                            self.conn.write_all(&message(b'p', &p))?;
                            let mut channel = gs2.into_bytes();
                            channel.extend_from_slice(&binding);
                            scram = Some((nonce, first_bare, channel));
                        }
                        11 => {
                            let (nonce, first_bare, channel) =
                                scram.clone().ok_or_else(|| plain("SCRAM continued before it began"))?;
                            let server_first = String::from_utf8_lossy(&body[4..]).into_owned();
                            let attr =
                                |k: &str| server_first.split(',').find_map(|a| a.strip_prefix(k)).map(str::to_string);
                            let server_nonce = attr("r=").ok_or_else(|| plain("SCRAM: no nonce"))?;
                            if !server_nonce.starts_with(&nonce) {
                                return Err(plain("SCRAM: the server's nonce does not extend ours"));
                            }
                            let salt =
                                extras::encoding::base64_decode(&attr("s=").ok_or_else(|| plain("SCRAM: no salt"))?)
                                    .map_err(|e| plain(e.to_string()))?;
                            let rounds: u32 = attr("i=")
                                .and_then(|i| i.parse().ok())
                                .filter(|i| (1..=10_000_000).contains(i))
                                .ok_or_else(|| plain("SCRAM: a bad iteration count"))?;
                            // PBKDF2-HMAC-SHA-256 with one block.
                            let pw = password()?;
                            let mut block = salt.clone();
                            block.extend_from_slice(&1u32.to_be_bytes());
                            let mut u = hmac(pw.as_bytes(), &block);
                            let mut salted = u;
                            for _ in 1..rounds {
                                u = hmac(pw.as_bytes(), &u);
                                for (s, x) in salted.iter_mut().zip(u) {
                                    *s ^= x;
                                }
                            }
                            let client_key = hmac(&salted, b"Client Key");
                            let stored: [u8; 32] = Sha256::digest(client_key).into();
                            let without_proof = format!("c={},r={server_nonce}", extras::encoding::base64(&channel));
                            let auth = format!("{first_bare},{server_first},{without_proof}");
                            let signature = hmac(&stored, auth.as_bytes());
                            let proof: Vec<u8> = client_key.iter().zip(signature).map(|(a, b)| a ^ b).collect();
                            let server_key = hmac(&salted, b"Server Key");
                            let expected = extras::encoding::base64(&hmac(&server_key, auth.as_bytes()));
                            scram = Some((expected, String::new(), Vec::new()));
                            let final_message = format!("{without_proof},p={}", extras::encoding::base64(&proof));
                            self.conn.write_all(&message(b'p', final_message.as_bytes()))?;
                        }
                        12 => {
                            let expected = scram.as_ref().map(|s| s.0.clone()).unwrap_or_default();
                            let got = String::from_utf8_lossy(&body[4..]).trim_start_matches("v=").to_string();
                            if got != expected {
                                return Err(plain("SCRAM: the server could not prove it knows the password"));
                            }
                        }
                        other => {
                            return Err(plain(format!(
                                "the server asks for an authentication method (code {other}) that is not supported"
                            )));
                        }
                    }
                }
                b'K' if body.len() >= 8 => {
                    self.key = (
                        u32::from_be_bytes(body[..4].try_into().expect("4")),
                        u32::from_be_bytes(body[4..8].try_into().expect("4")),
                    )
                }
                b'S' => {
                    let mut rest = &body[..];
                    if take_cstr(&mut rest) == "server_version" {
                        self.server_version = take_cstr(&mut rest);
                    }
                }
                b'N' => self.notices.push(fields(&body).to_string()),
                b'E' => return Err(fields(&body)),
                b'Z' => return Ok(()),
                _ => {}
            }
        }
    }

    /// Runs one or more statements with the simple query protocol.
    pub fn simple_query(&mut self, sql: &str) -> Result<Vec<Message>> {
        let mut q = Vec::new();
        cstr(&mut q, sql);
        self.conn.write_all(&message(b'Q', &q))?;
        let mut out = Vec::new();
        let mut error = None;
        loop {
            let (kind, body) = self.read()?;
            match kind {
                b'T' => {
                    let count = u16::from_be_bytes(
                        body.get(..2).ok_or_else(|| plain("a short row description"))?.try_into().expect("2"),
                    ) as usize;
                    let mut rest = &body[2..];
                    let mut columns = Vec::with_capacity(count);
                    for _ in 0..count {
                        let name = take_cstr(&mut rest);
                        let meta = rest.get(..18).ok_or_else(|| plain("a short column description"))?;
                        columns.push(Column { name, type_oid: u32::from_be_bytes(meta[6..10].try_into().expect("4")) });
                        rest = &rest[18..];
                    }
                    out.push(Message::RowDescription(columns));
                }
                b'D' => {
                    let count =
                        u16::from_be_bytes(body.get(..2).ok_or_else(|| plain("a short row"))?.try_into().expect("2"))
                            as usize;
                    let mut at = 2;
                    let mut row = Vec::with_capacity(count);
                    for _ in 0..count {
                        let length = i32::from_be_bytes(
                            body.get(at..at + 4).ok_or_else(|| plain("a short row"))?.try_into().expect("4"),
                        );
                        at += 4;
                        if length < 0 {
                            row.push(None);
                        } else {
                            let value = body.get(at..at + length as usize).ok_or_else(|| plain("a short row"))?;
                            row.push(Some(String::from_utf8_lossy(value).into_owned()));
                            at += length as usize;
                        }
                    }
                    out.push(Message::Row(row));
                }
                b'C' => {
                    let mut rest = &body[..];
                    let tag = take_cstr(&mut rest);
                    out.push(Message::CommandComplete(tag.rsplit(' ').next().and_then(|n| n.parse().ok())));
                }
                b'N' => self.notices.push(fields(&body).to_string()),
                b'E' => error = Some(fields(&body)),
                b'Z' => return error.map_or(Ok(out), Err),
                _ => {}
            }
        }
    }

    /// A function that asks the server, over a new connection, to stop what this one is running.
    pub fn canceller(&self) -> impl Fn() -> Result<()> + Send + Sync + 'static {
        let (config, key) = (self.config.clone(), self.key);
        move || {
            let mut conn = Client::open(&config)?;
            let mut request = vec![0, 0, 0, 16, 4, 210, 22, 46];
            request.extend_from_slice(&key.0.to_be_bytes());
            request.extend_from_slice(&key.1.to_be_bytes());
            conn.write_all(&request)?;
            Ok(())
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.conn.write_all(&message(b'X', &[]));
    }
}
