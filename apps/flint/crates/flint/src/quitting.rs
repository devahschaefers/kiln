//! Quitting, however it is asked for: ⌘Q, the menu, the window's close button,
//! the Dock, `kiln upgrade`, a logout, and "Update ready". All of them come to
//! [`FlintApp::quit`], which first saves what is being written: the open
//! composer and each reply left in a conversation become drafts, and what is
//! being sent or saved already is waited for. If something can't be saved,
//! Flint stays, says so, and still has it.
//!
//! macOS's own requests are held back only while there is something to lose
//! (`kiln_ui::quit`): Flint then quits by itself a moment later.

use crate::app::*;
use crate::util::chips::recipients_of;
use crate::util::replying::{self, ThreadLink};
use crate::views::compose::ComposerState;
use crate::views::reply::ReplyDraft;
use flint_core::{LocalMessageInput, ThreadRef, WireMessage};
use futures::StreamExt;
use gpui_kit::{App, AppContext, AsyncWindowContext, Context, WeakEntity, Window};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// How long quitting waits for what is being written down
const WRITE_LIMIT: Duration = Duration::from_secs(30);

/// What becomes of Flint once it has quit
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AfterQuitting {
    StayClosed,
    /// It is opened again, as the newer build that is ready
    OpenNewerBuild,
}

