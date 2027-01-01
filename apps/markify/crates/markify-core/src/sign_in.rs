//! Signing in to Spotify in the browser: the sign-in librespot's own
//! program offers (`librespot --enable-oauth`), with the same client and
//! scopes, but without a terminal, and one that ends: after [`PATIENCE`],
//! when it's cancelled, or when Spotify or the owner says no.
//!
//! The browser opens Spotify's page (OAuth with PKCE). Spotify sends it
//! back to a port on this Mac with a code, the code buys a token, and
//! librespot logs in with that and keeps its own reusable credentials. They
//! go to a folder of their own first (`staged`): until [`run`] returns Ok,
//! nothing of an earlier sign-in has changed.
//!
//! Neither the page's address, nor the code, nor the token is ever logged.

use crate::session::Closer;
use anyhow::{anyhow, Context, Result};
use librespot_core::authentication::Credentials;
use librespot_core::cache::Cache;
use oauth2::basic::BasicClient;
pub use oauth2::PkceCodeVerifier;
use oauth2::{AuthUrl, AuthorizationCode, ClientId, CsrfToken, PkceCodeChallenge, RedirectUrl, Scope, TokenResponse, TokenUrl};
use std::future::Future;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::Path;
use std::pin::Pin;
use std::time::{Duration, Instant};

/// How long the owner has in the browser
pub const PATIENCE: Duration = Duration::from_secs(10 * 60);
/// How long Spotify has to answer once they're back
const ANSWERS: Duration = Duration::from_secs(45);
/// The port librespot's program uses; any other does too if it's taken
const PORT: u16 = 5588;
/// How long one connection to the port has to say what it wants
const SAYS: Duration = Duration::from_millis(1_500);
const LOOK_AGAIN: Duration = Duration::from_millis(40);

const AUTHORIZE: &str = "https://accounts.spotify.com/authorize";
const TOKEN: &str = "https://accounts.spotify.com/api/token";

/// What librespot's program asks for
const SCOPES: [&str; 26] = [
    "app-remote-control",
    "playlist-modify",
    "playlist-modify-private",
    "playlist-modify-public",
    "playlist-read",
    "playlist-read-collaborative",
    "playlist-read-private",
    "streaming",
    "ugc-image-upload",
    "user-follow-modify",
    "user-follow-read",
    "user-library-modify",
    "user-library-read",
    "user-modify",
    "user-modify-playback-state",
    "user-modify-private",
    "user-personalized",
    "user-read-birthdate",
    "user-read-currently-playing",
    "user-read-email",
    "user-read-play-history",
    "user-read-playback-position",
    "user-read-playback-state",
    "user-read-private",
    "user-read-recently-played",
    "user-top-read",
];

/// Why nobody is signed in
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SignInError {
    Cancelled,
    /// The owner didn't finish in the browser
    TimedOut,
    /// They, or Spotify, said no there
    Denied,
    /// No way to open the browser, or to hear back from it
    Browser(String),
    /// Spotify couldn't be reached, or didn't take it
    Spotify(String),
}

impl std::error::Error for SignInError {}

impl std::fmt::Display for SignInError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            SignInError::Cancelled => write!(f, "Sign-in cancelled"),
            SignInError::TimedOut => write!(f, "The sign-in wasn't finished in the browser"),
            SignInError::Denied => write!(f, "Spotify didn't allow the sign-in"),
            SignInError::Browser(why) => write!(f, "Couldn't open the browser ({why})"),
            SignInError::Spotify(_) => write!(f, "Couldn't sign in to Spotify"),
        }
    }
}

pub type Answer<'a, T> = Pin<Box<dyn Future<Output = Result<T>> + Send + 'a>>;

/// Spotify's side of a sign-in (pretended in tests and fixture runs)
pub trait Accounts: Send + Sync {
    /// The code the browser came back with, for an access token
    fn exchange(&self, code: String, verifier: PkceCodeVerifier, redirect: String) -> Answer<'_, String>;
    /// Log in with the token and leave reusable credentials in `staged`
    fn log_in<'a>(&'a self, token: String, staged: &'a Path) -> Answer<'a, ()>;
}

/// The real one
pub struct Spotify;

