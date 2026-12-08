//! The sign-in callback: a one-off HTTP listener on 127.0.0.1 at a port the system picks, which
//! the browser is sent back to (`http://127.0.0.1:<port>/auth/callback`) when the reader has
//! signed in (/siwc/token-sharing-open-source/sign-in: "Use an HTTP loopback callback on
//! 127.0.0.1 … only the port may vary … Do not substitute with localhost").
//!
//! It answers only `GET /auth/callback` whose `state` is this attempt's; anything else (a
//! favicon, a stale tab's callback, a stranger's guess) gets a short page and is otherwise
//! ignored. The browser's connection is held open while Folio finishes signing in, so the page
//! it shows says how it really went ([`Callback::finish`]). Nothing here is logged but the path.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const PATH: &str = "/auth/callback";

/// A listener for one sign-in attempt
pub struct Listener {
    listener: TcpListener,
    pub redirect_uri: String,
}

/// What came back to the callback with this attempt's state
pub struct Callback {
    /// The query's parameters (code, state, scope, client_id; or error, error_description)
    pub params: HashMap<String, String>,
    stream: TcpStream,
}

/// Why no callback came
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Wait {
    Cancelled,
    TimedOut,
    Failed(String),
}

impl Listener {
    /// Listen on 127.0.0.1 at a free port, before the browser is opened
    pub fn bind() -> std::io::Result<Listener> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let port = listener.local_addr()?.port();
        listener.set_nonblocking(true)?;
        Ok(Listener { listener, redirect_uri: format!("http://127.0.0.1:{port}{PATH}") })
    }

    /// Wait for the callback carrying `state`, until `cancel` is set or `timeout` passes.
    ///
    /// The accept loop never reads: each connection is read on its own thread, against a total
    /// deadline ([`HEAD_DEADLINE`]), so a slow or stalled local client can hold up neither the
    /// real callback nor Cancel and the timeout, which are checked every [`TICK`] (VERIFY-M5 M-1).
    pub fn wait(&self, state: &str, cancel: &AtomicBool, timeout: Duration) -> Result<Callback, Wait> {
        let start = Instant::now();
        let (tx, rx) = std::sync::mpsc::channel::<Callback>();
        let open = Arc::new(AtomicUsize::new(0));
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(Wait::Cancelled);
            }
            if start.elapsed() > timeout {
                return Err(Wait::TimedOut);
            }
            if let Ok(cb) = rx.try_recv() {
                return Ok(cb);
            }
            match self.listener.accept() {
                Ok((stream, _)) => {
                    // Too many at once: a flood, not a browser; dropped unanswered
                    if open.fetch_add(1, Ordering::SeqCst) >= MAX_OPEN {
                        open.fetch_sub(1, Ordering::SeqCst);
                        continue;
                    }
                    let (tx, mine, state) = (tx.clone(), open.clone(), state.to_string());
                    let spawned = std::thread::Builder::new().name("folio-callback".into()).spawn(move || {
                        if let Some(cb) = one(stream, &state) {
                            let _ = tx.send(cb);
                        }
                        mine.fetch_sub(1, Ordering::SeqCst);
                    });
                    if spawned.is_err() {
                        open.fetch_sub(1, Ordering::SeqCst);
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock || e.kind() == std::io::ErrorKind::Interrupted => {
                    std::thread::sleep(TICK);
                }
                Err(e) => return Err(Wait::Failed(format!("the sign-in listener failed ({})", e.kind()))),
            }
        }
    }
}

/// How often the wait looks at Cancel, the timeout and new connections
const TICK: Duration = Duration::from_millis(20);
/// A request's head must arrive whole within this (a browser sends it at once)
const HEAD_DEADLINE: Duration = Duration::from_secs(2);
/// Connections read at once; more are dropped
const MAX_OPEN: usize = 16;

/// One connection: the callback if it is this attempt's, else answered and dropped
fn one(mut stream: TcpStream, state: &str) -> Option<Callback> {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    let head = read_head(&mut stream, Instant::now() + HEAD_DEADLINE)?;
    let line = head.lines().next().unwrap_or("");
    let mut words = line.split(' ');
    let (method, target) = (words.next().unwrap_or(""), words.next().unwrap_or(""));
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    log::info!("sign-in: the callback listener got {method} {path}");
    if method != "GET" || path != PATH {
        respond(&mut stream, 404, &page(Page::NotHere));
        return None;
    }
    let params: HashMap<String, String> = url::form_urlencoded::parse(query.as_bytes()).into_owned().collect();
    if params.get("state").map(String::as_str) != Some(state) {
        // Not this attempt's (an old tab, or a forgery): this attempt carries on
        respond(&mut stream, 400, &page(Page::Stale));
        return None;
    }
    Some(Callback { params, stream })
}

