//! Signing in from the window, with a browser and a Spotify that are
//! neither, in throwaway folders.
//! `cargo test -p markify --features screenshots sign_in_tests`

use crate::account::{Account, Dirs};
use crate::playlist_tests::Run;
use crate::session::{self, Mode, Problem};
use crate::sign_in::{SignInMeans, SignInStep};
use markify_core::fixture::Fixture;
use markify_core::sign_in::{pretend, Accounts, Answer, PkceCodeVerifier, SignInError};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// Signs in whoever it's told to, as librespot keeps it
struct As(&'static str);

impl Accounts for As {
    fn exchange(&self, code: String, verifier: PkceCodeVerifier, redirect: String) -> Answer<'_, String> {
        pretend::Accounts.exchange(code, verifier, redirect)
    }
    fn log_in<'a>(&'a self, _: String, staged: &'a std::path::Path) -> Answer<'a, ()> {
        Box::pin(async move { Ok(std::fs::write(staged.join("credentials.json"), kept_for(self.0))?) })
    }
}

fn kept_for(name: &str) -> String {
    format!(r#"{{"username":"{name}","auth_type":1,"auth_data":"eA=="}}"#)
}

struct Desk {
    run: Run,
    dirs: Dirs,
    /// The run with the earlier sign-in was ended
    closed: Arc<AtomicBool>,
    opened: Arc<AtomicUsize>,
    _root: tempfile::TempDir,
}

impl Desk {
    /// `account`: who was signed in (None: nobody); `now`: who signs in
    fn new(account: Option<&str>, now: &'static str, answers: Vec<pretend::BrowserAnswer>) -> Desk {
        let root = tempfile::tempdir().unwrap();
        let dirs = Dirs::within(root.path());
        std::fs::create_dir_all(&dirs.support).unwrap();
        std::fs::write(dirs.support.join("local-files-folder"), "/somewhere\n").unwrap();
        if let Some(name) = account {
            std::fs::write(dirs.credentials(), kept_for(name)).unwrap();
            std::fs::write(dirs.support.join("recent-searches.json"), b"{}").unwrap();
        }
        let (closed, opened): (Arc<AtomicBool>, Arc<AtomicUsize>) = Default::default();
        let (close, count, kept) = (closed.clone(), opened.clone(), dirs.clone());
        let has_account = account.is_some();
        let run = Run::with(move |start| {
            let means = SignInMeans {
                accounts: Arc::new(As(now)),
                open_page: Arc::new(move |page| pretend::visit(page, answers[count.fetch_add(1, Ordering::SeqCst)])),
                dirs: Some(kept.clone()),
                start: Arc::new(|| session::fixture_over(Arc::new(Fixture::generate(1)))),
            };
            let start = if has_account { start } else { session::signed_out() };
            let account = has_account.then(|| Account { dirs: kept, close: Box::new(move || close.store(true, Ordering::SeqCst)) });
            session::Start { sign_in_means: means, account, ..start }
        });
        Desk { run, dirs, closed, opened, _root: root }
    }

    fn sign_in(&mut self) {
        self.run.act(|app, _, cx| app.sign_in(cx));
    }

    fn files(&self) -> Vec<String> {
        let mut files: Vec<String> = std::fs::read_dir(&self.dirs.support).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        files.sort();
        files
    }

    /// The window as it starts over, signed in
    fn wait_signed_in(&mut self) {
        let before = self.run.app.entity_id();
        for _ in 0..1000 {
            self.run.wait_for("any", |_| true);
            if self.run.app.entity_id() != before {
                assert!(self.run.act(|app, _, _| matches!(app.mode, Mode::Fixture) && app.sign_out.is_none()));
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("not signed in");
    }
}

use pretend::BrowserAnswer::{No, None as Nothing, Yes};

#[::core::prelude::v1::test]
fn signing_in_starts_the_window_over_with_the_library() {
    let mut d = Desk::new(None, "ann", vec![Yes]);
    assert!(d.run.act(|app, _, _| app.signed_out().is_some()));
    d.sign_in();
    d.wait_signed_in();
    assert!(!d.run.listed().is_empty());
    assert_eq!(d.files(), ["credentials.json", "local-files-folder"]);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(d.dirs.credentials().metadata().unwrap().permissions().mode() & 0o777, 0o600);
    }
}

#[::core::prelude::v1::test]
fn a_no_can_be_tried_again() {
    let mut d = Desk::new(None, "ann", vec![No, Yes]);
    d.sign_in();
    d.run.wait_for("the no", |app| matches!(&app.sign_in, SignInStep::Failed(SignInError::Denied)));
    assert_eq!(d.files(), ["local-files-folder"]);
    d.sign_in();
    d.wait_signed_in();
}

#[::core::prelude::v1::test]
fn cancelling_goes_back_to_the_button() {
    let mut d = Desk::new(None, "ann", vec![Nothing, Yes]);
    d.sign_in();
    d.sign_in();
    d.run.wait_for("the browser", |app| matches!(app.sign_in, SignInStep::InBrowser(_)));
    while d.opened.load(Ordering::SeqCst) == 0 {
        std::thread::sleep(Duration::from_millis(5));
    }
    d.run.act(|app, _, cx| app.cancel_sign_in(cx));
    assert!(d.run.act(|app, _, _| matches!(app.sign_in, SignInStep::NotAsked)));
    // A press twice opened one page
    assert_eq!(d.opened.load(Ordering::SeqCst), 1);
    d.sign_in();
    d.wait_signed_in();
}

#[::core::prelude::v1::test]
fn an_expired_sign_in_is_renewed_and_its_library_kept() {
    let mut d = Desk::new(Some("ann"), "ann", vec![No, Yes]);
    d.run.act(|app, _, _| app.library.problem = Some(Problem::SignedOut));
    d.sign_in();
    d.run.wait_for("the no", |app| matches!(&app.sign_in, SignInStep::Failed(_)));
    assert!(!d.closed.load(Ordering::SeqCst), "what was there goes on");
    assert_eq!(d.files(), ["credentials.json", "local-files-folder", "recent-searches.json"]);
    d.sign_in();
    d.wait_signed_in();
    assert!(d.closed.load(Ordering::SeqCst));
    assert_eq!(d.files(), ["credentials.json", "local-files-folder", "recent-searches.json"]);
}

#[::core::prelude::v1::test]
fn another_account_starts_without_the_first_ones_files() {
    let mut d = Desk::new(Some("ann"), "ben", vec![Yes]);
    d.sign_in();
    d.wait_signed_in();
    assert_eq!(d.files(), ["credentials.json", "local-files-folder"]);
    assert!(std::fs::read_to_string(d.dirs.credentials()).unwrap().contains("ben"));
}