impl Accounts for Spotify {
    fn exchange(&self, code: String, verifier: PkceCodeVerifier, redirect: String) -> Answer<'_, String> {
        Box::pin(async move {
            // (No redirects: what's sent is for this address alone)
            let http = oauth2::reqwest::ClientBuilder::new().redirect(oauth2::reqwest::redirect::Policy::none()).timeout(ANSWERS).build()?;
            let client = BasicClient::new(ClientId::new(client_id())).set_token_uri(TokenUrl::new(TOKEN.into())?).set_redirect_uri(RedirectUrl::new(redirect)?);
            let answer = client.exchange_code(AuthorizationCode::new(code)).set_pkce_verifier(verifier).request_async(&http).await;
            match answer {
                Ok(token) => Ok(token.access_token().secret().clone()),
                // Not the whole error: it can quote the answer
                Err(oauth2::RequestTokenError::ServerResponse(r)) => Err(anyhow!("Spotify refused the code: {}", r.error())),
                Err(oauth2::RequestTokenError::Request(_)) => Err(anyhow!("error trying to connect to accounts.spotify.com")),
                Err(_) => Err(anyhow!("Spotify's answer couldn't be read")),
            }
        })
    }

    fn log_in<'a>(&'a self, token: String, staged: &'a Path) -> Answer<'a, ()> {
        Box::pin(async move {
            let cache = Cache::new(Some(staged), None, None, None).map_err(|e| anyhow!("opening librespot's cache: {e}"))?;
            let session = librespot_core::Session::new(librespot_core::SessionConfig::default(), Some(cache));
            let logged_in = session.connect(Credentials::with_access_token(token), true).await;
            session.shutdown();
            logged_in.map_err(|e| anyhow!("logging in to Spotify: {e}"))
        })
    }
}

fn client_id() -> String {
    librespot_core::SessionConfig::default().client_id
}

/// Sign in: `open` gets Spotify's page to show in the browser. Blocks until
/// it's over, one way or another, at most `patience` and a little. On
/// success `staged/credentials.json` is there; otherwise `staged` is gone.
pub fn run(spotify: &dyn Accounts, open: impl FnOnce(&str) -> Result<()>, staged: &Path, cancel: &Closer, patience: Duration) -> Result<(), SignInError> {
    let result = signed_in(spotify, open, staged, cancel, patience);
    if let Err(e) = &result {
        let _ = std::fs::remove_dir_all(staged);
        if let SignInError::Spotify(why) = e {
            log::warn!("[sign-in] {why}");
        }
        log::info!("[sign-in] not signed in: {e}");
    }
    result
}

fn signed_in(spotify: &dyn Accounts, open: impl FnOnce(&str) -> Result<()>, staged: &Path, cancel: &Closer, patience: Duration) -> Result<(), SignInError> {
    let browser = |e: anyhow::Error| SignInError::Browser(format!("{e:#}"));
    let listener = listen().map_err(browser)?;
    let port = listener.local_addr().map_err(|e| browser(e.into()))?.port();
    let redirect = format!("http://127.0.0.1:{port}/login");
    let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
    let (page, state) = page(&redirect, challenge).map_err(browser)?;
    open(&page).map_err(browser)?;
    let code = wait_for_code(&listener, state.secret(), cancel, Instant::now() + patience)?;
    // The port is done with: a second sign-in may want it
    drop(listener);

    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(1).thread_name("markify-sign-in").enable_all().build();
    let runtime = runtime.map_err(|e| SignInError::Spotify(e.to_string()))?;
    let work = async {
        let _ = std::fs::remove_dir_all(staged);
        private_dir(staged).context("a folder for the sign-in")?;
        let token = spotify.exchange(code, verifier, redirect).await?;
        spotify.log_in(token, staged).await?;
        anyhow::ensure!(staged.join("credentials.json").metadata().is_ok_and(|m| m.len() > 0), "librespot kept no credentials");
        Ok(())
    };
    let done = runtime.block_on(async { tokio::time::timeout(ANSWERS, cancel.unless_closed(work)).await });
    runtime.shutdown_background();
    match done {
        _ if cancel.is_closed() => Err(SignInError::Cancelled),
        Ok(Ok(())) => Ok(()),
        Ok(Err(e)) => Err(SignInError::Spotify(format!("{e:#}"))),
        Err(_) => Err(SignInError::Spotify("no answer: timed out".into())),
    }
}

/// Only the owner can look into it
fn private_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Only this Mac can connect
fn listen() -> Result<TcpListener> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, PORT)).or_else(|_| TcpListener::bind((Ipv4Addr::LOCALHOST, 0)))?;
    listener.set_nonblocking(true)?;
    Ok(listener)
}

