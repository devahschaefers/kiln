//! Signing in to Spotify from the window: the "Sign in" button opens
//! Spotify's page in the browser (`markify_core::sign_in`), the window
//! waits, and starts over with the account. It can be cancelled, ends by
//! itself if nothing comes back, and until it worked nothing of an earlier
//! sign-in changes.
//!
//! A sign-in that has stopped working is renewed the same way. Only if it
//! turns out to be another account does the old one's library go first, as
//! a sign-out clears it.

use crate::account::{Dirs, Next};
use crate::app::*;
use crate::session::{Problem, Start};
use gpui_kit::*;
use hearth::theme::*;
use hearth::widgets::*;
use hearth::zoom::px;
use markify_core::session::Closer;
use markify_core::sign_in::{self, Accounts, SignInError};
use std::path::Path;
use std::sync::Arc;

/// Shows a page in the owner's browser
pub type OpenPage = Arc<dyn Fn(&str) -> anyhow::Result<()> + Send + Sync>;

/// What a sign-in reaches outside the app
#[derive(Clone)]
pub struct SignInMeans {
    pub accounts: Arc<dyn Accounts>,
    pub open_page: OpenPage,
    /// Where the sign-in is kept (None: this run can't have one)
    pub dirs: Option<Dirs>,
    /// What the window shows once it's there
    pub start: Arc<dyn Fn() -> Start>,
}

/// Where a sign-in stands
#[derive(Default)]
pub enum SignInStep {
    #[default]
    NotAsked,
    /// The browser shows Spotify's page; closing this cancels
    InBrowser(Closer),
    /// The last one didn't work, and why
    Failed(SignInError),
}

/// Spotify's page, in the browser the owner uses
pub fn open_in_browser(page: &str) -> anyhow::Result<()> {
    let opener = if cfg!(target_os = "macos") { "/usr/bin/open" } else { "xdg-open" };
    let opened = std::process::Command::new(opener).arg(page).stdin(std::process::Stdio::null()).output()?;
    anyhow::ensure!(opened.status.success(), "no browser opened");
    Ok(())
}

/// Put a finished sign-in (`staged`) where Markify keeps it
pub fn keep(staged: &Path, dirs: &Dirs) -> std::io::Result<()> {
    let credentials = staged.join("credentials.json");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&credentials, std::fs::Permissions::from_mode(0o600))?;
    }
    std::fs::create_dir_all(&dirs.support)?;
    std::fs::rename(credentials, dirs.credentials())?;
    let _ = std::fs::remove_dir_all(staged);
    Ok(())
}

impl MarkifyApp {
    /// "Sign in": Spotify's page in the browser, and wait for it
    pub fn sign_in(&mut self, cx: &mut Context<Self>) {
        if matches!(self.sign_in, SignInStep::InBrowser(_)) || self.is_leaving() {
            return;
        }
        let means = self.sign_in_means.clone();
        let Some(dirs) = means.dirs else {
            self.sign_in = SignInStep::Failed(SignInError::Browser("signing in is off in this run".into()));
            return cx.notify();
        };
        let cancel = Closer::default();
        self.sign_in = SignInStep::InBrowser(cancel.clone());
        cx.notify();
        let (tx, rx) = futures::channel::oneshot::channel();
        let (accounts, open_page, staged) = (means.accounts, means.open_page, dirs.staged_sign_in());
        let (ended, folder) = (cancel.clone(), staged.clone());
        let thread = std::thread::Builder::new().name("markify-sign-in".into()).spawn(move || {
            let _ = tx.send(sign_in::run(&*accounts, |page| open_page(page), &folder, &ended, sign_in::PATIENCE));
        });
        if let Err(e) = thread {
            self.sign_in = SignInStep::Failed(SignInError::Browser(e.to_string()));
            return;
        }
        self.push_task(cx.spawn(async move |this, cx| {
            let result = rx.await.unwrap_or(Err(SignInError::Cancelled));
            let taken = this.update(cx, |this, cx| {
                // Cancelled at the last moment
                let result = if cancel.is_closed() { Err(SignInError::Cancelled) } else { result };
                let in_time = result.is_ok();
                this.sign_in_ended(result, &dirs, cx);
                in_time
            });
            // The window is gone, or didn't want it any more
            if !matches!(taken, Ok(true)) {
                let _ = std::fs::remove_dir_all(staged);
            }
        }));
    }