/// The request's head (up to its blank line, at most 16 KB), all of it by `deadline`
fn read_head(s: &mut TcpStream, deadline: Instant) -> Option<String> {
    let mut buf = Vec::with_capacity(1024);
    let mut b = [0u8; 1024];
    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
        let left = deadline.checked_duration_since(Instant::now()).filter(|d| !d.is_zero())?;
        s.set_read_timeout(Some(left)).ok()?;
        let n = s.read(&mut b).ok()?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&b[..n]);
        if buf.len() > 16 << 10 {
            return None;
        }
    }
    String::from_utf8(buf).ok()
}

fn respond(s: &mut TcpStream, status: u16, html: &str) {
    let reason = match status {
        200 => "OK",
        404 => "Not Found",
        _ => "Bad Request",
    };
    let _ = write!(
        s,
        "HTTP/1.1 {status} {reason}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\nContent-Security-Policy: default-src 'none'; style-src 'unsafe-inline'\r\nConnection: close\r\n\r\n{html}",
        html.len()
    );
    let _ = s.flush();
}

impl Callback {
    /// Tell the browser how it went, and let it go: Ok(who) or Err(why), both shown on the page
    pub fn finish(mut self, outcome: Result<&str, &str>) {
        let html = match outcome {
            Ok(who) => page(Page::Done(who)),
            Err(why) => page(Page::Failed(why)),
        };
        respond(&mut self.stream, 200, &html);
    }
}