fn page(redirect: &str, challenge: PkceCodeChallenge) -> Result<(String, CsrfToken)> {
    let client = BasicClient::new(ClientId::new(client_id())).set_auth_uri(AuthUrl::new(AUTHORIZE.into())?).set_redirect_uri(RedirectUrl::new(redirect.into())?);
    let scopes = SCOPES.iter().map(|s| Scope::new(s.to_string()));
    let (url, state) = client.authorize_url(CsrfToken::new_random).add_scopes(scopes).set_pkce_challenge(challenge).url();
    Ok((url.to_string(), state))
}

/// Anything may knock on the port (the browser asks for an icon, too); only
/// an answer to this very sign-in (`state`) counts
fn wait_for_code(listener: &TcpListener, state: &str, cancel: &Closer, until: Instant) -> Result<String, SignInError> {
    loop {
        if cancel.is_closed() {
            return Err(SignInError::Cancelled);
        }
        if Instant::now() >= until {
            return Err(SignInError::TimedOut);
        }
        let Ok((mut browser, _)) = listener.accept() else {
            std::thread::sleep(LOOK_AGAIN);
            continue;
        };
        match asked(&mut browser).as_deref().and_then(|path| answer_in(path, state)) {
            Some(Ok(code)) => {
                reply(&mut browser, "200 OK", "Signed in", "You can close this page and go back to Markify.");
                return Ok(code);
            }
            Some(Err(())) => {
                reply(&mut browser, "200 OK", "Not signed in", "You can close this page and go back to Markify.");
                return Err(SignInError::Denied);
            }
            None => reply(&mut browser, "404 Not Found", "Nothing here", ""),
        }
    }
}

/// The path a request asks for
fn asked(browser: &mut TcpStream) -> Option<String> {
    browser.set_nonblocking(false).ok()?;
    let until = Instant::now() + SAYS;
    let mut head = Vec::new();
    let mut part = [0; 2048];
    while !head.windows(2).any(|w| w == b"\r\n") {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() || head.len() > 16 * 1024 {
            return None;
        }
        browser.set_read_timeout(Some(left)).ok()?;
        match browser.read(&mut part) {
            Ok(n) if n > 0 => head.extend_from_slice(&part[..n]),
            _ => return None,
        }
    }
    let line = String::from_utf8_lossy(&head);
    let mut words = line.lines().next()?.split(' ');
    (words.next() == Some("GET")).then(|| words.next().map(str::to_string)).flatten()
}

/// The code (or a no) in the address Spotify sent the browser to; None when
/// it's not an answer to this sign-in
fn answer_in(path: &str, state: &str) -> Option<Result<String, ()>> {
    let url = oauth2::url::Url::parse("http://127.0.0.1").ok()?.join(path).ok()?;
    let value = |name: &str| url.query_pairs().find(|(k, _)| k == name).map(|(_, v)| v.into_owned());
    if url.path() != "/login" || value("state").as_deref() != Some(state) {
        return None;
    }
    match (value("code").filter(|c| !c.is_empty()), value("error")) {
        (Some(code), None) => Some(Ok(code)),
        (_, Some(_)) => Some(Err(())),
        (None, None) => None,
    }
}

fn reply(browser: &mut TcpStream, status: &str, title: &str, text: &str) {
    let body = format!(
        "<!doctype html><meta charset=\"utf-8\"><title>Markify</title><style>body{{font:16px -apple-system,sans-serif;background:#121212;color:#eee;display:grid;place-content:center;height:90vh;text-align:center}}p{{color:#aaa}}</style><h1>{title}</h1><p>{text}</p>"
    );
    let _ = browser.set_write_timeout(Some(SAYS));
    // The address in the bar holds the code: no cache, no referrer
    let head = format!("HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n", body.len());
    let _ = browser.write_all(head.as_bytes()).and_then(|_| browser.write_all(body.as_bytes()));
}

/// Whether the credentials in both folders are for one and the same account
/// (false when either doesn't say). Read by librespot, and only compared.
pub fn same_account(a: &Path, b: &Path) -> bool {
    let name = |dir: &Path| Cache::new(Some(dir), None, None, None).ok()?.credentials()?.username.filter(|n| !n.is_empty());
    matches!((name(a), name(b)), (Some(a), Some(b)) if a == b)
}

/// A browser and a Spotify that are neither, for fixture runs and tests.
/// Nothing leaves this Mac.
pub mod pretend {
    use super::*;

    /// What the browser comes back with
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum BrowserAnswer {
        Yes,
        No,
        /// Nothing: its page is left open
        None,
    }

