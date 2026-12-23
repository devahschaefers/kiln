//! IMAP connections: TLS (implicit or STARTTLS, rustls with the webpki
//! roots), login, capabilities, a small pool, and the mapping of IMAP
//! failures onto [`GmailError`] statuses the engine already branches on:
//! 0 transport (retry), 401 credentials, 404 gone, 503 server trouble
//! (retry), 400 anything the server refused for good.

use super::config::{ImapConfig, Security};
use crate::google::gmail::{GResult, GmailError};
use crate::search::imap::Piece;
use async_imap::imap_proto::{MailboxDatum, Response, Status};
use async_imap::types::{Fetch, Mailbox, NameAttribute};
use async_imap::{Client, Session};
use futures::TryStreamExt;
use std::fmt::Debug;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio_rustls::rustls;

pub trait Io: AsyncRead + AsyncWrite + Unpin + Send + Debug {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send + Debug> Io for T {}

pub type ImapSession = Session<Box<dyn Io>>;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
/// One command (a whole FETCH stream included)
pub const OP_TIMEOUT: Duration = Duration::from_secs(120);
/// Pooled connections idle longer than this are dropped, not reused (servers
/// time idle sessions out; a dead socket would fail the next command)
const MAX_IDLE: Duration = Duration::from_secs(4 * 60);

static TLS: LazyLock<tokio_rustls::TlsConnector> = LazyLock::new(|| {
    let roots = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .expect("TLS versions")
        .with_root_certificates(roots)
        .with_no_client_auth();
    tokio_rustls::TlsConnector::from(Arc::new(config))
});

pub fn transport(e: impl std::fmt::Display) -> GmailError {
    GmailError::new(0, format!("IMAP connection failed: {e}"))
}

/// An IMAP error as a status-carrying GmailError
pub fn map_err(e: async_imap::error::Error) -> GmailError {
    use async_imap::error::Error as E;
    match e {
        E::Io(e) => transport(e),
        E::ConnectionLost => transport("connection lost"),
        E::No(msg) => {
            let up = msg.to_uppercase();
            let status = if up.contains("AUTHENTICATIONFAILED") || up.contains("AUTHORIZATIONFAILED") {
                401
            } else if up.contains("NONEXISTENT") || up.contains("TRYCREATE") {
                404
            } else {
                // iCloud answers transient trouble with NO ("Server Unavailable")
                503
            };
            GmailError::new(status, format!("IMAP server said no: {msg}"))
        }
        E::Bad(msg) => GmailError::new(400, format!("IMAP server rejected a command: {msg}")),
        E::Parse(p) => GmailError::new(502, format!("unreadable IMAP response: {p}")),
        other => GmailError::new(400, format!("IMAP error: {other}")),
    }
}

/// Run one IMAP step with a deadline; a timeout is a transport failure
pub async fn timed<T>(fut: impl std::future::Future<Output = async_imap::error::Result<T>>) -> GResult<T> {
    match tokio::time::timeout(OP_TIMEOUT, fut).await {
        Ok(r) => r.map_err(map_err),
        Err(_) => Err(transport("timed out")),
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Caps {
    pub moves: bool,
    pub uidplus: bool,
    pub condstore: bool,
}

pub struct Conn {
    pub s: ImapSession,
    pub caps: Caps,
    last_used: Instant,
}

async fn open_stream(host: &str, port: u16, security: Security) -> GResult<Box<dyn Io>> {
    let tcp = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect((host, port)))
        .await
        .map_err(|_| transport(format!("{host}:{port} did not answer")))?
        .map_err(|e| transport(format!("{host}:{port}: {e}")))?;
    let _ = tcp.set_nodelay(true);
    match security {
        Security::Tls => Ok(Box::new(tls(host, tcp).await?)),
        Security::StartTls | Security::Plain => Ok(Box::new(tcp)),
    }
}

async fn tls<S: AsyncRead + AsyncWrite + Unpin>(host: &str, s: S) -> GResult<tokio_rustls::client::TlsStream<S>> {
    let name = rustls::pki_types::ServerName::try_from(host.to_string()).map_err(|e| transport(format!("bad host name {host}: {e}")))?;
    tokio::time::timeout(CONNECT_TIMEOUT, TLS.connect(name, s))
        .await
        .map_err(|_| transport(format!("TLS handshake with {host} timed out")))?
        .map_err(|e| transport(format!("TLS with {host}: {e}")))
}

/// Connect and log in as `username`. A rejected login is a 401.
pub async fn connect(cfg: &ImapConfig, username: &str, password: &str) -> GResult<Conn> {
    let stream = open_stream(&cfg.imap_host, cfg.imap_port, cfg.imap_security).await?;
    let mut client = Client::new(stream);
    // The server greets first
    timed(async { client.read_response().await.map_err(async_imap::error::Error::Io) }).await?
        .ok_or_else(|| transport("server closed the connection before greeting"))?;
    if cfg.imap_security == Security::StartTls {
        timed(client.run_command_and_check_ok("STARTTLS", None)).await?;
        let tcp = client.into_inner();
        let secured = tls(&cfg.imap_host, tcp).await?;
        client = Client::new(Box::new(secured) as Box<dyn Io>);
    }
    let mut s = match tokio::time::timeout(OP_TIMEOUT, client.login(username, password)).await {
        Err(_) => return Err(transport("login timed out")),
        Ok(Ok(s)) => s,
        Ok(Err((e, _))) => {
            return Err(match e {
                async_imap::error::Error::No(msg) => GmailError::new(401, format!("IMAP login refused: {msg}")),
                other => map_err(other),
            })
        }
    };
    let caps = timed(s.capabilities()).await?;
    let caps = Caps {
        moves: caps.has_str("MOVE"),
        uidplus: caps.has_str("UIDPLUS"),
        condstore: caps.has_str("CONDSTORE") || caps.has_str("QRESYNC"),
    };
    Ok(Conn { s, caps, last_used: Instant::now() })
}

impl Conn {
    /// Unsolicited responses pile up in a bounded channel; nothing here needs them
    pub fn drain(&mut self) {
        while self.s.unsolicited_responses.try_recv().is_ok() {}
    }

    pub async fn select(&mut self, mailbox: &str) -> GResult<Mailbox> {
        let m = timed(self.s.select(mailbox)).await?;
        self.drain();
        Ok(m)
    }

    pub async fn status(&mut self, mailbox: &str) -> GResult<Mailbox> {
        let items = if self.caps.condstore {
            "(MESSAGES UIDNEXT UIDVALIDITY HIGHESTMODSEQ)"
        } else {
            "(MESSAGES UIDNEXT UIDVALIDITY)"
        };
        let m = timed(self.s.status(mailbox, items)).await?;
        self.drain();
        Ok(m)
    }

    /// UID FETCH, collected; responses without a UID (unsolicited flag
    /// updates for other messages) are dropped
    pub async fn uid_fetch(&mut self, set: &str, query: &str) -> GResult<Vec<Fetch>> {
        let out: Vec<Fetch> = timed(async {
            let stream = self.s.uid_fetch(set, query).await?;
            stream.try_collect::<Vec<Fetch>>().await
        })
        .await?;
        self.drain();
        Ok(out.into_iter().filter(|f| f.uid.is_some()).collect())
    }

    pub async fn uid_store(&mut self, set: &str, query: &str) -> GResult<()> {
        timed(async {
            let stream = self.s.uid_store(set, query).await?;
            stream.try_collect::<Vec<Fetch>>().await
        })
        .await?;
        self.drain();
        Ok(())
    }

    pub async fn uid_search(&mut self, query: &str) -> GResult<Vec<u32>> {
        let mut uids: Vec<u32> = timed(self.s.uid_search(query)).await?.into_iter().collect();
        uids.sort_unstable();
        self.drain();
        Ok(uids)
    }

    /// Search the selected mailbox. Unlike [`Self::uid_search`] this sends
    /// literals, and a search the server refuses is an error, not no results.
    pub async fn search(&mut self, pieces: &[Piece]) -> GResult<Vec<u32>> {
        use async_imap::error::Error;
        let mut lines = vec![String::from("UID SEARCH ")];
        for p in pieces {
            match p {
                Piece::Text(t) => lines.last_mut().expect("never empty").push_str(t),
                Piece::Literal(l) => {
                    lines.last_mut().expect("never empty").push_str(&format!("{{{}}}", l.len()));
                    lines.push(l.clone());
                }
            }
        }
        let uids = timed(async {
            let mut lines = lines.into_iter();
            let id = self.s.run_command(lines.next().unwrap_or_default()).await?;
            let mut uids = Vec::new();
            loop {
                let res = self.s.read_response().await?.ok_or(Error::ConnectionLost)?;
                match res.parsed() {
                    // "+": ready for the next literal and what follows it
                    Response::Continue { .. } => {
                        let line = lines.next().unwrap_or_default();
                        self.s.get_mut().write_all(format!("{line}\r\n").as_bytes()).await?;
                        self.s.get_mut().flush().await?;
                    }
                    Response::MailboxData(MailboxDatum::Search(found)) => uids.extend(found),
                    Response::Done { tag, status, outcome } if *tag == id => {
                        let why = || format!("{:?}", outcome);
                        return match status {
                            Status::Ok => Ok(uids),
                            Status::No => Err(Error::No(why())),
                            _ => Err(Error::Bad(why())),
                        };
                    }
                    _ => {}
                }
            }
        })
        .await?;
        self.drain();
        Ok(uids)
    }

    /// Permanently remove these messages from the selected mailbox
    pub async fn delete_uids(&mut self, set: &str) -> GResult<()> {
        self.uid_store(set, "+FLAGS.SILENT (\\Deleted)").await?;
        if self.caps.uidplus {
            timed(async {
                let stream = self.s.uid_expunge(set).await?;
                stream.try_collect::<Vec<u32>>().await
            })
            .await?;
        } else {
            timed(async {
                let stream = self.s.expunge().await?;
                stream.try_collect::<Vec<u32>>().await
            })
            .await?;
        }
        self.drain();
        Ok(())
    }

    /// Move messages out of the selected mailbox (MOVE, else COPY + delete)
    pub async fn uid_move(&mut self, set: &str, dest: &str) -> GResult<()> {
        if self.caps.moves {
            timed(self.s.uid_mv(set, dest)).await?;
        } else {
            timed(self.s.uid_copy(set, dest)).await?;
            self.delete_uids(set).await?;
        }
        self.drain();
        Ok(())
    }

    pub async fn append(&mut self, mailbox: &str, flags: &str, raw: &[u8]) -> GResult<()> {
        timed(self.s.append(mailbox, Some(flags), None, raw)).await?;
        self.drain();
        Ok(())
    }

    pub async fn create(&mut self, mailbox: &str) -> GResult<()> {
        timed(self.s.create(mailbox)).await?;
        self.drain();
        Ok(())
    }

    pub async fn list(&mut self) -> GResult<Vec<super::mailboxes::ListedMailbox>> {
        use super::mailboxes::{ListedMailbox, SpecialUse};
        let names = timed(async {
            let stream = self.s.list(Some(""), Some("*")).await?;
            stream.try_collect::<Vec<_>>().await
        })
        .await?;
        self.drain();
        Ok(names
            .iter()
            .map(|n| {
                let mut m = ListedMailbox { name: n.name().to_string(), delimiter: n.delimiter().map(str::to_string), ..Default::default() };
                for a in n.attributes() {
                    match a {
                        NameAttribute::NoSelect => m.no_select = true,
                        NameAttribute::All => m.special = Some(SpecialUse::All),
                        NameAttribute::Archive => m.special = Some(SpecialUse::Archive),
                        NameAttribute::Drafts => m.special = Some(SpecialUse::Drafts),
                        NameAttribute::Flagged => m.special = Some(SpecialUse::Flagged),
                        NameAttribute::Junk => m.special = Some(SpecialUse::Junk),
                        NameAttribute::Sent => m.special = Some(SpecialUse::Sent),
                        NameAttribute::Trash => m.special = Some(SpecialUse::Trash),
                        NameAttribute::Extension(x) => {
                            let x = x.to_ascii_lowercase();
                            if x == "\\nonexistent" {
                                m.no_select = true;
                            } else if x == "\\spam" {
                                m.special = Some(SpecialUse::Junk);
                            }
                        }
                        _ => {}
                    }
                }
                m
            })
            .collect())
    }
}

/// Up to `size` logged-in connections per account, reused while fresh
pub struct Pool {
    idle: Mutex<Vec<Conn>>,
    permits: Arc<Semaphore>,
}

/// A connection on loan. Give it back with [`Lease::done`] after a clean
/// run; dropping it instead closes it (it may be mid-command after an error).
pub struct Lease {
    pub conn: Conn,
    _permit: OwnedSemaphorePermit,
}

impl Pool {
    pub fn new(size: usize) -> Pool {
        Pool { idle: Mutex::new(Vec::new()), permits: Arc::new(Semaphore::new(size)) }
    }

    pub async fn get(&self, cfg: &ImapConfig, password: &str) -> GResult<Lease> {
        let permit = self.permits.clone().acquire_owned().await.map_err(|_| transport("pool closed"))?;
        let pooled = {
            let mut idle = self.idle.lock().unwrap();
            idle.retain(|c| c.last_used.elapsed() < MAX_IDLE);
            idle.pop()
        };
        let conn = match pooled {
            Some(c) => c,
            None => connect(cfg, &cfg.imap_username, password).await?,
        };
        Ok(Lease { conn, _permit: permit })
    }

    pub fn done(&self, mut lease: Lease) {
        lease.conn.last_used = Instant::now();
        lease.conn.drain();
        self.idle.lock().unwrap().push(lease.conn);
    }
}
