//! A blocking database connection: plain TCP, or Cascade's own TLS on top once the server agrees to it. The
//! database drivers written here (PostgreSQL, MySQL) speak their protocols over it.

use netwrd::tls::{Check, Client};
use std::io::{self, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub enum Conn {
    /// Between being taken and being put back (while TLS starts).
    Closed,
    Plain(TcpStream),
    Tls {
        runtime: tokio::runtime::Runtime,
        stream: Box<netwrd::tls13::Stream<tokio::net::TcpStream>>,
    },
}

impl Conn {
    pub fn open(host: &str, port: u16, timeout: Duration) -> io::Result<Conn> {
        let mut last = io::Error::new(io::ErrorKind::NotFound, format!("{host} has no address"));
        for address in (host, port).to_socket_addrs()? {
            match TcpStream::connect_timeout(&address, timeout) {
                Ok(stream) => {
                    stream.set_nodelay(true)?;
                    return Ok(Conn::Plain(stream));
                }
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    /// Starts TLS in place; see `upgrade`.
    pub fn upgrade_in_place(&mut self, host: &str, check: Check, alpn: &[u8]) -> io::Result<()> {
        let conn = std::mem::replace(self, Conn::Closed);
        *self = conn.upgrade(host, check, alpn)?;
        Ok(())
    }

    /// Starts TLS on a plain connection, checking the server as `check` says; `alpn` names the protocol.
    pub fn upgrade(self, host: &str, check: Check, alpn: &[u8]) -> io::Result<Conn> {
        let Conn::Plain(stream) = self else { return Ok(self) };
        let client: Client =
            netwrd::tls::client_checking(check, &[alpn]).map_err(|e| io::Error::other(format!("{e:#}")))?;
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
        stream.set_nonblocking(true)?;
        let stream = runtime.block_on(async {
            let tcp = tokio::net::TcpStream::from_std(stream)?;
            netwrd::tls::connect_over(tcp, host, &client).await
        })?;
        Ok(Conn::Tls { runtime, stream: Box::new(stream) })
    }

    pub fn is_tls(&self) -> bool {
        matches!(self, Conn::Tls { .. })
    }

    /// The server's certificate (DER), for channel binding.
    pub fn peer_certificate(&self) -> Option<&[u8]> {
        match self {
            Conn::Tls { stream, .. } => Some(stream.peer_certificate()),
            Conn::Plain(_) | Conn::Closed => None,
        }
    }

    pub fn read_exact(&mut self, buf: &mut [u8]) -> io::Result<()> {
        match self {
            Conn::Closed => Err(io::Error::new(io::ErrorKind::NotConnected, "the connection is closed")),
            Conn::Plain(s) => s.read_exact(buf),
            Conn::Tls { runtime, stream } => runtime.block_on(stream.read_exact(buf)).map(|_| ()),
        }
    }

    pub fn write_all(&mut self, buf: &[u8]) -> io::Result<()> {
        match self {
            Conn::Closed => Err(io::Error::new(io::ErrorKind::NotConnected, "the connection is closed")),
            Conn::Plain(s) => s.write_all(buf),
            Conn::Tls { runtime, stream } => runtime.block_on(async {
                stream.write_all(buf).await?;
                stream.flush().await
            }),
        }
    }
}
