//! What went wrong with a request, typed, so callers branch on `kind` and
//! `status` instead of matching words in the message.

use std::fmt;
use std::io;

/// Broad cause of a failed request
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    /// No route to the server: DNS, connection refused, reset or unreachable
    Offline,
    /// A configured timeout ran out (connect, global, or a read)
    Timeout,
    /// The TLS handshake or certificate check failed
    Tls,
    /// The client refused the URL itself (not http or https, with
    /// [`crate::Config::web_only`])
    Refused,
    /// A 4xx or 5xx status, with [`crate::Config::status_as_error`]
    Status,
    /// The response started but reading its body failed
    Body,
    /// Anything else (a bad URL, a protocol error, ...)
    Other,
}

/// A failed request. Its text is the underlying error's own text, unchanged
/// (ureq's, or the I/O error's while reading the body), and so is its source
/// chain: wrapping it adds types, not words.
#[derive(Debug)]
pub struct Error {
    pub kind: ErrorKind,
    /// The HTTP status, for [`ErrorKind::Status`]
    pub status: Option<u16>,
    repr: Repr,
}

#[derive(Debug)]
enum Repr {
    Ureq(ureq::Error),
    Io(io::Error),
    Message(&'static str),
}

impl Error {
    /// A transport error from ureq (the request, not the body)
    pub fn from_ureq(e: ureq::Error) -> Error {
        let (kind, status) = match &e {
            ureq::Error::StatusCode(s) => (ErrorKind::Status, Some(*s)),
            ureq::Error::Timeout(_) => (ErrorKind::Timeout, None),
            ureq::Error::HostNotFound | ureq::Error::ConnectionFailed => (ErrorKind::Offline, None),
            ureq::Error::Io(io) => (io_kind(io).unwrap_or(ErrorKind::Other), None),
            ureq::Error::Tls(_) | ureq::Error::TlsRequired | ureq::Error::Rustls(_) => (ErrorKind::Tls, None),
            _ => (ErrorKind::Other, None),
        };
        Error { kind, status, repr: Repr::Ureq(e) }
    }

    /// Reading the body failed
    pub fn body(e: io::Error) -> Error {
        Error { kind: ErrorKind::Body, status: None, repr: Repr::Io(e) }
    }

    /// The URL isn't http(s)
    pub fn refused() -> Error {
        Error { kind: ErrorKind::Refused, status: None, repr: Repr::Message("refused non-web URL") }
    }

    /// Worth trying again later: offline, a timeout, a body cut short, or a
    /// 408, 429 or 5xx status
    pub fn is_transient(&self) -> bool {
        match self.kind {
            ErrorKind::Offline | ErrorKind::Timeout | ErrorKind::Body => true,
            ErrorKind::Status => matches!(self.status, Some(408 | 429 | 500..=599)),
            _ => false,
        }
    }
}

/// An I/O error that says the network is down or slow
fn io_kind(e: &io::Error) -> Option<ErrorKind> {
    use io::ErrorKind as K;
    match e.kind() {
        K::TimedOut => Some(ErrorKind::Timeout),
        K::ConnectionRefused
        | K::ConnectionReset
        | K::ConnectionAborted
        | K::NotConnected
        | K::BrokenPipe
        | K::AddrNotAvailable
        | K::NetworkUnreachable
        | K::HostUnreachable
        | K::NetworkDown
        | K::UnexpectedEof => Some(ErrorKind::Offline),
        _ => None,
    }
}

impl From<ureq::Error> for Error {
    fn from(e: ureq::Error) -> Error {
        Error::from_ureq(e)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.repr {
            Repr::Ureq(e) => fmt::Display::fmt(e, f),
            Repr::Io(e) => fmt::Display::fmt(e, f),
            Repr::Message(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for Error {
    /// Transparent: the wrapped error's own source, so `{:#}` reads as it
    /// would without the wrapper
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match &self.repr {
            Repr::Ureq(e) => std::error::Error::source(e),
            Repr::Io(e) => std::error::Error::source(e),
            Repr::Message(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_and_chain_are_the_wrapped_errors() {
        let e = Error::from_ureq(ureq::Error::StatusCode(503));
        assert_eq!(e.to_string(), "http status: 503");
        assert_eq!((e.kind, e.status), (ErrorKind::Status, Some(503)));
        assert!(e.is_transient());
        let e = Error::from_ureq(ureq::Error::HostNotFound);
        assert_eq!((e.to_string().as_str(), e.kind), ("host not found", ErrorKind::Offline));
        let inner = io::Error::new(io::ErrorKind::ConnectionReset, "reset by peer");
        let e = Error::from_ureq(ureq::Error::Io(inner));
        assert_eq!((e.to_string().as_str(), e.kind), ("io: reset by peer", ErrorKind::Offline));
        assert!(std::error::Error::source(&e).is_none());
        let e = Error::body(io::Error::other("cut"));
        assert_eq!((e.to_string().as_str(), e.kind), ("cut", ErrorKind::Body));
        assert_eq!(Error::refused().to_string(), "refused non-web URL");
        assert!(!Error::refused().is_transient());
        assert!(!Error::from_ureq(ureq::Error::StatusCode(404)).is_transient());
    }
}