impl FlintApp {
    /// Hear of all that asks Flint to quit
    pub fn follow_quit_requests(window: &mut Window, cx: &mut Context<Self>) {
        // ⌘Q and the menu. App-wide, as the window passes its actions on to
        // this view only while something in it has the focus; and instead of
        // the shell's own answer, which quits at once.
        let (app, own_window) = (cx.weak_entity(), window.window_handle());
        App::on_action(cx, move |_: &kiln_ui::shell::Quit, cx| {
            let app = app.clone();
            // (The window is in use while it passes an action on)
            cx.defer(move |cx| {
                let asked = own_window.update(cx, |_, window, cx| app.update(cx, |this, cx| this.quit(AfterQuitting::StayClosed, window, cx)));
                if !matches!(asked, Ok(Ok(()))) {
                    // Its window has gone, with nothing in it to lose
                    cx.quit();
                }
            });
        });
        cx.observe_self(|this, _| kiln_ui::quit::hold(this.quitting_would_lose())).detach();
        if let Some(mut requests) = kiln_ui::quit::requests() {
            cx.spawn_in(window, async move |this, cx| {
                while requests.next().await.is_some() {
                    if this.update_in(cx, |this, window, cx| this.quit(AfterQuitting::StayClosed, window, cx)).is_err() {
                        break;
                    }
                }
            })
            .detach();
        }
        // Flint quits with its window
        let app = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            let may_close = app.update(cx, |this, cx| {
                let lossless = !this.quitting_would_lose();
                if !lossless {
                    this.quit(AfterQuitting::StayClosed, window, cx);
                }
                lossless
            });
            may_close.unwrap_or(true)
        });
    }

    /// Save what is being written, then quit
    pub fn quit(&mut self, afterwards: AfterQuitting, window: &mut Window, cx: &mut Context<Self>) {
        if self.quitting.is_some() {
            return;
        }
        if !self.quitting_would_lose() {
            self.quit_now(afterwards, cx);
            return;
        }
        if self.composer.as_ref().is_some_and(ComposerState::would_be_lost) {
            self.composer_put_away(window, cx);
            if self.composer.is_some() {
                // It can't be saved yet, and said why
                return;
            }
        }
        self.quitting = Some(afterwards);
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let mut saved = Vec::new();
            let all_saved = save_replies(&this, &mut saved, cx).await;
            let written = written_down(&this, cx).await;
            let _ = this.update_in(cx, |this, window, cx| {
                cx.notify();
                // (Not sooner: until now it can be typed on)
                for (thread, reply) in &saved {
                    this.reply_was_saved(thread, reply, window, cx);
                }
                // None: something couldn't be saved, and `report_unsaved` said so
                let Some(afterwards) = this.quitting.take() else { return };
                if let Err(err) = all_saved {
                    log::error!("saving the replies before quitting failed: {err:#}");
                    this.show_toast("Couldn't save a reply as a draft, so Flint stays open", None, cx);
                } else if !written {
                    log::error!("quitting gave up after {} s: something is still being written down", WRITE_LIMIT.as_secs());
                    this.show_toast("Flint is still saving, so it stays open", None, cx);
                } else {
                    // With what was begun meanwhile, if anything
                    this.quit(afterwards, window, cx);
                }
            });
        })
        .detach();
    }

    fn quit_now(&mut self, afterwards: AfterQuitting, cx: &mut Context<Self>) {
        if afterwards == AfterQuitting::OpenNewerBuild {
            if let Err(notice) = self.updates.read(cx).restart_into_update() {
                self.tell_of_update(notice, cx);
                return;
            }
        }
        self.quitting = Some(afterwards);
        kiln_ui::quit::allow();
        cx.quit();
    }

    /// Something written isn't in the store yet
    pub fn quitting_would_lose(&self) -> bool {
        self.composer.as_ref().is_some_and(ComposerState::would_be_lost) || !self.unsent_replies().is_empty() || self.is_writing()
    }

    /// Something the user asked to have written down is on its way to the store
    fn is_writing(&self) -> bool {
        Rc::strong_count(&self.writes_under_way) > 1
    }

    /// Something couldn't be saved or sent (`problem`): say so. If Flint was
    /// quitting, it stays open.
    pub fn report_unsaved(&mut self, problem: &str, err: &anyhow::Error, cx: &mut Context<Self>) {
        log::error!("{problem}: {err:#}");
        let text = if self.quitting.take().is_some() { format!("{problem}, so Flint stays open") } else { err.to_string() };
        self.show_toast(text, None, cx);
    }

    /// The replies with something in them, in the open conversation and in
    /// those left earlier
    fn unsent_replies(&self) -> Vec<(ThreadRef, ReplyDraft)> {
        let open = self.thread().map(|t| (t.thread_ref.clone(), t.reply_draft()));
        let open_thread = open.as_ref().map(|(thread, _)| thread.clone());
        let left = self.reply_drafts.iter().filter(|(thread, _)| Some(*thread) != open_thread.as_ref());
        open.into_iter()
            .chain(left.map(|(thread, reply)| (thread.clone(), reply.clone())))
            .filter(|(_, reply)| !reply.text.trim().is_empty())
            .collect()
    }

    /// A reply as the draft it is saved as, signed when it is sent. None if
    /// its account is gone: it belongs in no other.
    fn draft_of_reply(&self, thread: &ThreadRef, messages: &[WireMessage], reply: &ReplyDraft) -> Option<LocalMessageInput> {
        self.account(&thread.account_id)?;
        let target = reply.target.and_then(|id| messages.iter().find(|m| m.id == id));
        let target = target.or_else(|| replying::default_target(messages, |a| self.is_own_address(a)));
        self.composed_input(Composition {
            recipients: recipients_of(&reply.chips),
            subject: &target.map(|m| replying::reply_subject(&m.subject)).unwrap_or_default(),
            markdown: &reply.text,
            quote: reply.quote.get(),
            link: &target.map(|m| ThreadLink::reply_to(m).within(messages)).unwrap_or_default(),
            account_id: &thread.account_id,
            message_id: Some(reply.message_id.clone()),
            with_signature: false,
        })
    }

    /// `saved` is a draft now. (Changed since, it is still to be saved.)
    fn reply_was_saved(&mut self, thread: &ThreadRef, saved: &ReplyDraft, window: &mut Window, cx: &mut Context<Self>) {
        let as_saved = |reply: &ReplyDraft| (&reply.text, &reply.chips) == (&saved.text, &saved.chips);
        if self.reply_drafts.get(thread).is_some_and(as_saved) {
            self.reply_drafts.remove(thread);
        }
        if let Some(t) = self.thread_mut().filter(|t| t.thread_ref == *thread && as_saved(&t.reply_draft())) {
            t.restore_reply(ReplyDraft::blank(), window, cx);
        }
    }
}

