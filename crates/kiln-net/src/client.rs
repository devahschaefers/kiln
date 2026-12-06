//! A blocking HTTP client: one ureq agent, configured once.

use crate::error::Error;
use std::io::Read;
use std::time::{Duration, SystemTime};

/// How a [`Client`] behaves. Every field has a default; apps override the
/// ones they need with struct-update syntax.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// The whole request, connect to last byte. Default 30 s. `None`: no limit.
    pub timeout: Option<Duration>,
    /// Connecting alone. Default `None` (only `timeout` applies).
    pub connect_timeout: Option<Duration>,
    /// Longest body [`Client::get`] reads; the rest is left unread. Default 32 MiB.
    pub max_body: u64,
    /// The `User-Agent` on every request. Default `None`: ureq's own.
    pub user_agent: Option<String>,
    /// Refuse URLs that aren't http(s) before sending anything
    /// ([`crate::ErrorKind::Refused`]). Default true.
    pub web_only: bool,
    /// A 4xx or 5xx is an [`Error`] ([`crate::ErrorKind::Status`]) instead
    /// of a [`Response`]. Default false: statuses come back as responses and
    /// the caller decides what a 404 or a 429 means.
    pub status_as_error: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            timeout: Some(Duration::from_secs(30)),
            connect_timeout: None,
            max_body: 32 * 1024 * 1024,
            user_agent: None,
            web_only: true,
            status_as_error: false,
        }
    }
}

/// A configured HTTP client. Cheap to clone; clones share connections.
#[derive(Clone)]
pub struct Client {
    agent: ureq::Agent,
    config: Config,
}

/// A whole response, whatever its status
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    /// At most [`Config::max_body`] bytes
    pub body: Vec<u8>,
    retry_after: Option<String>,
}

/// A response whose body is read as it arrives (downloads to a file)
pub struct Stream {
    pub status: u16,
    retry_after: Option<String>,
    body: ureq::Body,
}

impl Client {
    pub fn new(config: Config) -> Client {
        let mut b = ureq::Agent::config_builder().http_status_as_error(config.status_as_error);
        if config.timeout.is_some() {
            b = b.timeout_global(config.timeout);
        }
        if config.connect_timeout.is_some() {
            b = b.timeout_connect(config.connect_timeout);
        }
        if let Some(ua) = &config.user_agent {
            b = b.user_agent(ua.as_str());
        }
        Client { agent: b.build().into(), config }
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    /// GET `url` with these extra headers, and read the body (up to
    /// [`Config::max_body`])
    pub fn get(&self, url: &str, headers: &[(&str, &str)]) -> Result<Response, Error> {
        let mut res = self.call(url, headers)?;
        let status = res.status().as_u16();
        let retry_after = retry_after_of(&res);
        let mut body = Vec::new();
        res.body_mut().as_reader().take(self.config.max_body).read_to_end(&mut body).map_err(Error::body)?;
        Ok(Response { status, body, retry_after })
    }

    /// GET `url` and hand back the body unread, with no size limit
    pub fn stream(&self, url: &str, headers: &[(&str, &str)]) -> Result<Stream, Error> {
        let res = self.call(url, headers)?;
        let status = res.status().as_u16();
        let retry_after = retry_after_of(&res);
        Ok(Stream { status, retry_after, body: res.into_body() })
    }

    fn call(&self, url: &str, headers: &[(&str, &str)]) -> Result<ureq::http::Response<ureq::Body>, Error> {
        if self.config.web_only && !is_web(url) {
            return Err(Error::refused());
        }
        let mut req = self.agent.get(url);
        for (k, v) in headers {
            req = req.header(*k, *v);
        }
        Ok(req.call()?)
    }
}

/// http:// or https://, in any case
pub(crate) fn is_web(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.starts_with("https://") || lower.starts_with("http://")
}

fn retry_after_of(res: &ureq::http::Response<ureq::Body>) -> Option<String> {
    res.headers().get("retry-after").and_then(|v| v.to_str().ok()).map(str::to_string)
}

macro_rules! retry_after_methods {
    () => {
        /// 2xx
        pub fn is_success(&self) -> bool {
            (200..300).contains(&self.status)
        }

        /// The `Retry-After` header as sent
        pub fn retry_after_header(&self) -> Option<&str> {
            self.retry_after.as_deref()
        }

        /// `Retry-After` in its seconds form only (an HTTP-date is `None`)
        pub fn retry_after_secs(&self) -> Option<u64> {
            self.retry_after.as_deref().and_then(crate::retry_after::seconds)
        }

        /// `Retry-After` in either form, as a wait from `now`
        pub fn retry_after(&self, now: SystemTime) -> Option<Duration> {
            self.retry_after.as_deref().and_then(|v| crate::retry_after::parse(v, now))
        }
    };
}

impl Response {
    retry_after_methods!();

    /// A response with this status and body (fakes and tests)
    pub fn new(status: u16, body: Vec<u8>) -> Response {
        Response { status, body, retry_after: None }
    }

    /// The same response with a `Retry-After` header
    pub fn with_retry_after(mut self, value: impl Into<String>) -> Response {
        self.retry_after = Some(value.into());
        self
    }
}

impl Stream {
    retry_after_methods!();

    /// The body, borrowed
    pub fn reader(&mut self) -> impl Read + '_ {
        self.body.as_reader()
    }