    impl BrowserAnswer {
        pub fn named(name: &str) -> BrowserAnswer {
            match name {
                "yes" => BrowserAnswer::Yes,
                "no" => BrowserAnswer::No,
                _ => BrowserAnswer::None,
            }
        }
    }

    /// Follow `page` as a browser would, straight to where it sends one back
    pub fn visit(page: &str, answer: BrowserAnswer) -> Result<()> {
        let url = oauth2::url::Url::parse(page)?;
        let of = |name: &str| url.query_pairs().find(|(k, _)| k == name).map(|(_, v)| v.into_owned()).unwrap_or_default();
        let port = oauth2::url::Url::parse(&of("redirect_uri"))?.port().context("no port")?;
        let said = match answer {
            BrowserAnswer::Yes => "code=pretend",
            BrowserAnswer::No => "error=access_denied",
            BrowserAnswer::None => return Ok(()),
        };
        let mut connection = TcpStream::connect((Ipv4Addr::LOCALHOST, port))?;
        write!(connection, "GET /login?{said}&state={} HTTP/1.1\r\n\r\n", of("state"))?;
        Ok(())
    }

    /// Takes any code, and leaves a credentials file that says nothing
    pub struct Accounts;

    impl super::Accounts for Accounts {
        fn exchange(&self, _: String, _: PkceCodeVerifier, _: String) -> Answer<'_, String> {
            Box::pin(async { Ok(String::new()) })
        }
        fn log_in<'a>(&'a self, _: String, staged: &'a Path) -> Answer<'a, ()> {
            Box::pin(async move { Ok(std::fs::write(staged.join("credentials.json"), b"{}")?) })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// Takes one code, and leaves a file as librespot would
    #[derive(Default)]
    struct Pretend {
        refuses: bool,
        hangs: bool,
        codes: Mutex<Vec<String>>,
    }

    impl Accounts for Pretend {
        fn exchange(&self, code: String, verifier: PkceCodeVerifier, redirect: String) -> Answer<'_, String> {
            assert!(verifier.secret().len() >= 43 && redirect.starts_with("http://127.0.0.1:"));
            self.codes.lock().unwrap().push(code);
            Box::pin(async {
                if self.hangs {
                    std::future::pending::<()>().await;
                }
                anyhow::ensure!(!self.refuses, "error trying to connect");
                Ok("token".into())
            })
        }
        fn log_in<'a>(&'a self, token: String, staged: &'a Path) -> Answer<'a, ()> {
            Box::pin(async move {
                assert_eq!(token, "token");
                std::fs::write(staged.join("credentials.json"), b"{}")?;
                Ok(())
            })
        }
    }