    pub fn cancel_sign_in(&mut self, cx: &mut Context<Self>) {
        if let SignInStep::InBrowser(cancel) = &self.sign_in {
            cancel.close();
            self.sign_in = SignInStep::NotAsked;
            cx.notify();
        }
    }

    fn sign_in_ended(&mut self, result: Result<(), SignInError>, dirs: &Dirs, cx: &mut Context<Self>) {
        cx.notify();
        if let Err(e) = result {
            // (Cancelled, a new one may be under way already)
            if e != SignInError::Cancelled {
                // With the library on screen there's only a line for it
                if self.signed_out().is_none() && !self.library.is_blank() {
                    self.show_toast(e.to_string(), false, cx);
                }
                self.sign_in = SignInStep::Failed(e);
            }
            return;
        }
        self.sign_in = SignInStep::NotAsked;
        let staged = dirs.staged_sign_in();
        // A run that had an account ends first, off this thread
        if self.account.is_some() {
            return self.leave_for(staged, cx);
        }
        crate::account::finish_sign_out(dirs);
        if let Err(e) = keep(&staged, dirs) {
            log::warn!("[sign-in] it can't be kept: {e}");
            let _ = std::fs::remove_dir_all(staged);
            self.sign_in = SignInStep::Failed(SignInError::Spotify(e.to_string()));
            return;
        }
        log::info!("signed in");
        self.next = Some(Next { start: (self.sign_in_means.start)(), note: None });
    }

    /// Quitting, or leaving the account: nobody waits for the browser now
    pub fn drop_sign_in(&mut self) {
        if let SignInStep::InBrowser(cancel) = std::mem::take(&mut self.sign_in) {
            cancel.close();
        }
    }

    /// The button, or the wait for the browser, under "Sign in to Spotify"
    pub(crate) fn sign_in_action(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let column = div().flex().flex_col().items_center().gap(px(12.));
        let note = |text: String| div().text_size(px(12.5)).text_color(c(META)).child(text);
        match &self.sign_in {
            SignInStep::InBrowser(_) => column
                .child(div().flex().items_center().gap(px(8.)).child(spinner()).child(note("Waiting for your browser…".into())))
                .child(outline_button("sign-in-cancel", "Cancel", Box::new(cx.listener(|this, _, _, cx| this.cancel_sign_in(cx))))),
            step => {
                let failed = match step {
                    SignInStep::Failed(e) => Some(e.to_string()),
                    _ => None,
                };
                column
                    .child(primary_button("sign-in", if failed.is_some() { "Try again" } else { "Sign in" }, true, Box::new(cx.listener(|this, _, _, cx| this.sign_in(cx)))))
                    .children(failed.map(note))
            }
        }
        .into_any_element()
    }

    /// The same, small, at the end of a line that says Markify is signed out
    pub(crate) fn sign_in_text_action(&self, cx: &mut Context<Self>) -> AnyElement {
        match &self.sign_in {
            SignInStep::InBrowser(_) => text_action("line-sign-in-cancel", "Waiting for your browser… Cancel", true, Box::new(cx.listener(|this, _, _, cx| this.cancel_sign_in(cx)))),
            _ => text_action("line-sign-in", "Sign in", true, Box::new(cx.listener(|this, _, _, cx| this.sign_in(cx)))),
        }
        .into_any_element()
    }

    /// The sign-in this run started with has stopped working
    pub(crate) fn sign_in_expired(&self) -> bool {
        self.library.problem == Some(Problem::SignedOut)
    }
}
