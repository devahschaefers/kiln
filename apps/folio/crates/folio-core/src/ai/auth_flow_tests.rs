//! Refreshing, racing a rotating refresh token, signing out, and asking with the ChatGPT plan,
//! against a small server on this machine. (Signing in itself, with a signed ID token, is
//! checked end to end by script/check-signin against script/mock-openai.)

use super::*;
use crate::ai::openai::Turn;
use crate::ai::session::{self, Update};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

type Seen = Arc<Mutex<Vec<(String, String)>>>;

/// A server answering each request (on its own thread) with `answer(method path, body)`
fn serve(answer: impl Fn(&str, &str) -> (u16, String) + Send + Sync + 'static) -> (String, Seen) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    let seen: Seen = Arc::default();
    let log = seen.clone();
    let answer = Arc::new(answer);
    std::thread::spawn(move || {
        for c in l.incoming() {
            let Ok(mut c) = c else { break };
            let (answer, log) = (answer.clone(), log.clone());
            std::thread::spawn(move || {
                let mut r = BufReader::new(c.try_clone().unwrap());
                let mut line = String::new();
                r.read_line(&mut line).unwrap();
                let mut words = line.split(' ');
                let what = format!("{} {}", words.next().unwrap_or(""), words.next().unwrap_or(""));
                let mut len = 0;
                loop {
                    let mut h = String::new();
                    r.read_line(&mut h).unwrap();
                    if h.trim().is_empty() {
                        break;
                    }
                    if let Some(v) = h.to_ascii_lowercase().strip_prefix("content-length:") {
                        len = v.trim().parse().unwrap();
                    }
                }
                let mut body = vec![0; len];
                std::io::Read::read_exact(&mut r, &mut body).unwrap();
                let body = String::from_utf8_lossy(&body).into_owned();
                let (status, text) = answer(&what, &body);
                log.lock().unwrap().push((what.clone(), body));
                let ctype = if what.ends_with("/responses") && status == 200 { "text/event-stream" } else { "application/json" };
                let _ = write!(c, "HTTP/1.1 {status} X\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}", text.len());
            });
        }
    });
    (base, seen)
}

fn form(body: &str) -> HashMap<String, String> {
    url::form_urlencoded::parse(body.as_bytes()).into_owned().collect()
}

use std::collections::HashMap;

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("folio-auth-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn signed_in(store: &secrets::Store, expires_in: i64) {
    let now = now_s() as i64;
    let c = Creds {
        reg: Registration { client_id: "oaiapp_1".into(), subject: "sub-1".into(), email: "r@example.com".into(), name: "R".into() },
        issuer: "x".into(),
        host_id: new_host_id(),
        id_token: "id".into(),
        access_token: "at-1".into(),
        refresh_token: Some("rt-1".into()),
        token_type: "Bearer".into(),
        expires_at: (now + expires_in) as u64,
        earliest_refresh_at: None,
        scopes: SCOPES.split(' ').map(str::to_string).collect(),
        saved_at: now as u64,
    };
    keep_signed_in(store, &c).unwrap();
}