    /// What the browser does with the page's address
    fn visit(page: &str, paths: impl Fn(&str) -> Vec<String> + Send + 'static) -> std::thread::JoinHandle<Vec<String>> {
        let url = oauth2::url::Url::parse(page).unwrap();
        let of = |name: &str| url.query_pairs().find(|(k, _)| k == name).unwrap().1.into_owned();
        assert_eq!(url.host_str(), Some("accounts.spotify.com"));
        assert_eq!((of("response_type").as_str(), of("code_challenge_method").as_str()), ("code", "S256"));
        assert!(of("scope").split(' ').any(|s| s == "streaming"));
        let (state, redirect) = (of("state"), oauth2::url::Url::parse(&of("redirect_uri")).unwrap());
        assert_eq!(redirect.path(), "/login");
        let port = redirect.port().unwrap();
        std::thread::spawn(move || {
            let get = |path: String| {
                let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
                write!(s, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").unwrap();
                let mut answer = String::new();
                let _ = s.read_to_string(&mut answer);
                answer
            };
            paths(&state).into_iter().map(get).collect()
        })
    }

    fn sign_in(spotify: &Pretend, staged: &Path, cancel: &Closer, patience: Duration, paths: impl Fn(&str) -> Vec<String> + Send + 'static) -> (Result<(), SignInError>, Vec<String>) {
        let browser = Arc::new(Mutex::new(None));
        let opened = browser.clone();
        let result = run(
            spotify,
            move |page| {
                *opened.lock().unwrap() = Some(visit(page, paths));
                Ok(())
            },
            staged,
            cancel,
            patience,
        );
        let answers = browser.lock().unwrap().take().unwrap().join().unwrap();
        (result, answers)
    }

    const SOON: Duration = Duration::from_secs(5);

    #[test]
    fn the_browsers_answer_signs_in() {
        let dir = tempfile::tempdir().unwrap();
        let staged = dir.path().join("staged");
        let spotify = Pretend::default();
        let (result, answers) = sign_in(&spotify, &staged, &Closer::default(), SOON, |state| {
            // Other things that knock first don't count
            vec![
                "/favicon.ico".into(),
                "/login?code=planted&state=another".into(),
                "/login?code=planted".into(),
                format!("/login?code=the%2Fcode&state={state}"),
            ]
        });
        assert_eq!(result, Ok(()));
        assert_eq!(*spotify.codes.lock().unwrap(), ["the/code"]);
        assert!(staged.join("credentials.json").exists());
        assert!(answers[0].starts_with("HTTP/1.1 404") && answers[1].starts_with("HTTP/1.1 404"));
        assert!(answers[3].contains("Signed in") && !answers[3].contains("the/code"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(staged.metadata().unwrap().permissions().mode() & 0o777, 0o700);
        }
    }

    #[test]
    fn a_no_a_failure_and_running_out_of_time_leave_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let staged = dir.path().join("staged");
        let (no, _) = sign_in(&Pretend::default(), &staged, &Closer::default(), SOON, |state| vec![format!("/login?error=access_denied&state={state}")]);
        assert_eq!(no, Err(SignInError::Denied));
        let failing = Pretend { refuses: true, ..Default::default() };
        let (failed, _) = sign_in(&failing, &staged, &Closer::default(), SOON, |state| vec![format!("/login?code=c&state={state}")]);
        assert!(matches!(failed, Err(SignInError::Spotify(_))));
        let (late, _) = sign_in(&Pretend::default(), &staged, &Closer::default(), Duration::from_millis(200), |_| vec![]);
        assert_eq!(late, Err(SignInError::TimedOut));
        let unopened = run(&Pretend::default(), |_| Err(anyhow!("no browser")), &staged, &Closer::default(), SOON);
        assert!(matches!(unopened, Err(SignInError::Browser(_))));
        assert!(!staged.exists());
    }

    #[test]
    fn cancelling_ends_it_at_any_point() {
        let dir = tempfile::tempdir().unwrap();
        let staged = dir.path().join("staged");
        for reaches_spotify in [false, true] {
            let cancel = Closer::default();
            let c = cancel.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(300));
                c.close();
            });
            let hanging = Pretend { hangs: true, ..Default::default() };
            let started = Instant::now();
            let (result, _) = sign_in(&hanging, &staged, &cancel, PATIENCE, move |state| if reaches_spotify { vec![format!("/login?code=c&state={state}")] } else { vec![] });
            assert_eq!(result, Err(SignInError::Cancelled));
            assert!(started.elapsed() < Duration::from_secs(3));
            assert!(!staged.exists());
        }
    }

    /// Something connects and says nothing: the real answer still gets through
    #[test]
    fn a_silent_connection_does_not_block_it() {
        let dir = tempfile::tempdir().unwrap();
        let held = Arc::new(Mutex::new(Vec::new()));
        let keep = held.clone();
        let result = run(
            &Pretend::default(),
            move |page| {
                let url = oauth2::url::Url::parse(page).unwrap();
                let redirect = url.query_pairs().find(|(k, _)| k == "redirect_uri").unwrap().1.into_owned();
                let port = oauth2::url::Url::parse(&redirect).unwrap().port().unwrap();
                keep.lock().unwrap().push(TcpStream::connect(("127.0.0.1", port)).unwrap());
                visit(page, |state| vec![format!("/login?code=c&state={state}")]);
                Ok(())
            },
            &dir.path().join("staged"),
            &Closer::default(),
            SOON,
        );
        assert_eq!(result, Ok(()));
    }

    #[test]
    fn accounts_are_told_apart() {
        let dir = tempfile::tempdir().unwrap();
        let keep = |name: &str, username: Option<&str>| {
            let d = dir.path().join(name);
            let cache = Cache::new(Some(d.as_path()), None, None, None).unwrap();
            let mut c = Credentials::with_access_token("x");
            c.username = username.map(str::to_string);
            cache.save_credentials(&c);
            d
        };
        let (a, again, b, nameless) = (keep("a", Some("ann")), keep("a2", Some("ann")), keep("b", Some("ben")), keep("n", None));
        assert!(same_account(&a, &again));
        assert!(!same_account(&a, &b) && !same_account(&a, &nameless) && !same_account(&nameless, &nameless));
        assert!(!same_account(&a, &dir.path().join("nowhere")));
    }
}