pub enum Page<'a> {
    /// Signed in, as this
    Done(&'a str),
    Failed(&'a str),
    Stale,
    NotHere,
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// The page the browser shows: Folio's colours, light or dark as the system is, no scripts, no
/// requests of its own
pub fn page(p: Page) -> String {
    let (title, body, ok) = match p {
        Page::Done("") => ("You\u{2019}re signed in".to_string(), "You can close this tab and go back to Folio.".to_string(), true),
        Page::Done(who) => ("You\u{2019}re signed in".to_string(), format!("Folio is signed in to ChatGPT as {}. You can close this tab and go back to Folio.", esc(who)), true),
        Page::Failed(why) => ("Sign-in didn\u{2019}t finish".to_string(), format!("{} Go back to Folio to try again. You can close this tab.", esc(why)), false),
        Page::Stale => ("This sign-in link is out of date".to_string(), "It doesn\u{2019}t belong to the sign-in Folio is waiting for. Go back to Folio and start again from there.".to_string(), false),
        Page::NotHere => ("Nothing here".to_string(), "This address only finishes signing in to Folio.".to_string(), false),
    };
    let mark = if ok {
        r#"<svg width="44" height="44" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="10"/><path d="m8 12.5 2.6 2.6L16.2 9.5"/></svg>"#
    } else {
        r#"<svg width="44" height="44" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" aria-hidden="true"><circle cx="12" cy="12" r="10"/><path d="M12 7.5v5.5"/><path d="M12 16.5h.01"/></svg>"#
    };
    format!(
        r#"<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>{title} · Folio</title><style>
:root{{--bg:#f7f5f1;--card:#fffefc;--ink:#1d1b18;--muted:#5d5850;--line:#e6e1d8;--mark:{accent}}}
@media (prefers-color-scheme:dark){{:root{{--bg:#1b1a18;--card:#242220;--ink:#ece8e1;--muted:#aaa397;--line:#36332e;--mark:{accent_dark}}}}}
*{{box-sizing:border-box}}body{{margin:0;min-height:100vh;display:flex;align-items:center;justify-content:center;background:var(--bg);color:var(--ink);font:16px/1.5 Inter,system-ui,-apple-system,"Segoe UI",sans-serif;padding:24px}}
main{{max-width:440px;width:100%;background:var(--card);border:1px solid var(--line);border-radius:16px;padding:36px 32px;text-align:center;box-shadow:0 10px 30px rgba(0,0,0,.06)}}
.mark{{color:var(--mark)}}h1{{font-size:21px;font-weight:600;margin:14px 0 8px;letter-spacing:-.01em}}p{{margin:0;color:var(--muted)}}.app{{margin-top:22px;font-size:13px;color:var(--muted);letter-spacing:.02em}}
</style></head><body><main><div class="mark">{mark}</div><h1>{title}</h1><p>{body}</p><div class="app">Folio</div></main></body></html>"#,
        accent = if ok { "#2f7d4f" } else { "#b4532a" },
        accent_dark = if ok { "#6cc28f" } else { "#e58b62" },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn get(uri: &str, path: &str) -> String {
        let port = uri.trim_start_matches("http://127.0.0.1:").split('/').next().unwrap();
        let mut s = TcpStream::connect(("127.0.0.1", port.parse::<u16>().unwrap())).unwrap();
        write!(s, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        out
    }

    #[test]
    fn the_callback_with_this_state_is_held_and_the_rest_answered() {
        let l = Listener::bind().unwrap();
        assert!(l.redirect_uri.starts_with("http://127.0.0.1:") && l.redirect_uri.ends_with("/auth/callback"));
        let uri = l.redirect_uri.clone();
        let other = std::thread::spawn(move || {
            let a = get(&uri, "/favicon.ico");
            let b = get(&uri, "/auth/callback?code=x&state=forged");
            let c = get(&uri, "/auth/callback?code=the%20code&state=s-1&client_id=oaiapp_1");
            (a, b, c)
        });
        let cb = l.wait("s-1", &AtomicBool::new(false), Duration::from_secs(10)).unwrap();
        assert_eq!(cb.params.get("code").map(String::as_str), Some("the code"));
        assert_eq!(cb.params.get("client_id").map(String::as_str), Some("oaiapp_1"));
        cb.finish(Ok("reader@example.com"));
        let (a, b, c) = other.join().unwrap();
        assert!(a.starts_with("HTTP/1.1 404"));
        assert!(b.starts_with("HTTP/1.1 400") && b.contains("out of date"));
        assert!(c.starts_with("HTTP/1.1 200") && c.contains("You\u{2019}re signed in") && c.contains("reader@example.com"), "{c}");
        assert!(c.contains("no-store"));
    }

    #[test]
    fn waiting_ends_on_cancel_and_on_timeout() {
        let l = Listener::bind().unwrap();
        assert_eq!(l.wait("s", &AtomicBool::new(false), Duration::from_millis(150)).err(), Some(Wait::TimedOut));
        let cancel = Arc::new(AtomicBool::new(false));
        let c = cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            c.store(true, Ordering::Relaxed);
        });
        let t = Instant::now();
        assert_eq!(l.wait("s", &cancel, Duration::from_secs(30)).err(), Some(Wait::Cancelled));
        assert!(t.elapsed() < Duration::from_secs(2));
    }

    /// Slow local clients (one byte now and then, or nothing at all) hold up neither the real
    /// callback nor Cancel (VERIFY-M5 M-1)
    #[test]
    fn slow_clients_stall_nothing() {
        let l = Listener::bind().unwrap();
        let port: u16 = l.redirect_uri.trim_start_matches("http://127.0.0.1:").split('/').next().unwrap().parse().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let mut lorises = Vec::new();
        for _ in 0..4 {
            let stop = stop.clone();
            lorises.push(std::thread::spawn(move || {
                let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
                let _ = s.write_all(b"GET /auth/callback?state=s HTTP/1.1\r\n");
                while !stop.load(Ordering::Relaxed) {
                    let _ = s.write_all(b"X");
                    std::thread::sleep(Duration::from_millis(300));
                }
            }));
        }
        std::thread::sleep(Duration::from_millis(100));
        // The real callback, behind the slow ones, comes through at once
        let uri = l.redirect_uri.clone();
        let real = std::thread::spawn(move || get(&uri, "/auth/callback?code=c&state=s"));
        let t = Instant::now();
        let cb = l.wait("s", &AtomicBool::new(false), Duration::from_secs(30)).unwrap();
        assert!(t.elapsed() < Duration::from_millis(500), "the callback waited {:?}", t.elapsed());
        cb.finish(Ok(""));
        assert!(real.join().unwrap().starts_with("HTTP/1.1 200"));
        // Cancel takes effect within ~100 ms while slow clients are connected
        let l = Listener::bind().unwrap();
        let port2: u16 = l.redirect_uri.trim_start_matches("http://127.0.0.1:").split('/').next().unwrap().parse().unwrap();
        let held: Vec<TcpStream> = (0..4).map(|_| TcpStream::connect(("127.0.0.1", port2)).unwrap()).collect();
        let cancel = Arc::new(AtomicBool::new(false));
        let c = cancel.clone();
        let set = Arc::new(std::sync::Mutex::new(None));
        let s2 = set.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            *s2.lock().unwrap() = Some(Instant::now());
            c.store(true, Ordering::Relaxed);
        });
        assert_eq!(l.wait("s", &cancel, Duration::from_secs(30)).err(), Some(Wait::Cancelled));
        let lag = set.lock().unwrap().unwrap().elapsed();
        assert!(lag < Duration::from_millis(100), "Cancel took {lag:?}");
        // And the timeout too
        let l = Listener::bind().unwrap();
        let port3: u16 = l.redirect_uri.trim_start_matches("http://127.0.0.1:").split('/').next().unwrap().parse().unwrap();
        let _held3: Vec<TcpStream> = (0..4).map(|_| TcpStream::connect(("127.0.0.1", port3)).unwrap()).collect();
        let t = Instant::now();
        assert_eq!(l.wait("s", &AtomicBool::new(false), Duration::from_millis(400)).err(), Some(Wait::TimedOut));
        assert!(t.elapsed() < Duration::from_millis(500), "the timeout fired at {:?}", t.elapsed());
        drop(held);
        stop.store(true, Ordering::Relaxed);
        for t in lorises {
            t.join().unwrap();
        }
    }

    #[test]
    fn pages_escape_what_they_show() {
        let p = page(Page::Failed("<script>x</script>"));
        assert!(!p.contains("<script>") && p.contains("&lt;script&gt;"));
    }
}