/// A token endpoint with rotating refresh tokens: rt-N gives at-(N+1) and rt-(N+1); an older
/// one is "reused" and refused. Counts refreshes.
fn rotating(count: Arc<AtomicUsize>) -> impl Fn(&str, &str) -> (u16, String) + Send + Sync + 'static {
    let current = Arc::new(Mutex::new(1usize));
    move |what, body| {
        if what != format!("POST {TOKEN_PATH}") {
            return (404, "{}".into());
        }
        let f = form(body);
        assert_eq!(f.get("grant_type").map(String::as_str), Some("refresh_token"));
        assert_eq!(f.get("client_id").map(String::as_str), Some("oaiapp_1"), "the issued client id, never dynamic_agent_client");
        assert_eq!(f.get("resource").map(String::as_str), Some(RESOURCE));
        assert!(!f.contains_key("scope"), "scope is left out to keep the grant");
        // Slow enough that racing callers overlap
        std::thread::sleep(Duration::from_millis(150));
        let mut cur = current.lock().unwrap();
        if f.get("refresh_token") != Some(&format!("rt-{cur}")) {
            return (400, r#"{"error":"refresh_token_reused","error_description":"x"}"#.into());
        }
        count.fetch_add(1, Ordering::SeqCst);
        *cur += 1;
        let n = *cur;
        (200, format!(r#"{{"access_token":"at-{n}","refresh_token":"rt-{n}","token_type":"Bearer","expires_in":3600,"scope":"{SCOPES}"}}"#))
    }
}

#[test]
fn a_fresh_token_is_used_as_is_and_a_due_one_refreshed_once_and_kept() {
    let count = Arc::new(AtomicUsize::new(0));
    let (base, seen) = serve(rotating(count.clone()));
    let store = Arc::new(secrets::memory(Some(tmp("fresh"))));
    signed_in(&store, 3000);
    let a = Account::new(store.clone(), Ok(base.clone()));
    assert_eq!(a.token(None).unwrap(), "at-1");
    assert!(seen.lock().unwrap().is_empty(), "nothing sent for a fresh token");

    // Due within the margin: refreshed, and the replacement kept before it is used
    signed_in(&store, 60);
    let a = Account::new(store.clone(), Ok(base));
    assert_eq!(a.token(None).unwrap(), "at-2");
    assert_eq!(a.token(None).unwrap(), "at-2");
    assert_eq!(count.load(Ordering::SeqCst), 1);
    let kept = read_record(&store).unwrap().active.unwrap();
    assert_eq!((kept.access_token.as_str(), kept.refresh_token.as_deref()), ("at-2", Some("rt-2")));
    assert!(kept.expires_at >= now_s() + 3500);
}

#[test]
fn racing_requests_and_processes_share_one_refresh() {
    let count = Arc::new(AtomicUsize::new(0));
    let (base, _) = serve(rotating(count.clone()));
    let store = Arc::new(secrets::memory(Some(tmp("race"))));
    signed_in(&store, 10);
    // Two "processes" (each its own Account, sharing the store and the lock file), four
    // requests in each
    let a = Arc::new(Account::new(store.clone(), Ok(base.clone())));
    let b = Arc::new(Account::new(store.clone(), Ok(base)));
    let threads: Vec<_> = (0..8)
        .map(|i| {
            let acc = if i % 2 == 0 { a.clone() } else { b.clone() };
            std::thread::spawn(move || acc.token(None))
        })
        .collect();
    let got: Vec<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();
    assert!(got.iter().all(|t| t.as_deref() == Ok("at-2")), "{got:?}");
    assert_eq!(count.load(Ordering::SeqCst), 1, "one refresh; the rotated token was never reused");
}

#[test]
fn a_refused_token_is_refreshed_unless_another_request_already_did() {
    let count = Arc::new(AtomicUsize::new(0));
    let (base, _) = serve(rotating(count.clone()));
    let store = Arc::new(secrets::memory(Some(tmp("refused"))));
    signed_in(&store, 3000);
    let a = Account::new(store.clone(), Ok(base));
    assert_eq!(a.token(Some("at-1")).unwrap(), "at-2");
    // A second request refused with the same old token gets the new one, with no refresh
    assert_eq!(a.token(Some("at-1")).unwrap(), "at-2");
    assert_eq!(count.load(Ordering::SeqCst), 1);
}

#[test]
fn an_unusable_refresh_token_signs_out_but_keeps_the_registration() {
    let (base, _) = serve(|_, _| (400, r#"{"error":"invalid_grant"}"#.into()));
    let store = Arc::new(secrets::memory(None));
    signed_in(&store, 10);
    let a = Account::new(store.clone(), Ok(base));
    assert_eq!(a.token(None), Err(AuthError::SignedOut));
    let r = read_record(&store).unwrap();
    assert!(r.active.is_none());
    assert_eq!(r.registrations[0].client_id, "oaiapp_1");
    // Offline or busy keeps the tokens
    let (base, _) = serve(|_, _| (503, "{}".into()));
    signed_in(&store, 10);
    let a = Account::new(store.clone(), Ok(base));
    assert_eq!(a.token(None), Err(AuthError::Busy));
    assert!(read_record(&store).unwrap().active.is_some());
    // An unknown client: its registration goes too, so the next sign-in registers anew
    let (base, _) = serve(|_, _| (401, r#"{"error":"invalid_client"}"#.into()));
    let a = Account::new(store.clone(), Ok(base));
    assert_eq!(a.token(None), Err(AuthError::SignedOut));
    assert!(read_record(&store).unwrap().registrations.is_empty());
}

#[test]
fn a_refusal_folio_cant_read_keeps_the_session() {
    // 400 without a code Folio knows: not proof the session is over (VERIFY-M5 L-5)
    let (base, _) = serve(|_, _| (400, r#"{"detail":"x"}"#.into()));
    let store = Arc::new(secrets::memory(None));
    signed_in(&store, 10);
    let a = Account::new(store.clone(), Ok(base));
    match a.token(None) {
        Err(AuthError::Other(m)) => assert!(m.contains("wouldn't renew the session (400)"), "{m}"),
        other => panic!("{other:?}"),
    }
    let kept = read_record(&store).unwrap().active.expect("still signed in");
    assert_eq!(kept.refresh_token.as_deref(), Some("rt-1"));
}

#[test]
fn a_refresh_lock_that_cant_be_taken_is_an_error_not_a_skipped_lock() {
    // The lock's path is a directory: Folio retries, then says so, and doesn't refresh
    // unlocked (VERIFY-M5 L-3)
    let asked = Arc::new(AtomicUsize::new(0));
    let n = asked.clone();
    let (base, _) = serve(move |_, _| {
        n.fetch_add(1, Ordering::SeqCst);
        (500, "{}".into())
    });
    let dir = tmp("lockdir");
    std::fs::create_dir_all(dir.join("chatgpt-refresh.lock")).unwrap();
    let store = Arc::new(secrets::memory(Some(dir)));
    signed_in(&store, 10);
    let a = Account::new(store.clone(), Ok(base));
    let t = std::time::Instant::now();
    match a.token(None) {
        Err(AuthError::Other(m)) => assert!(m.starts_with("Folio couldn't take its sign-in lock"), "{m}"),
        other => panic!("{other:?}"),
    }
    assert!(t.elapsed() >= Duration::from_millis(1000), "retried with backoff ({:?})", t.elapsed());
    assert_eq!(asked.load(Ordering::SeqCst), 0, "no refresh without the lock");
    assert!(read_record(&store).unwrap().active.is_some());
}

#[test]
fn without_plan_permission_no_token_is_handed_out() {
    let store = Arc::new(secrets::memory(None));
    signed_in(&store, 3000);
    let mut r = read_record(&store).unwrap();
    r.active.as_mut().unwrap().scopes.retain(|s| s != PLAN_SCOPE);
    write_record(&store, &r).unwrap();
    let a = Account::new(store, Err("unused".into()));
    assert_eq!(a.token(None), Err(AuthError::PlanOff));
}

fn discovery(base: &str) -> String {
    format!(r#"{{"issuer":"{base}","jwks_uri":"{base}/jwks","revocation_endpoint":"{base}/oauth/revoke"}}"#)
}

#[test]
fn signing_out_revokes_retrying_failures_then_clears_locally() {
    let tries = Arc::new(AtomicUsize::new(0));
    let t = tries.clone();
    let base_cell: Arc<Mutex<String>> = Arc::default();
    let b = base_cell.clone();
    let (base, seen) = serve(move |what, body| match what {
        "GET /.well-known/openid-configuration" => (200, discovery(&b.lock().unwrap())),
        "POST /oauth/revoke" => {
            let f = form(body);
            assert_eq!((f["token"].as_str(), f["token_type_hint"].as_str(), f["client_id"].as_str()), ("rt-1", "refresh_token", "oaiapp_1"));
            if t.fetch_add(1, Ordering::SeqCst) < 2 {
                (502, "".into())
            } else {
                (200, "".into())
            }
        }
        _ => (404, "{}".into()),
    });
    *base_cell.lock().unwrap() = base.clone();
    let store = secrets::memory(None);
    signed_in(&store, 3000);
    let pauses = Mutex::new(Vec::new());
    let out = sign_out(&store, Ok(base.clone()), &|n| pauses.lock().unwrap().push(n)).unwrap();
    assert_eq!(out, SignedOut::Revoked);
    assert_eq!(tries.load(Ordering::SeqCst), 3);
    assert_eq!(*pauses.lock().unwrap(), [1, 2]);
    let r = read_record(&store).unwrap();
    assert!(r.active.is_none() && r.registrations.len() == 1);
    assert_eq!(sign_out(&store, Ok(base), &|_| {}).unwrap(), SignedOut::Already);
    assert_eq!(seen.lock().unwrap().iter().filter(|(w, _)| w.contains("revoke")).count(), 3);

    // Never confirmed: cleared all the same, and said so
    let (base2, _) = serve(|what, _| if what.contains("openid") { (200, String::new()) } else { (500, String::new()) });
    signed_in(&store, 3000);
    let out = sign_out(&store, Ok(base2), &|_| {}).unwrap();
    assert!(matches!(out, SignedOut::Unconfirmed(_)), "{out:?}");
    assert!(read_record(&store).unwrap().active.is_none());
    // From a run that may not reach the issuer: cleared, unconfirmed
    signed_in(&store, 3000);
    assert!(matches!(sign_out(&store, Err("a test".into()), &|_| {}).unwrap(), SignedOut::Unconfirmed(w) if w == "a test"));
}

fn sse(words: &[&str]) -> String {
    let mut s = String::new();
    for w in words {
        s.push_str(&format!("data: {{\"type\":\"response.output_text.delta\",\"delta\":{w:?}}}\n\n"));
    }
    s.push_str("data: {\"type\":\"response.completed\",\"response\":{}}\n\n");
    s
}

#[test]
fn asking_with_the_plan_sends_the_pdf_inline_and_refreshes_once_when_refused() {
    let count = Arc::new(AtomicUsize::new(0));
    let refresh = rotating(count.clone());
    let (base, seen) = serve(move |what, body| match what {
        "POST /v1/responses" => (200, sse(&["Hi"])),
        "GET /v1/models" => (200, r#"{"models":[{"slug":"gpt-plan","display_name":"Plan model","visibility":"list"}]}"#.into()),
        _ => refresh(what, body),
    });
    let store = Arc::new(secrets::memory(Some(tmp("ask"))));
    signed_in(&store, 3000);
    let account = Arc::new(Account::new(store, Ok(base.clone())));
    let pdf = std::env::temp_dir().join(format!("folio-plan-{}.pdf", std::process::id()));
    std::fs::write(&pdf, b"%PDF-1.7 tiny").unwrap();
    let job = |model: &str| session::Job {
        base: Ok(format!("{base}/v1")),
        auth: session::Auth::Plan(account.clone()),
        model: model.into(),
        pdf: pdf.clone(),
        title: "T".into(),
        page_count: 3,
        turns: vec![Turn { question: "Q?".into(), context: None, answer: String::new() }],
        file_id: Some("file-ignored".into()),
        pages: vec![(2, "two".into())],
        locked: false,
    };
    let mut out = Vec::new();
    session::run(job(""), &AtomicBool::new(false), |u| out.push(u));
    assert_eq!(out.first(), Some(&Update::Models(vec![("gpt-plan".into(), "Plan model".into())])));
    assert_eq!(out.last(), Some(&Update::Done));
    let seen = seen.lock().unwrap();
    let ask = &seen.iter().find(|(w, _)| w == "POST /v1/responses").unwrap().1;
    let v: Value = serde_json::from_str(ask).unwrap();
    assert_eq!((v["store"].as_bool(), v["stream"].as_bool(), v["model"].as_str()), (Some(false), Some(true), Some("gpt-plan")));
    assert_eq!(v["input"][1]["content"][0]["file_data"], "data:application/pdf;base64,JVBERi0xLjcgdGlueQ==");
    assert!(!ask.contains("file_id") && !ask.contains("previous_response_id"));
    assert!(seen.iter().all(|(w, _)| w != "POST /v1/files"), "no Files API");
}

#[test]
fn a_request_refused_with_the_token_is_retried_once_with_a_fresh_one() {
    // A bare server that refuses the first /responses with 401 and accepts the second; the
    // token endpoint rotates
    let count = Arc::new(AtomicUsize::new(0));
    let refresh = rotating(count.clone());
    let asked = Arc::new(AtomicUsize::new(0));
    let n = asked.clone();
    let (base, _) = serve(move |what, body| match what {
        "POST /v1/responses" => {
            if n.fetch_add(1, Ordering::SeqCst) == 0 {
                (401, r#"{"detail":"Could not validate credentials"}"#.into())
            } else {
                (200, sse(&["Fine"]))
            }
        }
        _ => refresh(what, body),
    });
    let store = Arc::new(secrets::memory(Some(tmp("retry"))));
    signed_in(&store, 3000);
    let account = Arc::new(Account::new(store, Ok(base.clone())));
    let pdf = std::env::temp_dir().join(format!("folio-plan2-{}.pdf", std::process::id()));
    std::fs::write(&pdf, b"%PDF-1.7 tiny").unwrap();
    let job = session::Job {
        base: Ok(format!("{base}/v1")),
        auth: session::Auth::Plan(account.clone()),
        model: "gpt-plan".into(),
        pdf: pdf.clone(),
        title: "T".into(),
        page_count: 1,
        turns: vec![Turn { question: "Q?".into(), context: None, answer: String::new() }],
        file_id: None,
        pages: vec![],
        locked: false,
    };
    let mut out = Vec::new();
    session::run(job, &AtomicBool::new(false), |u| out.push(u));
    assert_eq!(out.last(), Some(&Update::Done), "{out:?}");
    assert_eq!(count.load(Ordering::SeqCst), 1);
    assert_eq!(asked.load(Ordering::SeqCst), 2);
    assert_eq!(account.token(None).unwrap(), "at-2");

    // Refused again after the refresh: no loop; Folio signs out properly, revoking the
    // session and forgetting its tokens, and says so
    let base_cell: Arc<Mutex<String>> = Arc::default();
    let b = base_cell.clone();
    let rotate = rotating(Arc::new(AtomicUsize::new(0)));
    let (base, seen) = serve(move |what, body| match what {
        "POST /v1/responses" => (401, r#"{"detail":"no"}"#.into()),
        "GET /.well-known/openid-configuration" => (200, discovery(&b.lock().unwrap())),
        "POST /oauth/revoke" => (200, "".into()),
        _ => rotate(what, body),
    });
    *base_cell.lock().unwrap() = base.clone();
    let store = Arc::new(secrets::memory(Some(tmp("retry2"))));
    signed_in(&store, 3000);
    let account = Arc::new(Account::new(store.clone(), Ok(base.clone())));
    let job = session::Job {
        base: Ok(format!("{base}/v1")),
        auth: session::Auth::Plan(account.clone()),
        model: "gpt-plan".into(),
        pdf,
        title: "T".into(),
        page_count: 1,
        turns: vec![Turn { question: "Q?".into(), context: None, answer: String::new() }],
        file_id: None,
        pages: vec![],
        locked: false,
    };
    let mut out = Vec::new();
    session::run(job, &AtomicBool::new(false), |u| out.push(u));
    assert_eq!(out.last(), Some(&Update::Failed(crate::ai::openai::AskError::Refused { revoked: true })));
    let seen = seen.lock().unwrap();
    assert_eq!(seen.iter().filter(|(w, _)| w == "POST /v1/responses").count(), 2, "asked twice, no more");
    assert!(seen.iter().any(|(w, _)| w == "POST /oauth/revoke"), "revoked");
    assert!(read_record(&store).unwrap().active.is_none(), "the tokens are gone");
    assert_eq!(account.token(None), Err(AuthError::SignedOut));
}