/// Save each reply that isn't sent as a draft. Those that are get into `saved`.
async fn save_replies(app: &WeakEntity<FlintApp>, saved: &mut Vec<(ThreadRef, ReplyDraft)>, cx: &mut AsyncWindowContext) -> anyhow::Result<()> {
    let (engine, replies) = app.update(cx, |app, _| (app.engine.clone(), app.unsent_replies()))?;
    for (thread, reply) in replies {
        let (store, of) = (engine.store().clone(), thread.clone());
        let messages = cx.background_spawn(async move { store.thread_messages(&of) }).await?;
        let draft = app.update(cx, |app, _| app.draft_of_reply(&thread, &messages, &reply))?;
        let draft = draft.ok_or_else(|| anyhow::anyhow!("no account to save it in"))?;
        let engine = engine.clone();
        cx.background_spawn(async move { engine.save_draft(draft) }).await?;
        saved.push((thread, reply));
    }
    Ok(())
}

/// Whether all that was to be written down is, in good time
async fn written_down(app: &WeakEntity<FlintApp>, cx: &mut AsyncWindowContext) -> bool {
    let started = Instant::now();
    while started.elapsed() < WRITE_LIMIT {
        match app.update(cx, |app, _| app.is_writing()) {
            Ok(true) => cx.background_executor().timer(Duration::from_millis(20)).await,
            Ok(false) => return true,
            Err(_) => return false,
        }
    }
    false
}

#[cfg(test)]
mod tests {
    //! Written and quit as a person does: with keys, ⌘Q and the window's close
    //! button, on a mailbox made up for each test.

    use super::*;
    use crate::views::thread::ReplyMode;
    use core::prelude::v1::test; // (what `gpui::test` expands to, not the one below)
    use flint_core::clock::system;
    use flint_core::db::{BodyState, OpPayload, ParsedMessage};
    use flint_core::secrets::PlainSecrets;
    use flint_core::{AccountId, Category, Engine, Folder, Mailbox, Store};
    use gpui_kit::*;
    use std::sync::Arc;

    const ACCOUNT: &str = "acct";
    const MARIA: &str = "a conversation with Maria";
    const SAM: &str = "a conversation with Sam";