    /// The body, owned (to hand to another thread)
    pub fn into_reader(self) -> impl Read + Send + 'static {
        self.body.into_reader()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ErrorKind;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    /// A one-shot local server: answers each connection with `reply`, and
    /// sends back the request head it got
    fn serve(replies: Vec<&'static [u8]>) -> (String, std::sync::mpsc::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for reply in replies {
                let (mut sock, _) = listener.accept().unwrap();
                let mut head = String::new();
                let mut r = BufReader::new(sock.try_clone().unwrap());
                loop {
                    let mut line = String::new();
                    if r.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                        break;
                    }
                    head.push_str(&line);
                }
                sock.write_all(reply).unwrap();
                let _ = tx.send(head);
            }
        });
        (base, rx)
    }

    #[test]
    fn statuses_come_back_as_responses() {
        let (base, heads) = serve(vec![
            b"HTTP/1.1 429 Too Many\r\nRetry-After: 7\r\nContent-Length: 2\r\nConnection: close\r\n\r\nno",
            b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\nConnection: close\r\n\r\n0123456789",
        ]);
        let c = Client::new(Config { max_body: 4, user_agent: Some("Kiln/1".into()), ..Config::default() });
        let r = c.get(&format!("{base}/a?q=1"), &[("X-One", "1")]).unwrap();
        assert_eq!((r.status, r.body.as_slice(), r.retry_after_secs()), (429, &b"no"[..], Some(7)));
        assert!(!r.is_success());
        let head = heads.recv().unwrap().to_ascii_lowercase();
        assert!(head.starts_with("get /a?q=1 "), "{head}");
        assert!(head.contains("user-agent: kiln/1") && head.contains("x-one: 1"), "{head}");
        // The body stops at max_body
        let r = c.get(&format!("{base}/b"), &[]).unwrap();
        assert_eq!((r.status, r.body.as_slice(), r.retry_after_secs()), (200, &b"0123"[..], None));
    }

    #[test]
    fn statuses_as_errors_keep_ureqs_words() {
        let (base, _heads) = serve(vec![b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"]);
        let c = Client::new(Config { status_as_error: true, ..Config::default() });
        let e = c.get(&format!("{base}/x"), &[]).err().unwrap();
        assert_eq!((e.kind, e.status, e.to_string().as_str()), (ErrorKind::Status, Some(404), "http status: 404"));
    }

    #[test]
    fn only_web_urls_unless_asked() {
        let c = Client::new(Config::default());
        let e = c.get("file:///etc/hosts", &[]).err().unwrap();
        assert_eq!((e.kind, e.to_string().as_str()), (ErrorKind::Refused, "refused non-web URL"));
        assert!(is_web("HTTPS://x") && is_web("http://x") && !is_web("ftp://x") && !is_web("data:,x"));
        let c = Client::new(Config { web_only: false, ..Config::default() });
        assert_ne!(c.get("file:///etc/hosts", &[]).err().unwrap().kind, ErrorKind::Refused);
    }

    #[test]
    fn a_refused_connection_is_offline() {
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let c = Client::new(Config::default());
        let e = c.get(&format!("http://127.0.0.1:{port}/"), &[]).err().unwrap();
        assert_eq!(e.kind, ErrorKind::Offline, "{e}");
        assert!(e.is_transient());
    }

    #[test]
    fn streams_read_everything() {
        let (base, _heads) =
            serve(vec![b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\nConnection: close\r\n\r\n0123456789"]);
        let c = Client::new(Config { max_body: 1, timeout: None, ..Config::default() });
        let mut s = c.stream(&format!("{base}/f"), &[]).unwrap();
        let mut out = Vec::new();
        std::io::copy(&mut s.reader(), &mut out).unwrap();
        assert_eq!((s.status, out.as_slice()), (200, &b"0123456789"[..]));
    }

    #[test]
    fn retry_after_both_forms() {
        let r = Response::new(503, vec![]).with_retry_after("Thu, 01 Jan 1970 00:01:00 GMT");
        assert_eq!(r.retry_after_secs(), None);
        assert_eq!(r.retry_after(SystemTime::UNIX_EPOCH), Some(Duration::from_secs(60)));
        assert_eq!(r.retry_after_header(), Some("Thu, 01 Jan 1970 00:01:00 GMT"));
    }

    /// The same failures through a bare ureq agent and through Client read
    /// the same, word for word (apps match on these words)
    #[test]
    fn error_text_is_ureqs() {
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let (base, _heads) = serve(vec![b"HTTP/1.1 503 Busy\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"; 2]);
        let cases = [
            format!("http://127.0.0.1:{port}/refused"),
            format!("{base}/busy"),
            format!("{base}/busy"),
            "http://".to_string(),
            "ftp://example.invalid/x".to_string(),
        ];
        for status_as_error in [true, false] {
            let agent: ureq::Agent = ureq::Agent::config_builder()
                .http_status_as_error(status_as_error)
                .timeout_global(Some(Duration::from_secs(5)))
                .build()
                .into();
            let client = Client::new(Config {
                status_as_error,
                web_only: false,
                timeout: Some(Duration::from_secs(5)),
                ..Config::default()
            });
            for (i, url) in cases.iter().enumerate() {
                // The two 503s: one each way
                if (i == 1 && !status_as_error) || (i == 2 && status_as_error) {
                    continue;
                }
                let raw = agent.get(url).call().err().map(|e| e.to_string());
                let ours = client.get(url, &[]).err().map(|e| e.to_string());
                assert_eq!(ours, raw, "{url} (status_as_error {status_as_error})");
                if status_as_error && i == 1 {
                    assert_eq!(ours.as_deref(), Some("http status: 503"));
                }
            }
        }
    }
}