    struct Flint<'a> {
        app: Entity<FlintApp>,
        store: Arc<Store>,
        cx: &'a mut VisualTestContext,
        dir: tempfile::TempDir,
    }

    fn message_in(thread: &str, from: &str) -> ParsedMessage {
        ParsedMessage {
            gmail_id: thread.into(),
            thread_id: thread.into(),
            message_id_hdr: Some(format!("<{from}>").as_str().into()),
            in_reply_to: None,
            references: vec![],
            from_name: None,
            from_addr: from.into(),
            to: vec![Mailbox { name: None, address: "me@example.com".into() }],
            cc: vec![],
            bcc: vec![],
            reply_to: None,
            subject: thread.into(),
            date_ms: 1_700_000_000_000,
            snippet: String::new(),
            body_text: "What do you think?".into(),
            body_html: None,
            body_state: BodyState::Full,
            folder: Folder::Inbox,
            seen: true,
            flagged: false,
            category: Category::People,
            important: false,
            attachments: Some(vec![]),
        }
    }

    fn create_account(store: &Store) {
        store.db().create_account(&ACCOUNT.into(), "me@example.com", "Me", "#000").unwrap();
    }

    fn open(cx: &mut TestAppContext) -> Flint<'_> {
        cx.update(|cx| {
            gpui_kit::init(cx);
            let options = kiln_ui::theme::InstallOptions { project_gpui_kit: kiln_ui::theme::ProjectGpuiKit::Yes };
            kiln_ui::install_with(crate::theme::kiln_theme(), options, cx);
            crate::app::bind_keys(cx);
            kiln_ui::shell::bind_app_menu_actions(cx);
        });
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_with(&dir.path().join("mail.db"), system(), Arc::new(PlainSecrets)).unwrap();
        create_account(&store);
        store.db().upsert_messages(&ACCOUNT.into(), &[message_in(MARIA, "maria@example.com"), message_in(SAM, "sam@example.com")]).unwrap();
        // (Without its background work, so nothing is sent)
        let engine = Engine::build(store.clone(), || {});
        let (_, changes) = futures::channel::mpsc::unbounded();
        let (app, cx) = cx.add_window_view(|window, cx| FlintApp::new(engine, changes, None, window, cx));
        let mut flint = Flint { app, store, cx, dir };
        flint.settle();
        flint
    }

    impl Flint<'_> {
        /// Let all that was begun come to its end
        fn settle(&mut self) {
            for _ in 0..5 {
                self.cx.run_until_parked();
                self.cx.executor().advance_clock(Duration::from_millis(30));
            }
        }

        fn update<R>(&mut self, f: impl FnOnce(&mut FlintApp, &mut Window, &mut Context<FlintApp>) -> R) -> R {
            let result = self.cx.update(|window, cx| self.app.update(cx, |app, cx| f(app, window, cx)));
            self.cx.run_until_parked();
            result
        }

        fn reply(&mut self, thread: &str, text: &str) {
            let thread = ThreadRef { account_id: ACCOUNT.into(), thread_key: thread.into() };
            self.update(|app, window, cx| app.open_thread(thread, window, cx));
            self.update(|app, window, cx| app.open_reply(window, cx));
            self.cx.simulate_input(text);
            assert_eq!(self.app.read_with(self.cx, |app, _| app.thread().unwrap().reply_text.clone()), text);
        }

        fn compose(&mut self, subject: &str, body: &str) {
            self.update(|app, window, cx| app.open_compose(None, Some("ana@example.com".into()), window, cx));
            self.cx.simulate_input(subject);
            self.update(|app, window, cx| {
                let body = app.composer.as_ref().unwrap().body.clone();
                body.update(cx, |body, cx| body.focus(window, cx));
            });
            self.cx.simulate_input(body);
        }

        fn press_quit(&mut self) {
            self.cx.simulate_keystrokes("cmd-q");
            self.settle();
        }

        /// On its way out, with nothing more to wait for
        fn has_quit(&mut self) -> bool {
            self.app.read_with(self.cx, |app, _| app.quitting.is_some())
        }

        fn toast(&mut self) -> String {
            self.app.read_with(self.cx, |app, _| app.toast.as_ref().map(|t| t.text.to_string()).unwrap_or_default())
        }

        /// What was typed in each stored draft
        fn drafts(&self) -> Vec<String> {
            let mut drafts: Vec<_> =
                self.store.list_drafts(None).unwrap().iter().map(|draft| self.store.draft_source(draft.id).unwrap().unwrap_or_default()).collect();
            drafts.sort();
            drafts
        }

        fn sends(&self) -> usize {
            self.store.db().list_ops().unwrap().iter().filter(|op| matches!(op.payload, OpPayload::Send { .. })).count()
        }

        /// From now on nothing can be saved or sent, as with a full disk
        fn break_the_store(&self) {
            self.store.db().delete_account(&AccountId::from(ACCOUNT)).unwrap();
        }
    }

    #[::gpui::test]
    fn what_is_being_written_is_saved_as_drafts(cx: &mut TestAppContext) {
        let mut flint = open(cx);
        flint.reply(SAM, "left for later");
        flint.reply(MARIA, "in the open conversation");
        flint.compose("Hello", "in the composer");
        flint.press_quit();
        assert!(flint.has_quit());
        assert_eq!(flint.drafts(), ["in the composer", "in the open conversation", "left for later"]);
        assert_eq!(flint.sends(), 0);
    }

    #[::gpui::test]
    fn the_window_stays_until_what_is_written_is_saved(cx: &mut TestAppContext) {
        let mut flint = open(cx);
        flint.compose("Hello", "nearly lost");
        assert!(!flint.cx.simulate_close());
        flint.settle();
        assert!(flint.has_quit());
        assert_eq!(flint.drafts(), ["nearly lost"]);
    }

    #[::gpui::test]
    fn with_nothing_written_it_quits_at_once_and_leaves_no_draft(cx: &mut TestAppContext) {
        let mut flint = open(cx);
        flint.reply(SAM, " ");
        flint.update(|app, window, cx| app.open_compose(None, None, window, cx));
        assert!(flint.cx.simulate_close());
        flint.cx.simulate_keystrokes("cmd-q");
        assert!(flint.has_quit());
        assert!(flint.drafts().is_empty());
    }

    #[::gpui::test]
    fn it_stays_open_with_all_of_it_when_nothing_can_be_saved(cx: &mut TestAppContext) {
        let mut flint = open(cx);
        flint.reply(MARIA, "a reply");
        flint.compose("Hello", "a message");
        flint.break_the_store();
        flint.press_quit();
        assert!(!flint.has_quit());
        assert!(flint.toast().ends_with("so Flint stays open"), "{}", flint.toast());
        flint.app.read_with(flint.cx, |app, _| {
            assert!(app.composer.as_ref().is_some_and(ComposerState::would_be_lost), "the composer is back");
            assert_eq!(app.thread().unwrap().reply_text, "a reply");
        });
        flint.cx.simulate_input("!"); // (goes on where it was being written)
        assert!(!flint.cx.simulate_close(), "still something to lose");
        flint.settle();
        assert!(!flint.has_quit());

        create_account(&flint.store);
        let message_id = flint.app.read_with(flint.cx, |app, _| app.composer.as_ref().unwrap().composition(false).message_id);
        flint.press_quit();
        assert!(flint.has_quit());
        assert_eq!(flint.drafts(), ["a message!", "a reply"]);
        // (Else a save or send that failed halfway would make a second one)
        assert!(message_id.is_some() && flint.store.list_drafts(None).unwrap().iter().any(|draft| draft.message_id_hdr == message_id), "it keeps its Message-ID");
    }

    #[::gpui::test]
    fn a_reply_that_cannot_be_saved_keeps_it_open(cx: &mut TestAppContext) {
        let mut flint = open(cx);
        flint.reply(MARIA, "a reply");
        flint.break_the_store();
        flint.press_quit();
        assert!(!flint.has_quit());
        assert_eq!(flint.toast(), "Couldn't save a reply as a draft, so Flint stays open");
        assert_eq!(flint.app.read_with(flint.cx, |app, _| app.thread().unwrap().reply_text.clone()), "a reply");
    }

    #[::gpui::test]
    fn the_replies_of_a_removed_account_go_with_it(cx: &mut TestAppContext) {
        for another_account in [false, true] {
            let mut flint = open(cx);
            if another_account {
                flint.store.db().create_account(&"another".into(), "me@example.org", "Me", "#000").unwrap();
                flint.update(|app, _, cx| app.init(cx));
            }
            flint.reply(SAM, "left for later");
            flint.reply(MARIA, "in the open conversation");
            flint.update(|app, window, cx| app.remove_account(ACCOUNT.into(), window, cx));
            flint.settle();
            flint.app.read_with(flint.cx, |app, _| {
                assert!(app.thread().is_none());
                assert_eq!(app.accounts.len(), another_account as usize);
                assert!(!app.quitting_would_lose());
            });
            flint.press_quit();
            assert!(flint.has_quit());
            assert!(flint.drafts().is_empty());
        }
    }

    #[::gpui::test]
    fn a_reply_is_never_saved_in_another_account(cx: &mut TestAppContext) {
        let mut flint = open(cx);
        flint.store.db().create_account(&"another".into(), "me@example.org", "Me", "#000").unwrap();
        flint.reply(MARIA, "a reply");
        flint.break_the_store();
        flint.update(|app, _, cx| app.init(cx));
        flint.press_quit();
        assert!(flint.drafts().is_empty(), "{:?}", flint.drafts());
    }

    #[::gpui::test]
    fn a_reply_undone_after_its_account_was_removed_is_gone(cx: &mut TestAppContext) {
        let mut flint = open(cx);
        flint.reply(MARIA, "a reply");
        let undo = flint.update(|app, window, cx| {
            app.reply_send(window, cx);
            app.toast.as_ref().unwrap().undo.clone().unwrap()
        });
        flint.update(|app, window, cx| app.remove_account(ACCOUNT.into(), window, cx));
        flint.settle();
        flint.update(|app, window, cx| undo(app, window, cx));
        flint.press_quit();
        assert!(flint.has_quit());
    }

    #[::gpui::test]
    fn a_message_being_sent_is_waited_for_and_no_draft(cx: &mut TestAppContext) {
        let mut flint = open(cx);
        flint.reply(MARIA, "a reply");
        flint.compose("Hello", "a message");
        // All in one go: neither is in the store when Flint is asked to quit
        flint.update(|app, window, cx| {
            app.composer_send(window, cx);
            app.reply_send(window, cx);
            assert!(app.quitting_would_lose());
            app.quit(AfterQuitting::StayClosed, window, cx);
        });
        flint.settle();
        assert!(flint.has_quit());
        assert_eq!(flint.sends(), 2);
        assert!(flint.drafts().is_empty());
    }

    #[::gpui::test]
    fn a_reply_being_saved_is_not_sent_as_well(cx: &mut TestAppContext) {
        let mut flint = open(cx);
        flint.reply(MARIA, "a reply");
        flint.update(|app, window, cx| {
            app.quit(AfterQuitting::StayClosed, window, cx);
            app.reply_send(window, cx);
        });
        flint.settle();
        assert!(flint.has_quit());
        assert_eq!((flint.drafts(), flint.sends()), (vec!["a reply".to_string()], 0));
    }

    #[::gpui::test]
    fn what_cannot_be_sent_is_there_again_and_keeps_it_open(cx: &mut TestAppContext) {
        let mut flint = open(cx);
        flint.reply(MARIA, "a reply");
        flint.compose("Hello", "a message");
        flint.break_the_store();
        flint.update(|app, window, cx| {
            app.composer_send(window, cx);
            app.reply_send(window, cx);
            app.quit(AfterQuitting::StayClosed, window, cx);
        });
        flint.settle();
        assert!(!flint.has_quit());
        flint.app.read_with(flint.cx, |app, _| {
            assert!(app.composer.as_ref().is_some_and(ComposerState::would_be_lost));
            let thread = app.thread().unwrap();
            assert_eq!((thread.reply_text.as_str(), thread.reply_mode == ReplyMode::Open), ("a reply", true));
        });
    }

    /// Else it would be sent again
    #[::gpui::test]
    fn a_message_that_goes_does_not_come_back_when_its_old_draft_cannot_be_deleted(cx: &mut TestAppContext) {
        let mut flint = open(cx);
        flint.store.db().create_account(&"another".into(), "me@example.org", "Me", "#000").unwrap();
        flint.update(|app, _, cx| app.init(cx));
        flint.compose("Hello", "a message");
        flint.update(|app, window, cx| {
            app.composer_put_away(window, cx);
        });
        flint.settle();
        let id = flint.store.list_drafts(None).unwrap()[0].id;
        flint.update(|app, window, cx| app.open_draft(id, window, cx));
        flint.settle();
        rusqlite::Connection::open(flint.dir.path().join("mail.db"))
            .unwrap()
            .execute_batch("CREATE TRIGGER no_delete BEFORE DELETE ON messages BEGIN SELECT RAISE(ABORT, 'disk full'); END")
            .unwrap();

        flint.update(|app, window, cx| {
            app.composer.as_mut().unwrap().account_id = "another".into();
            app.composer_send(window, cx);
        });
        flint.settle();
        assert_eq!((flint.sends(), flint.drafts().len()), (1, 1));
        assert!(flint.app.read_with(flint.cx, |app, _| app.composer.is_none()));
        assert_eq!(flint.toast(), "Message sent to ana@example.com");
    }

    #[::gpui::test]
    fn attachments_still_downloading_keep_it_open(cx: &mut TestAppContext) {
        let mut flint = open(cx);
        flint.compose("Hello", "with a file");
        flint.update(|app, _, _| app.composer.as_mut().unwrap().files_loading = true);
        flint.press_quit();
        assert!(!flint.has_quit());
        assert_eq!(flint.toast(), "The attachments are still downloading");

        flint.update(|app, _, _| app.composer.as_mut().unwrap().files_loading = false);
        flint.press_quit();
        assert!(flint.has_quit());
        assert_eq!(flint.drafts(), ["with a file"]);
    }

    /// Saved without them, it would take the place of Gmail's draft, which has them
    #[::gpui::test]
    fn a_draft_whose_attachments_could_not_be_downloaded_is_not_saved_without_them(cx: &mut TestAppContext) {
        let mut flint = open(cx);
        let contract = flint_core::Attachment { part_id: "2".into(), filename: "contract.pdf".into(), size: 1000, ..Default::default() };
        let made_in_gmail = ParsedMessage { folder: Folder::Drafts, attachments: Some(vec![contract]), ..message_in("a draft", "me@example.com") };
        flint.store.db().upsert_messages(&ACCOUNT.into(), &[made_in_gmail]).unwrap();
        let id = flint.store.list_drafts(None).unwrap()[0].id;
        flint.update(|app, window, cx| app.open_draft(id, window, cx));
        flint.settle();
        flint.app.read_with(flint.cx, |app, _| {
            assert_eq!(app.composer.as_ref().unwrap().files_failed, 1, "there is no Gmail here to download it from");
            assert!(!app.quitting_would_lose(), "Gmail has it as it is");
        });

        flint.update(|app, window, cx| {
            let body = app.composer.as_ref().unwrap().body.clone();
            body.update(cx, |body, cx| body.focus(window, cx));
        });
        flint.cx.simulate_input("X");
        flint.press_quit();
        assert!(!flint.has_quit());
        assert_eq!(flint.toast(), "Couldn't download the attachments, so this isn't saved");
        flint.update(|app, window, cx| app.composer_close(window, cx));
        flint.settle();
        assert!(flint.app.read_with(flint.cx, |app, _| app.composer.is_some()), "✕ keeps it open too");
        assert!(flint.store.db().list_ops().unwrap().is_empty(), "nothing goes to Gmail");

        flint.update(|app, _, cx| app.leave_files_out(cx));
        flint.press_quit();
        assert!(flint.has_quit());
        assert_eq!(flint.store.db().list_ops().unwrap().len(), 1);
    }

    #[::gpui::test]
    fn update_ready_saves_it_the_same_way(cx: &mut TestAppContext) {
        let mut flint = open(cx);
        flint.reply(MARIA, "a reply");
        flint.compose("Hello", "a message");
        flint.update(|app, window, cx| app.quit(AfterQuitting::OpenNewerBuild, window, cx));
        flint.settle();
        assert_eq!(flint.drafts(), ["a message", "a reply"]);
        // (There is no newer build here, so it can't go further)
        assert!(!flint.has_quit());
        assert!(!flint.toast().is_empty());
    }

    /// What macOS is told (`kiln_ui::quit::hold`), after each change
    #[::gpui::test]
    fn a_quit_from_outside_is_held_back_just_while_it_would_lose_something(cx: &mut TestAppContext) {
        let mut flint = open(cx);
        let told = Rc::new(std::cell::Cell::new(false));
        let _watching = flint.cx.update(|_, cx| {
            let told = told.clone();
            cx.observe(&flint.app, move |app, cx| told.set(app.read(cx).quitting_would_lose()))
        });
        flint.reply(MARIA, "a");
        assert!(told.get(), "a letter in a reply");
        flint.cx.simulate_keystrokes("backspace");
        assert!(!told.get(), "an empty reply");

        flint.compose("H", "");
        assert!(told.get(), "a letter in a message");
        flint.update(|app, window, cx| {
            app.composer_put_away(window, cx);
        });
        flint.settle();
        assert!(!told.get(), "it is saved");
        assert_eq!(flint.store.list_drafts(None).unwrap().len(), 1);
    }

    #[::gpui::test]
    fn it_saves_with_nothing_in_focus_too(cx: &mut TestAppContext) {
        let mut flint = open(cx);
        flint.reply(MARIA, "a reply");
        flint.update(|_, window, cx| window.blur(cx));
        flint.press_quit();
        assert!(flint.has_quit());
        assert_eq!(flint.drafts(), ["a reply"]);
    }

    #[::gpui::test]
    fn a_stored_draft_is_saved_again_only_when_it_was_changed(cx: &mut TestAppContext) {
        let mut flint = open(cx);
        flint.compose("Hello", "first");
        flint.update(|app, window, cx| {
            app.composer_put_away(window, cx);
        });
        flint.settle();
        let id = flint.store.list_drafts(None).unwrap()[0].id;
        flint.update(|app, window, cx| app.open_draft(id, window, cx));
        flint.settle();
        flint.app.read_with(flint.cx, |app, _| {
            assert!(app.composer.is_some());
            assert!(!app.quitting_would_lose());
        });

        flint.update(|app, window, cx| {
            let body = app.composer.as_ref().unwrap().body.clone();
            body.update(cx, |body, cx| body.focus(window, cx));
        });
        flint.cx.simulate_input("X");
        flint.press_quit();
        assert!(flint.has_quit());
        let drafts = flint.drafts();
        assert!(drafts.len() == 1 && drafts[0].contains('X'), "{drafts:?}");
    }

    #[::gpui::test]
    fn what_is_begun_while_it_saves_is_saved_too(cx: &mut TestAppContext) {
        let mut flint = open(cx);
        flint.reply(MARIA, "a reply");
        flint.compose("Hello", "a message");
        // (Not `flint.update`, after which all is saved)
        let app = flint.app.clone();
        flint.cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.quit(AfterQuitting::StayClosed, window, cx);
                let reply = app.thread().unwrap().reply.clone();
                reply.update(cx, |reply, cx| reply.focus(window, cx));
            })
        });
        flint.cx.simulate_input(" with more");
        flint.settle();
        assert!(flint.has_quit());
        assert_eq!(flint.drafts(), ["a message", "a reply with more"]);
    }

    /// However far the saving has come
    #[::gpui::test]
    fn a_reply_typed_on_while_it_is_saved_is_one_draft(cx: &mut TestAppContext) {
        for steps in [0, 1, 2, 3, 5, 8] {
            let mut flint = open(cx);
            flint.reply(MARIA, "a reply");
            let app = flint.app.clone();
            // Something else is still being written down
            let under_way = flint.app.read_with(flint.cx, |app, _| app.writes_under_way.clone());
            flint.cx.update(|window, cx| app.update(cx, |app, cx| app.quit(AfterQuitting::StayClosed, window, cx)));
            for _ in 0..steps {
                flint.cx.executor().tick();
            }
            flint.cx.simulate_input("!");
            drop(under_way);
            flint.settle();
            assert!(flint.has_quit());
            assert_eq!(flint.drafts(), ["a reply!"], "typed {steps} steps into saving");
        }
    }

    /// Undo may come too late for the first one
    #[::gpui::test]
    fn a_reply_sent_again_after_undo_is_another_message(cx: &mut TestAppContext) {
        let mut flint = open(cx);
        flint.reply(MARIA, "a reply");
        let message_id = |flint: &mut Flint| flint.app.read_with(flint.cx, |app, _| app.thread().unwrap().reply_message_id.clone());
        let first = message_id(&mut flint);
        let undo = flint.update(|app, window, cx| {
            app.reply_send(window, cx);
            app.toast.as_ref().unwrap().undo.clone().unwrap()
        });
        assert_ne!(message_id(&mut flint), first, "the next reply");
        flint.update(|app, window, cx| undo(app, window, cx));
        flint.settle();
        assert_eq!(flint.app.read_with(flint.cx, |app, _| app.thread().unwrap().reply_text.clone()), "a reply");
        assert_ne!(message_id(&mut flint), first);
    }

    #[::gpui::test]
    fn no_new_message_takes_the_place_of_one_that_may_come_back(cx: &mut TestAppContext) {
        let mut flint = open(cx);
        flint.compose("Hello", "a message");
        flint.break_the_store();
        flint.update(|app, window, cx| {
            app.quit(AfterQuitting::StayClosed, window, cx);
            app.open_compose(None, None, window, cx);
        });
        flint.settle();
        assert!(!flint.has_quit());
        create_account(&flint.store);
        flint.press_quit();
        assert_eq!(flint.drafts(), ["a message"]);
    }

    #[::gpui::test]
    fn a_forward_nothing_was_done_to_is_no_loss(cx: &mut TestAppContext) {
        let mut flint = open(cx);
        let thread = ThreadRef { account_id: ACCOUNT.into(), thread_key: MARIA.into() };
        flint.update(|app, window, cx| app.open_thread(thread, window, cx));
        flint.settle();
        flint.cx.dispatch_action(crate::app::Forward);
        flint.settle();
        assert!(flint.app.read_with(flint.cx, |app, _| app.composer.is_some()));
        flint.press_quit();
        assert!(flint.has_quit());
        assert!(flint.drafts().is_empty());
    }
}
