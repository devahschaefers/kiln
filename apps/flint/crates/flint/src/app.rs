//! The app: navigation, shared state, data loading, and every mail action.
//! Mail is never held here beyond what
//! the current screen shows; each screen asks the store for exactly that and
//! asks again whenever the engine reports a change (`mail_version` ticks).
//!
//! Every store or engine call blocks, so it runs on the background executor
//! and its result is applied back on the main thread. Responses carry a
//! sequence number and stale ones are dropped.

use crate::util::identity::Contacts;
use crate::util::mailhtml::{escape_html, markdown_to_html, markdown_to_text};
use crate::util::dates::{date_bucket_at, DateBucket};
use crate::util::replying::{self, own_among, Quote, Recipients, ReplyKind, ThreadLink};
use crate::views::compose::ComposerState;
use crate::views::list::can_mark_done;
use crate::views::reply::ReplyDraft;
use crate::views::search::SearchState;
use crate::views::settings::SettingsState;
use crate::views::thread::{ReplyMode, ThreadState};
use flint_core::*;
use futures::channel::mpsc::UnboundedReceiver;
use futures::StreamExt;
use gpui_kit::*;
use std::rc::Rc;
use std::time::Duration;

actions!(
    flint,
    [
        Escape,
        OpenSearch,
        OpenSearchSlash,
        NewMessage,
        OpenSettings,
        GoPins,
        GoDrafts,
        GoSent,
        SendMessage,
        SearchUp,
        SearchDown,
        SearchEnter,
        RecipientUp,
        RecipientDown,
        RecipientAccept,
        RecipientDismiss,
        RecipientTab,
        RecipientBackspace,
        Reply,
        ReplyAll,
        Forward,
        ReplyLetter,
        ReplyAllLetter,
        ForwardLetter,
        AttachFiles,
        ZoomIn,
        ZoomOut,
        ZoomReset,
        Find,
        FindNext,
        FindPrevious,
    ]
);

pub const KEY_CONTEXT: &str = "Flint";

/// A message as written, before it becomes a [`LocalMessageInput`]
pub struct Composition<'a> {
    pub recipients: Recipients,
    pub subject: &'a str,
    pub markdown: &'a str,
    pub quote: Option<&'a Quote>,
    pub link: &'a ThreadLink,
    pub account_id: &'a AccountId,
    /// The draft being rewritten; None for a new message
    pub message_id: Option<MsgIdHeader>,
    pub with_signature: bool,
}

/// No composer, and no reply open or about to open (its mode, and whether it
/// waits for the message)
fn nothing_being_written(composing: bool, (mode, waiting): (ReplyMode, bool)) -> bool {
    !composing && mode == ReplyMode::Collapsed && !waiting
}

/// Every key without ⌘ or Ctrl here that isn't for a text field's own context
/// is only for while nothing is being written ([`FlintApp::bare_keys_act`]),
/// but for Escape
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("escape", Escape, Some(KEY_CONTEXT)),
        KeyBinding::new("cmd-k", OpenSearch, Some(KEY_CONTEXT)),
        KeyBinding::new("/", OpenSearchSlash, Some(KEY_CONTEXT)),
        KeyBinding::new("cmd-n", NewMessage, Some(KEY_CONTEXT)),
        KeyBinding::new("cmd-,", OpenSettings, Some(KEY_CONTEXT)),
        KeyBinding::new("shift-p", GoPins, Some(KEY_CONTEXT)),
        KeyBinding::new("shift-d", GoDrafts, Some(KEY_CONTEXT)),
        KeyBinding::new("shift-s", GoSent, Some(KEY_CONTEXT)),
        KeyBinding::new("cmd-enter", SendMessage, Some("Compose")),
        KeyBinding::new("cmd-enter", SendMessage, Some("Compose > Input")),
        KeyBinding::new("cmd-shift-a", AttachFiles, Some("Compose")),
        KeyBinding::new("cmd-shift-a", AttachFiles, Some("Compose > Input")),
        KeyBinding::new("up", SearchUp, Some("Search > Input")),
        KeyBinding::new("down", SearchDown, Some("Search > Input")),
        KeyBinding::new("enter", SearchEnter, Some("Search > Input")),
        // Bare letters only while reading (see views/reply.rs); actions of
        // their own, so the menu bar shows and binds the ⌘ ones
        KeyBinding::new("cmd-r", Reply, Some(KEY_CONTEXT)),
        KeyBinding::new("cmd-shift-r", ReplyAll, Some(KEY_CONTEXT)),
        KeyBinding::new("cmd-shift-f", Forward, Some(KEY_CONTEXT)),
        KeyBinding::new("r", ReplyLetter, Some(KEY_CONTEXT)),
        KeyBinding::new("a", ReplyAllLetter, Some(KEY_CONTEXT)),
        KeyBinding::new("f", ForwardLetter, Some(KEY_CONTEXT)),
        // The recipient fields and their suggestions; each passes the key on
        // when it has nothing to do
        KeyBinding::new("up", RecipientUp, Some("Recipients > Input")),
        KeyBinding::new("down", RecipientDown, Some("Recipients > Input")),
        KeyBinding::new("enter", RecipientAccept, Some("Recipients > Input")),
        KeyBinding::new("tab", RecipientTab, Some("Recipients > Input")),
        KeyBinding::new("backspace", RecipientBackspace, Some("Recipients > Input")),
        KeyBinding::new("escape", RecipientDismiss, Some("Recipients > Input")),
    ]);
    // Find in the open conversation. A text field has a find of its own on
    // these keys, which here means the conversation's too.
    for context in [KEY_CONTEXT, "Compose > Input", "Find > Input"] {
        cx.bind_keys([
            KeyBinding::new("cmd-f", Find, Some(context)),
            KeyBinding::new("cmd-g", FindNext, Some(context)),
            KeyBinding::new("cmd-shift-g", FindPrevious, Some(context)),
        ]);
        // Not on macOS, where Ctrl+F moves the caret
        if !cfg!(target_os = "macos") {
            cx.bind_keys([
                KeyBinding::new("ctrl-f", Find, Some(context)),
                KeyBinding::new("ctrl-g", FindNext, Some(context)),
                KeyBinding::new("ctrl-shift-g", FindPrevious, Some(context)),
            ]);
        }
    }
    cx.bind_keys([
        KeyBinding::new("enter", FindNext, Some("Find > Input")),
        KeyBinding::new("shift-enter", FindPrevious, Some("Find > Input")),
    ]);
    // Zoom: ⌘ on macOS, Super on Linux (both are GPUI's `cmd`), Ctrl on Windows.
    // Global (no context) so it works inside text fields too.
    cx.bind_keys(kiln_ui::shell::zoom_bindings(ZoomIn, ZoomOut, ZoomReset));
}

/// Folder-style lists reachable from the header menu ('Pins' = flagged, not a folder)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FolderView {
    Pins,
    Drafts,
    Sent,
    Trash,
    Spam,
    Archive,
}

impl FolderView {
    pub const MENU: [FolderView; 6] = [
        FolderView::Pins,
        FolderView::Drafts,
        FolderView::Sent,
        FolderView::Trash,
        FolderView::Spam,
        FolderView::Archive,
    ];

    pub fn title(self) -> &'static str {
        match self {
            FolderView::Pins => "Pins",
            FolderView::Drafts => "Drafts",
            FolderView::Sent => "Sent",
            FolderView::Trash => "Trash",
            FolderView::Spam => "Spam",
            FolderView::Archive => "Archive",
        }
    }

    pub fn shortcut(self) -> Option<&'static str> {
        match self {
            FolderView::Pins => Some("⇧P"),
            FolderView::Drafts => Some("⇧D"),
            FolderView::Sent => Some("⇧S"),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Screen {
    Inbox,
    Group(Category),
    Folder(FolderView),
    /// Everything a search finds (see views/results.rs)
    Results(std::sync::Arc<str>),
    Thread(ThreadRef),
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Popover {
    Menu,
    Filter,
}

pub type Handler = Rc<dyn Fn(&mut FlintApp, &mut Window, &mut Context<FlintApp>)>;

pub struct Toast {
    pub id: u64,
    pub text: SharedString,
    pub undo: Option<Handler>,
    /// The action button's label ("Undo" when None)
    pub action: Option<SharedString>,
}

pub enum MenuEntry {
    Item(SharedString, Handler),
    Separator,
}

pub struct ContextMenu {
    pub position: Point<Pixels>,
    pub entries: Vec<MenuEntry>,
}

/// One thread list (inbox, a smart-inbox group, a folder) and its pages
pub struct ListPage {
    /// Shared with each render, which takes a reference count rather than
    /// a copy of the rows; writers go through `Rc::make_mut`
    pub overview: Option<Rc<InboxOverview>>,
    pub threads: Rc<Vec<WireThread>>,
    pub drafts: Rc<Vec<DraftRow>>,
    pub cursor: Option<ThreadCursor>,
    pub has_more: bool,
    pub loading: bool,
    pub loaded_once: bool,
    /// Set on a results list
    pub results: Option<crate::views::results::ResultsState>,
    /// Which reload this page last started (unique across pages, see `list_seq`)
    seq: u64,
    /// A reload is under way; changes meanwhile set `reload_again` instead of
    /// starting another, so a stream of changes cannot starve the list
    reloading: bool,
    reload_again: bool,
    /// Bumped to drop a `load_more` in flight (a bulk clear splices in rows itself)
    more_gen: u64,
}

impl ListPage {
    fn new() -> Self {
        ListPage {
            overview: None,
            threads: Rc::default(),
            drafts: Rc::default(),
            cursor: None,
            has_more: false,
            loading: true,
            loaded_once: false,
            results: None,
            seq: 0,
            reloading: false,
            reload_again: false,
            more_gen: 0,
        }
    }
}

pub enum PageState {
    List(ListPage),
    Thread(Box<ThreadState>),
    Settings(SettingsState),
}

/// What one list reload brings back: overview, threads, next cursor, drafts
type ListLoad = (Option<InboxOverview>, Vec<WireThread>, Option<ThreadCursor>, Vec<DraftRow>);

pub const THREAD_PAGE: usize = 50;
/// Undo window before a reply actually leaves the machine
pub const UNDO_SEND_MS: i64 = 5000;
const TOAST_MS: u64 = 3200;

pub const SETTING_SIGNATURE: &str = "signature";
pub const SETTING_HIDE_DONE: &str = "hide_done";
pub const SETTING_WORD_COUNT: &str = "show_word_count";
pub const SETTING_ZOOM: &str = "zoom";

pub use kiln_core::time::now_ms;

pub fn make_message_id() -> MsgIdHeader {
    format!("<{}@flint.local>", uuid::Uuid::new_v4()).into()
}

pub struct FlintApp {
    pub engine: Engine,
    /// Mail HTML renderer thread (see views/mailview.rs)
    pub html: flint_html::HtmlWorker,
    pub updates: Entity<kiln_app_updates::AppUpdates>,
    /// Flint is on its way out, saving what is being written first (quitting.rs)
    pub quitting: Option<crate::quitting::AfterQuitting>,
    /// Held once more by each write that isn't done
    pub writes_under_way: Rc<()>,
    pub focus: FocusHandle,
    pub scroll: ScrollHandle,
    /// The list a thread or Settings was opened from, restored on the way back
    pub saved_list: Option<(Screen, ListPage, ScrollHandle)>,
    /// Window content size, refreshed at the top of every render
    pub viewport: Size<Pixels>,
    /// Unsent replies by conversation, kept while the app is running
    pub reply_drafts: std::collections::HashMap<ThreadRef, ReplyDraft>,
    /// A reply asked for from the list, waiting for its conversation
    pub pending_reply: Option<(ThreadRef, ReplyKind)>,

    pub view: Screen,
    pub prev_view: Option<Screen>,
    /// Where the results list was opened, and that screen's own `prev_view`
    pub results_from: Option<(Screen, Option<Screen>)>,
    pub popover: Option<Popover>,
    /// None = every account
    pub active_account: Option<AccountId>,
    pub accounts: Vec<WireAccount>,
    pub mail_version: u64,
    pub contacts: Rc<Contacts>,
    /// Recipient suggestions for the composer (see views/recipients.rs)
    pub recipient_book: crate::views::recipients::RecipientBook,
    pub outbox: Vec<WireOp>,
    pub unread: Vec<UnreadCount>,
    /// `load_shared` is under way / was asked for again meanwhile
    shared_loading: bool,
    shared_again: bool,
    /// Last list reload started, on any page
    list_seq: u64,
    /// Rows taken off the list as soon as an action that removes them is
    /// clicked, ahead of the store: the action, and the `list_seq` when its
    /// write landed (None while it is still being written). A reload started
    /// after that sees the write itself, so the entry goes then.
    hidden: std::collections::HashMap<ThreadRef, (ThreadAction, Option<u64>)>,
    /// Bulk "Mark all done" under way. Its rows are hidden by rule rather than
    /// by ref, so ones a page load or reload brings in before the write lands
    /// stay off the list too. Dropped like `hidden`, by the reload after it.
    sweeps: Vec<Sweep>,
    sweep_next: u64,

    pub hide_done: bool,
    pub signature: String,
    pub show_word_count: bool,

    pub toast: Option<Toast>,
    toast_seq: u64,
    pub context_menu: Option<ContextMenu>,
    pub hovered_row: Option<(&'static str, usize)>,
    /// The date section whose "Mark all done" check is under the pointer: its
    /// rows show their checks, strung together, before the click
    pub done_preview: Option<usize>,
    /// Conversations laid out ahead from the list, oldest first
    pub warm: Vec<crate::views::mailview::WarmThread>,
    /// Pictures of mail bodies gone from the screen, whose textures the next frame frees
    pub unused_images: crate::views::picture::UnusedImages,
    /// The row the pointer rests on, and which rest it is
    pub warm_hover: Option<(ThreadRef, u64)>,
    pub warm_seq: u64,
    /// Attachment downloads under way or failed (see attachments.rs)
    pub attachment_jobs: std::collections::HashMap<crate::attachments::AttKey, crate::attachments::AttJob>,
    zoom_save: Option<Task<()>>,

    pub page: PageState,
    pub search: Option<SearchState>,
    pub composer: Option<ComposerState>,
    pub startup_error: Option<String>,
    /// Debug builds: screen to open once data arrives (see dev.rs)
    pub dev_open: Option<String>,
    /// Debug builds: a draft dev.rs saved, to reopen
    pub dev_draft: Option<WireMessage>,
    #[cfg_attr(not(feature = "screenshots"), allow(dead_code))]
    pub dev_shot_scheduled: bool,
}

impl FlintApp {
    pub fn new(
        engine: Engine,
        changes: UnboundedReceiver<()>,
        updater: Option<kiln_app_updates::Updater>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);

        // Engine change pushes → re-run what is on screen (bursts coalesce)
        cx.spawn(async move |this, cx| {
            let mut changes = changes;
            while changes.next().await.is_some() {
                while changes.try_recv().is_ok() {}
                crate::prefetch::poke();
                if this.update(cx, |this, cx| this.on_mail_changed(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();

        let updates = crate::updates::start(updater, window, cx);
        Self::follow_updates(&updates, cx);
        let mut app = FlintApp {
            engine,
            html: flint_html::HtmlWorker::spawn(),
            updates,
            quitting: None,
            writes_under_way: Rc::new(()),
            focus,
            scroll: ScrollHandle::new(),
            saved_list: None,
            viewport: window.viewport_size(),
            reply_drafts: Default::default(),
            pending_reply: None,
            view: Screen::Inbox,
            prev_view: None,
            results_from: None,
            popover: None,
            active_account: None,
            accounts: Vec::new(),
            mail_version: 0,
            contacts: Rc::new(Contacts::default()),
            recipient_book: Default::default(),
            outbox: Vec::new(),
            unread: Vec::new(),
            shared_loading: false,
            shared_again: false,
            list_seq: 0,
            hidden: Default::default(),
            sweeps: Vec::new(),
            sweep_next: 0,
            hide_done: true,
            signature: String::new(),
            show_word_count: true,
            toast: None,
            toast_seq: 0,
            context_menu: None,
            hovered_row: None,
            done_preview: None,
            warm: Vec::new(),
            unused_images: Default::default(),
            warm_hover: None,
            warm_seq: 0,
            attachment_jobs: Default::default(),
            zoom_save: None,
            page: PageState::List(ListPage::new()),
            search: None,
            composer: None,
            startup_error: None,
            dev_shot_scheduled: false,
            dev_draft: None,
            dev_open: if cfg!(debug_assertions) { std::env::var("FLINT_OPEN").ok() } else { None },
        };
        app.init(cx);
        Self::follow_quit_requests(window, cx);
        app
    }

    pub fn connected(&self) -> bool {
        !self.accounts.is_empty()
    }

    pub fn scope(&self) -> Option<AccountId> {
        self.active_account.clone()
    }

    /// Is this one of the user's own addresses (or a +alias of one)?
    pub fn is_own_address(&self, address: &str) -> bool {
        own_among(self.accounts.iter().map(|a| a.email.as_str()), address)
    }

    pub fn account(&self, id: &AccountId) -> Option<&WireAccount> {
        self.accounts.iter().find(|a| a.id == *id)
    }

    // ---------- background plumbing ----------

    /// Run blocking `work` off the main thread, then `done` back on it
    pub fn bg<R: Send + 'static>(
        &self,
        cx: &mut Context<Self>,
        work: impl FnOnce(&Engine) -> R + Send + 'static,
        done: impl FnOnce(&mut Self, R, &mut Context<Self>) + 'static,
    ) {
        let engine = self.engine.clone();
        let task = cx.background_spawn(async move { work(&engine) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                done(this, result, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// [`bg`](Self::bg) for what the user asked to have written down:
    /// quitting waits for it
    pub fn write<R: Send + 'static>(
        &self,
        cx: &mut Context<Self>,
        work: impl FnOnce(&Engine) -> R + Send + 'static,
        done: impl FnOnce(&mut Self, R, &mut Context<Self>) + 'static,
    ) {
        let under_way = self.writes_under_way.clone();
        self.bg(cx, work, move |this, result, cx| {
            done(this, result, cx);
            drop(under_way);
        });
        // (Quitting now would lose it)
        cx.notify();
    }

    /// Fire-and-forget [`write`](Self::write); failures are logged
    pub fn run(
        &self,
        cx: &mut Context<Self>,
        what: &'static str,
        work: impl FnOnce(&Engine) -> anyhow::Result<()> + Send + 'static,
    ) {
        self.write(cx, work, move |_, result, _| {
            if let Err(err) = result {
                log::error!("{what} failed: {err:#}");
            }
        });
    }

    // ---------- loading ----------

    /// Hydrate accounts and settings (empty state when there is no account)
    pub fn init(&mut self, cx: &mut Context<Self>) {
        self.bg(
            cx,
            |engine| {
                let store = engine.store();
                Ok::<_, anyhow::Error>((store.list_accounts()?, store.settings()?))
            },
            |this, result, cx| match result {
                Ok((accounts, settings)) => {
                    this.signature = settings.get(SETTING_SIGNATURE).cloned().unwrap_or_default();
                    this.hide_done = settings.get(SETTING_HIDE_DONE).map(|v| v != "false").unwrap_or(true);
                    this.show_word_count =
                        settings.get(SETTING_WORD_COUNT).map(|v| v != "false").unwrap_or(true);
                    if let Some(z) = settings.get(SETTING_ZOOM).and_then(|v| v.parse::<f32>().ok()) {
                        crate::zoom::set_zoom(z);
                    }
                    if let Some(active) = &this.active_account {
                        if !accounts.iter().any(|a| &a.id == active) {
                            this.active_account = None;
                        }
                    }
                    this.accounts = accounts;
                    this.mail_version += 1;
                    this.load_shared(cx);
                    this.reload_page(cx);
                }
                Err(err) => {
                    log::error!("init failed: {err:#}");
                    this.startup_error = Some(format!("{err:#}"));
                }
            },
        );
    }

    fn on_mail_changed(&mut self, cx: &mut Context<Self>) {
        self.mail_version += 1;
        self.load_shared(cx);
        self.reload_page(cx);
        if let Some(search) = &self.search {
            let query = search.settled.clone();
            self.run_search(query, cx);
        }
        cx.notify();
    }

    /// Contacts, outbox trouble, unread counts: cheap, refreshed on each change
    pub fn load_shared(&mut self, cx: &mut Context<Self>) {
        if !self.connected() {
            self.contacts = Rc::new(Contacts::default());
            self.outbox.clear();
            self.unread.clear();
            return;
        }
        if self.shared_loading {
            self.shared_again = true;
            return;
        }
        self.shared_loading = true;
        let scope = self.scope();
        self.bg(
            cx,
            move |engine| {
                let store = engine.store();
                Ok::<_, anyhow::Error>((
                    store.list_contacts(scope.as_ref())?,
                    engine.list_outbox()?,
                    store.unread_counts()?,
                ))
            },
            |this, result, cx| {
                this.shared_loading = false;
                match result {
                    Ok((contacts, outbox, unread)) => {
                        this.contacts = Rc::new(Contacts::new(&contacts));
                        this.outbox = outbox;
                        this.unread = unread;
                    }
                    Err(err) => log::error!("reload failed: {err:#}"),
                }
                if std::mem::take(&mut this.shared_again) {
                    this.load_shared(cx);
                }
            },
        );
    }

    /// The thread-list query a list view shows; None for Drafts (individual messages)
    pub fn list_query(&self) -> Option<ThreadListView> {
        let include_archived = !self.hide_done;
        match &self.view {
            Screen::Inbox => Some(ThreadListView::Inbox {
                include_archived,
                category: None,
                important_only: true,
            }),
            Screen::Group(category) => Some(ThreadListView::Inbox {
                include_archived,
                category: Some(*category),
                important_only: false,
            }),
            Screen::Folder(FolderView::Pins) => Some(ThreadListView::Pins),
            Screen::Folder(FolderView::Drafts) => None,
            Screen::Folder(FolderView::Sent) => Some(ThreadListView::Folder(Folder::Sent)),
            Screen::Folder(FolderView::Trash) => Some(ThreadListView::Folder(Folder::Trash)),
            Screen::Folder(FolderView::Spam) => Some(ThreadListView::Folder(Folder::Spam)),
            Screen::Folder(FolderView::Archive) => Some(ThreadListView::Folder(Folder::Archive)),
            Screen::Results(query) => {
                let hits = match &self.page {
                    PageState::List(ListPage { results: Some(r), .. }) => r.hits(),
                    _ => Vec::new(),
                };
                Some(ThreadListView::Search(std::sync::Arc::new(SearchView { query: query.to_string(), server_hits: hits })))
            }
            Screen::Thread(_) | Screen::Settings => None,
        }
    }

    /// Re-run the current screen's query. Lists reload as many pages as were
    /// loaded before (so the scroll position survives a refresh).
    pub fn reload_page(&mut self, cx: &mut Context<Self>) {
        if !self.connected() {
            return;
        }
        match &mut self.page {
            PageState::List(list) => {
                if list.reloading {
                    list.reload_again = true;
                    return;
                }
                list.reloading = true;
                self.list_seq += 1;
                list.seq = self.list_seq;
                let seq = list.seq;
                // As many rows as show now. Rows a pending action keeps off the
                // list are fetched but not counted, or a clear of the top of the
                // list would reload only rows that then hide, leaving it blank.
                let target = list.threads.len().max(THREAD_PAGE);
                // Results keep their rows in place, so they are read down to the last one shown
                let until = list.results.as_ref().and(list.threads.last()).map(WireThread::cursor);
                let filter = self.row_filter();
                let scope = self.active_account.clone();
                let is_inbox = self.view == Screen::Inbox;
                let is_drafts = self.view == Screen::Folder(FolderView::Drafts);
                let query = self.list_query();
                let include_archived = !self.hide_done;
                self.bg(
                    cx,
                    move |engine| -> anyhow::Result<ListLoad> {
                        let store = engine.store();
                        if is_drafts {
                            return Ok((None, Vec::new(), None, store.list_drafts(scope.as_ref())?));
                        }
                        let overview = if is_inbox {
                            Some(store.inbox_overview(scope.as_ref(), include_archived)?)
                        } else {
                            None
                        };
                        let mut threads = Vec::new();
                        let mut cursor = None;
                        if let Some(view) = query {
                            let now = chrono::Local::now();
                            let mut shown = 0;
                            for _ in 0..target.div_ceil(THREAD_PAGE) + HIDDEN_PAGES_MAX {
                                let page = store.list_threads(&ThreadQuery {
                                    account_id: scope.clone(),
                                    view: view.clone(),
                                    cursor: cursor.clone(),
                                    limit: THREAD_PAGE,
                                })?;
                                shown += page.threads.iter().filter(|t| filter.shows(t, now)).count();
                                threads.extend(page.threads);
                                cursor = page.next_cursor;
                                let reached = until.as_ref().is_none_or(|u| cursor.as_ref().is_none_or(|at| !at.is_before(u)));
                                if cursor.is_none() || (shown >= target && reached) {
                                    break;
                                }
                            }
                        }
                        Ok((overview, threads, cursor, Vec::new()))
                    },
                    move |this, result, cx| {
                        if !matches!(&this.page, PageState::List(list) if list.seq == seq) {
                            return;
                        }
                        // Writes that landed before this reload started are in it now
                        this.hidden.retain(|_, (_, landed)| landed.is_none_or(|l| seq <= l));
                        this.sweeps.retain(|w| w.landed.is_none_or(|l| seq <= l));
                        let PageState::List(list) = &mut this.page else { return };
                        list.reloading = false;
                        list.loading = false;
                        list.loaded_once = true;
                        match result {
                            Ok((overview, threads, cursor, drafts)) => {
                                list.overview = overview.map(Rc::new);
                                list.has_more = cursor.is_some();
                                list.threads = Rc::new(match &mut list.results {
                                    Some(r) => r.take_in(&list.threads, threads),
                                    None => threads,
                                });
                                list.cursor = cursor;
                                list.drafts = Rc::new(drafts);
                            }
                            Err(err) => log::error!("thread list failed: {err:#}"),
                        }
                        this.drop_hidden_rows();
                        let PageState::List(list) = &mut this.page else { return };
                        if std::mem::take(&mut list.reload_again) {
                            this.reload_page(cx);
                        }
                    },
                );
            }
            PageState::Thread(_) => self.load_thread(cx),
            PageState::Settings(_) => {}
        }
    }

    /// Next page of the current list (no-op while loading or when exhausted)
    pub fn load_more(&mut self, cx: &mut Context<Self>) {
        let Some(view) = self.list_query() else { return };
        let PageState::List(list) = &mut self.page else { return };
        if list.loading || !list.has_more {
            return;
        }
        let Some(cursor) = list.cursor.clone() else { return };
        list.loading = true;
        let (seq, generation) = (list.seq, list.more_gen);
        let scope = self.active_account.clone();
        let filter = self.row_filter();
        self.bg(
            cx,
            // Past rows that would only hide, so the page adds something
            move |engine| -> anyhow::Result<ThreadPage> {
                let now = chrono::Local::now();
                let mut out = ThreadPage { threads: Vec::new(), next_cursor: Some(cursor) };
                let mut shown = 0;
                for _ in 0..=HIDDEN_PAGES_MAX {
                    let Some(at) = out.next_cursor.take() else { break };
                    let page = engine.store().list_threads(&ThreadQuery {
                        account_id: scope.clone(),
                        view: view.clone(),
                        cursor: Some(at),
                        limit: THREAD_PAGE,
                    })?;
                    shown += page.threads.iter().filter(|t| filter.shows(t, now)).count();
                    out.threads.extend(page.threads);
                    out.next_cursor = page.next_cursor;
                    if shown >= THREAD_PAGE {
                        break;
                    }
                }
                Ok(out)
            },
            move |this, result, _cx| {
                let PageState::List(list) = &mut this.page else { return };
                if list.seq != seq || list.more_gen != generation {
                    return;
                }
                list.loading = false;
                match result {
                    Ok(page) => {
                        Rc::make_mut(&mut list.threads).extend(page.threads);
                        list.has_more = page.next_cursor.is_some();
                        list.cursor = page.next_cursor;
                    }
                    Err(err) => log::error!("thread page failed: {err:#}"),
                }
                this.drop_hidden_rows();
            },
        );
    }

    // ---------- navigation ----------

    pub fn enter(&mut self, view: Screen, window: &mut Window, cx: &mut Context<Self>) {
        self.popover = None;
        self.context_menu = None;
        self.hovered_row = None;
        self.done_preview = None;
        if let PageState::Thread(t) = &self.page {
            let r = t.thread_ref.clone();
            if t.reply_text.trim().is_empty() {
                self.reply_drafts.remove(&r);
            } else {
                self.reply_drafts.insert(r, t.reply_draft());
            }
        }
        // Keep loaded pages as well as the offset, so returning to a deep row
        // does not clamp the scroll position to the first page's height.
        if Self::remembers(&self.view) && !Self::remembers(&view) {
            let old = std::mem::replace(&mut self.page, PageState::List(ListPage::new()));
            if let PageState::List(list) = old {
                self.saved_list = Some((self.view.clone(), list, self.scroll.clone()));
            }
        }
        let warm = match &view {
            Screen::Thread(r) => self.take_warm(r),
            _ => None,
        };
        let restored = if Self::remembers(&view) {
            self.saved_list.take().filter(|(screen, _, _)| screen == &view)
        } else {
            None
        };
        self.page = match &view {
            Screen::Thread(r) => PageState::Thread(Box::new(ThreadState::new(r.clone(), self, window, cx))),
            Screen::Settings => PageState::Settings(SettingsState::new(self, window, cx)),
            _ => PageState::List(ListPage::new()),
        };
        if let (PageState::Thread(t), Some(w)) = (&mut self.page, warm) {
            t.adopt(w);
        }
        self.view = view;
        self.scroll = ScrollHandle::new();
        if let Some((_, mut list, scroll)) = restored {
            // Its reload (if any) was dropped when it was put away
            list.reloading = false;
            list.reload_again = false;
            self.page = PageState::List(list);
            self.scroll = scroll;
            self.drop_hidden_rows();
        } else if matches!(self.view, Screen::Results(_)) {
            self.start_results(cx);
        }
        if self.composer.is_none() && self.search.is_none() {
            window.focus(&self.focus, cx);
        }
        if let PageState::Settings(_) = self.page {
            self.start_status_poll(cx);
        }
        self.reload_page(cx);
        cx.notify();
    }

    fn remembers(view: &Screen) -> bool {
        !matches!(view, Screen::Thread(_) | Screen::Settings)
    }

    pub fn go_inbox(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.prev_view = None;
        self.enter(Screen::Inbox, window, cx);
    }

    pub fn open_group(&mut self, category: Category, window: &mut Window, cx: &mut Context<Self>) {
        self.enter(Screen::Group(category), window, cx);
    }

    pub fn open_folder(&mut self, folder: FolderView, window: &mut Window, cx: &mut Context<Self>) {
        self.prev_view = None;
        self.enter(Screen::Folder(folder), window, cx);
    }

    pub fn open_thread(&mut self, r: ThreadRef, window: &mut Window, cx: &mut Context<Self>) {
        if Self::remembers(&self.view) {
            self.prev_view = Some(self.view.clone());
        }
        self.enter(Screen::Thread(r.clone()), window, cx);
        self.thread_action(vec![r], ThreadAction::MarkSeen, cx);
    }

    pub fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if Self::remembers(&self.view) {
            self.prev_view = Some(self.view.clone());
        }
        self.enter(Screen::Settings, window, cx);
    }

    pub fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.view, Screen::Results(_)) {
            self.leave_results(window, cx);
            return;
        }
        let target = match self.view {
            Screen::Thread(_) | Screen::Settings => self.prev_view.take().unwrap_or(Screen::Inbox),
            _ => Screen::Inbox,
        };
        self.prev_view = None;
        self.enter(target, window, cx);
    }

    pub fn set_popover(&mut self, popover: Option<Popover>, cx: &mut Context<Self>) {
        self.popover = popover;
        cx.notify();
    }

    pub fn set_account(&mut self, account: Option<AccountId>, window: &mut Window, cx: &mut Context<Self>) {
        self.active_account = account;
        self.popover = None;
        self.saved_list = None; // its rows belong to the previous account
        self.load_shared(cx);
        // An open conversation is the same in every account, and a reply being
        // written in it stays open with the keys still going to it
        if matches!(self.page, PageState::Thread(_)) {
            self.keep_writing(window, cx);
            cx.notify();
            return;
        }
        let view = self.view.clone();
        let prev = self.prev_view.clone();
        self.enter(view, window, cx);
        self.prev_view = prev;
    }

    // ---------- mail actions ----------

    /// The rows leave the current list at once when the action takes them out
    /// of it, rather than after the write and the list reload that follows:
    /// both wait behind sync on the database, and clearing many in a row
    /// should not have to.
    pub fn thread_action(&mut self, refs: Vec<ThreadRef>, action: ThreadAction, cx: &mut Context<Self>) {
        if !self.connected() || refs.is_empty() {
            return;
        }
        for r in &refs {
            // A later action (an undo) decides afresh whether the row shows
            self.hidden.remove(r);
            if removes_from(action, &self.view, self.hide_done) {
                self.hidden.insert(r.clone(), (action, None));
            }
        }
        self.drop_hidden_rows();
        cx.notify();
        let written = refs.clone();
        self.write(
            cx,
            move |engine| engine.thread_action(&written, action),
            move |this, result, cx| {
                let landed = result.is_ok().then_some(this.list_seq);
                for r in &refs {
                    if let Some((a, at)) = this.hidden.get_mut(r) {
                        if *a == action && at.is_none() {
                            *at = landed;
                        }
                    }
                }
                if let Err(err) = result {
                    log::error!("thread action failed: {err:#}");
                    this.hidden.retain(|r, (a, _)| !(*a == action && refs.contains(r)));
                    this.reload_page(cx);
                }
            },
        );
    }

    /// Take rows hidden by a pending action off the list on screen
    fn drop_hidden_rows(&mut self) {
        if self.hidden.is_empty() && self.sweeps.is_empty() {
            return;
        }
        let filter = self.row_filter();
        let swept: Vec<Category> = if removes_from(ThreadAction::Archive, &self.view, self.hide_done) {
            self.sweeps
                .iter()
                .filter_map(|w| match &w.rule {
                    SweepRule::Category(c) => Some(*c),
                    SweepRule::Section(..) => None,
                })
                .collect()
        } else {
            Vec::new()
        };
        let PageState::List(list) = &mut self.page else { return };
        let now = chrono::Local::now();
        Rc::make_mut(&mut list.threads).retain(|t| filter.shows(t, now));
        if let Some(overview) = &mut list.overview {
            Rc::make_mut(overview).groups.retain(|g| !swept.contains(&g.category));
        }
    }

    /// What the current list keeps off screen, as data a background load can
    /// test rows against
    fn row_filter(&self) -> RowFilter {
        let (view, hide_done) = (&self.view, self.hide_done);
        RowFilter {
            refs: self
                .hidden
                .iter()
                .filter(|(_, (action, _))| removes_from(*action, view, hide_done))
                .map(|(r, _)| r.clone())
                .collect(),
            sweeps: if removes_from(ThreadAction::Archive, view, hide_done) {
                self.sweeps.iter().filter(|w| w.applies_to(view)).cloned().collect()
            } else {
                Vec::new()
            },
        }
    }

    /// Start hiding a bulk clear's rows; returns its id for `sweep_landed`
    fn start_sweep(&mut self, rule: SweepRule) -> u64 {
        self.sweep_next += 1;
        let id = self.sweep_next;
        self.sweeps.push(Sweep { id, account: self.scope(), rule, landed: None });
        self.drop_hidden_rows();
        id
    }

    /// The clear's write is done (or failed, in which case its rows return)
    fn sweep_landed(&mut self, id: u64, ok: bool, cx: &mut Context<Self>) {
        if ok {
            let seq = self.list_seq;
            if let Some(w) = self.sweeps.iter_mut().find(|w| w.id == id) {
                w.landed = Some(seq);
            }
        } else {
            self.sweeps.retain(|w| w.id != id);
        }
        self.reload_page(cx);
    }

    /// Archive a conversation with an undo toast ("Done")
    pub fn done(&mut self, r: ThreadRef, cx: &mut Context<Self>) {
        self.thread_action(vec![r.clone()], ThreadAction::Archive, cx);
        let undo: Handler = Rc::new(move |this, _, cx| {
            this.thread_action(vec![r.clone()], ThreadAction::ToggleArchive, cx)
        });
        self.show_toast("Marked done", Some(undo), cx);
    }

    /// "Mark all done" for a smart-inbox group: every conversation in it
    pub fn archive_group(&mut self, category: Category, cx: &mut Context<Self>) {
        if !self.connected() {
            return;
        }
        let scope = self.scope();
        let include_archived = !self.hide_done;
        let sweep = self.start_sweep(SweepRule::Category(category));
        cx.notify();
        self.write(
            cx,
            move |engine| -> anyhow::Result<Vec<ThreadRef>> {
                let mut refs = Vec::new();
                let mut cursor = None;
                loop {
                    let page = engine.store().list_threads(&ThreadQuery {
                        account_id: scope.clone(),
                        view: ThreadListView::Inbox {
                            include_archived,
                            category: Some(category),
                            important_only: false,
                        },
                        cursor,
                        limit: 200,
                    })?;
                    refs.extend(page.threads.iter().map(|t| t.thread_ref()));
                    cursor = page.next_cursor;
                    if cursor.is_none() {
                        break;
                    }
                }
                if !refs.is_empty() {
                    engine.thread_action(&refs, ThreadAction::Archive)?;
                }
                Ok(refs)
            },
            move |this, result, cx| {
                this.sweep_landed(sweep, result.is_ok(), cx);
                match result {
                    Ok(refs) => this.all_done_toast(refs, cx),
                    Err(err) => log::error!("archive group failed: {err:#}"),
                }
            },
        );
    }

    /// "Mark all done" for one date section of the list. When every row of
    /// it is loaded, those go at once. When it is the last section loaded it
    /// may run on, so the rest of it and the rows after it are read first;
    /// then the section leaves and those rows take its place in one step (the
    /// list never shows a gap), and one write clears it all. Until that write
    /// lands, any row of the section a load brings in stays hidden.
    pub fn section_done(&mut self, bucket: DateBucket, loaded: Vec<ThreadRef>, open_ended: bool, cx: &mut Context<Self>) {
        if !self.connected() {
            return;
        }
        let query = self.list_query();
        let PageState::List(list) = &mut self.page else { return };
        let rest = match (query, list.cursor.clone()) {
            (Some(view), Some(cursor)) if open_ended && list.has_more => (view, cursor),
            _ => {
                self.thread_action(loaded.clone(), ThreadAction::Archive, cx);
                self.all_done_toast(loaded, cx);
                return;
            }
        };
        // Pages arriving meanwhile would duplicate the rows spliced in below
        list.more_gen += 1;
        list.loading = true;
        let seq = list.seq;
        // Hide now when plenty would still show; else when the rows after it are here
        let early = list.threads.len().saturating_sub(loaded.len()) >= THREAD_PAGE / 2;
        let screen = self.view.clone();
        let rule = SweepRule::Section(screen.clone(), bucket);
        let sweep = early.then(|| self.start_sweep(rule.clone()));
        cx.notify();
        let scope = self.scope();
        let (view, cursor) = rest;
        self.write(
            cx,
            move |engine| -> anyhow::Result<(Vec<ThreadRef>, Vec<WireThread>, Option<ThreadCursor>)> {
                let now = chrono::Local::now();
                let mut refs = loaded;
                let mut after = Vec::new();
                let mut cursor = Some(cursor);
                // Newest first, so the section ends at the first older row; read
                // on until a page of rows after it is in hand
                'pages: while let Some(at) = cursor.take() {
                    let page = engine.store().list_threads(&ThreadQuery {
                        account_id: scope.clone(),
                        view: view.clone(),
                        cursor: Some(at),
                        limit: THREAD_PAGE,
                    })?;
                    cursor = page.next_cursor;
                    for t in page.threads {
                        let b = date_bucket_at(t.latest_date_ms, now);
                        if b == bucket && can_mark_done(&t) {
                            refs.push(t.thread_ref());
                            continue;
                        }
                        after.push(t);
                        if after.len() >= THREAD_PAGE && b > bucket {
                            let last = after.last().unwrap();
                            cursor = Some(ThreadCursor {
                                latest_date_ms: last.latest_date_ms,
                                account_id: last.account_id.clone(),
                                thread_key: last.thread_key.clone(),
                            });
                            break 'pages;
                        }
                    }
                }
                Ok((refs, after, cursor))
            },
            move |this, result, cx| {
                let (refs, after, cursor) = match result {
                    Ok(read) => read,
                    Err(err) => {
                        log::error!("mark section done failed: {err:#}");
                        if let Some(id) = sweep {
                            this.sweeps.retain(|w| w.id != id);
                        }
                        if let PageState::List(list) = &mut this.page {
                            list.loading = false;
                        }
                        this.reload_page(cx);
                        return;
                    }
                };
                let sweep = sweep.unwrap_or_else(|| this.start_sweep(rule));
                // Unless a reload replaced the list meanwhile, the rows after
                // the section follow straight on from it
                if let PageState::List(list) = &mut this.page {
                    if this.view == screen && list.seq == seq {
                        Rc::make_mut(&mut list.threads).extend(after);
                        list.has_more = cursor.is_some();
                        list.cursor = cursor;
                        list.loading = false;
                    }
                }
                this.drop_hidden_rows();
                cx.notify();
                this.write(
                    cx,
                    move |engine| -> anyhow::Result<Vec<ThreadRef>> {
                        if !refs.is_empty() {
                            engine.thread_action(&refs, ThreadAction::Archive)?;
                        }
                        Ok(refs)
                    },
                    move |this, result, cx| {
                        this.sweep_landed(sweep, result.is_ok(), cx);
                        match result {
                            Ok(refs) => this.all_done_toast(refs, cx),
                            Err(err) => log::error!("mark section done failed: {err:#}"),
                        }
                    },
                );
            },
        );
    }

    fn all_done_toast(&mut self, refs: Vec<ThreadRef>, cx: &mut Context<Self>) {
        if refs.is_empty() {
            return;
        }
        let undo: Handler = Rc::new(move |this, _, cx| this.thread_action(refs.clone(), ThreadAction::ToggleArchive, cx));
        self.show_toast("All done", Some(undo), cx);
    }

    pub fn delete_draft(&mut self, account_id: AccountId, hdr: MsgIdHeader, cx: &mut Context<Self>) {
        self.run(cx, "delete draft", move |engine| engine.delete_local(&account_id, &hdr));
    }

    /// Plain-text part: paragraphs, then the signature as its own paragraph
    pub fn with_signature_text(&self, text: &str) -> String {
        if self.signature.trim().is_empty() {
            return text.to_string();
        }
        format!("{}\n\n{}", text.trim_end(), self.signature)
    }

    pub fn with_signature_html(&self, html: &str) -> String {
        if self.signature.trim().is_empty() {
            return html.to_string();
        }
        format!("{html}<p>{}</p>", escape_html(&self.signature).replace('\n', "<br />"))
    }

    /// Queue a reply to `target` and return its Message-ID. Recipients and
    /// body are fixed now, so nothing during the undo window can change
    /// where it goes. If it can't be queued, `give_back` is to put it back
    /// where it was written.
    pub fn send_reply(
        &mut self,
        target: &WireMessage,
        thread: &[WireMessage],
        recipients: Recipients,
        written: &ReplyDraft,
        give_back: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> Option<(AccountId, MsgIdHeader)> {
        if written.text.trim().is_empty() || recipients.is_empty() || !self.connected() {
            return None;
        }
        let input = self.composed_input(Composition {
            recipients,
            subject: &replying::reply_subject(&target.subject),
            markdown: &written.text,
            quote: written.quote.get(),
            link: &ThreadLink::reply_to(target).within(thread),
            account_id: &target.account_id,
            message_id: Some(written.message_id.clone()),
            with_signature: true,
        })?;
        let (account_id, hdr) = (input.account_id.clone(), input.message_id_hdr.clone()?);
        let send_after = now_ms() + UNDO_SEND_MS;
        self.write(
            cx,
            move |engine| engine.queue_send(input, send_after),
            |this, result, cx| {
                if let Err(err) = result {
                    this.report_unsaved("Couldn't send the reply", &err, cx);
                    give_back(this, cx);
                }
            },
        );
        Some((account_id, hdr))
    }

    pub fn unsend(&mut self, account_id: AccountId, hdr: MsgIdHeader, cx: &mut Context<Self>) {
        self.run(cx, "undo send", move |engine| engine.cancel_send(&account_id, &hdr, false).map(|_| ()));
    }

    pub fn revert_to_draft(&mut self, m: &WireMessage, cx: &mut Context<Self>) {
        let (account_id, hdr) = (m.account_id.clone(), m.message_id_hdr.clone().unwrap_or_default());
        self.run(cx, "revert to draft", move |engine| engine.cancel_send(&account_id, &hdr, true).map(|_| ()));
    }

    pub fn retry_send(&mut self, m: &WireMessage, cx: &mut Context<Self>) {
        let (account_id, hdr) = (m.account_id.clone(), m.message_id_hdr.clone().unwrap_or_default());
        self.run(cx, "retry send", move |engine| engine.retry_send(&account_id, &hdr));
    }

    pub fn retry_outbox(&mut self, cx: &mut Context<Self>) {
        self.run(cx, "retry outbox", |engine| engine.retry_outbox(None));
    }

    pub fn discard_outbox(&mut self, cx: &mut Context<Self>) {
        self.write(
            cx,
            |engine| engine.discard_outbox(None),
            |this, result, cx| match result {
                // (No `write`: quitting needn't wait for Gmail)
                Ok(messages) => this.bg(cx, move |engine| engine.fetch_again(messages), |_, (), _| {}),
                Err(err) => log::error!("discard outbox failed: {err:#}"),
            },
        );
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.connected() {
            // (No `run`: nothing is lost if Flint quits meanwhile)
            self.bg(cx, |engine| engine.refresh(), |_, result, _| {
                if let Err(err) = result {
                    log::error!("refresh failed: {err:#}");
                }
            });
        }
    }

    /// Build the input for a written message: its Markdown as both parts,
    /// then the signature, then the quoted original
    pub fn composed_input(&self, m: Composition) -> Option<LocalMessageInput> {
        let account = self.account(m.account_id).or(self.accounts.first())?;
        let signed = m.with_signature && !self.signature.trim().is_empty();
        let mut text = markdown_to_text(m.markdown);
        let mut html = (!m.markdown.trim().is_empty()).then(|| markdown_to_html(m.markdown));
        if signed {
            text = self.with_signature_text(&text);
            // Over a quote the signature stands even when nothing else was written
            if html.is_some() || m.quote.is_some() {
                html = Some(self.with_signature_html(&html.unwrap_or_default()));
            }
        }
        Some(LocalMessageInput {
            account_id: account.id.clone(),
            message_id_hdr: Some(m.message_id.unwrap_or_else(make_message_id)),
            to: m.recipients.to,
            cc: m.recipients.cc,
            bcc: m.recipients.bcc,
            subject: if m.subject.trim().is_empty() { "(no subject)".into() } else { m.subject.to_string() },
            text: replying::with_quote_text(text.trim_start_matches('\n'), m.quote),
            html: replying::with_quote_html(html, m.quote),
            source: Some(m.markdown.to_string()),
            in_reply_to: m.link.in_reply_to.clone(),
            references: m.link.references.clone(),
            thread_id: m.link.thread_on(&account.id),
            category: Some(m.link.category),
            files: Vec::new(),
        })
    }

    // ---------- settings ----------

    pub fn persist_setting(&self, key: &'static str, value: String, cx: &mut Context<Self>) {
        self.run(cx, "save setting", move |engine| engine.store().set_setting(key, &value));
    }

    pub fn toggle_hide_done(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.hide_done = !self.hide_done;
        self.persist_setting(SETTING_HIDE_DONE, self.hide_done.to_string(), cx);
        let _ = window;
        cx.notify();
    }

    pub fn toggle_word_count(&mut self, cx: &mut Context<Self>) {
        self.show_word_count = !self.show_word_count;
        self.persist_setting(SETTING_WORD_COUNT, self.show_word_count.to_string(), cx);
        cx.notify();
    }

    // ---------- toast ----------

    pub fn show_toast(&mut self, text: impl Into<SharedString>, undo: Option<Handler>, cx: &mut Context<Self>) {
        self.show_toast_with(text, None, undo, cx);
    }

    /// A toast whose button says `action` (e.g. "Show") rather than "Undo"
    pub fn show_toast_with(
        &mut self,
        text: impl Into<SharedString>,
        action: Option<SharedString>,
        undo: Option<Handler>,
        cx: &mut Context<Self>,
    ) {
        self.toast_seq += 1;
        let id = self.toast_seq;
        self.toast = Some(Toast { id, text: text.into(), undo, action });
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(TOAST_MS)).await;
            this.update(cx, |this, cx| {
                if this.toast.as_ref().is_some_and(|t| t.id == id) {
                    this.toast = None;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub fn dismiss_toast(&mut self, cx: &mut Context<Self>) {
        self.toast = None;
        cx.notify();
    }

    // ---------- keyboard ----------

    /// True while a text field has focus (bare-key shortcuts must not fire)
    pub fn editing(&self, window: &Window, cx: &App) -> bool {
        match window.focused(cx) {
            Some(f) => f != self.focus,
            None => false,
        }
    }

    /// A key that is only a character does something: nothing is being
    /// written. A draft on screen may have lost the focus (text was selected
    /// above it, say) with its user still typing.
    pub fn bare_keys_act(&self, window: &Window, cx: &App) -> bool {
        let reply = match &self.page {
            PageState::Thread(t) => (t.reply_mode, t.waiting_reply.is_some()),
            _ => (ReplyMode::Collapsed, false),
        };
        !self.editing(window, cx) && self.search.is_none() && nothing_being_written(self.composer.is_some(), reply)
    }

    pub fn on_escape(&mut self, _: &Escape, window: &mut Window, cx: &mut Context<Self>) {
        // Topmost layer only: search > menus > composer > find > reply > back
        if self.search.is_some() {
            self.close_search(window, cx);
        } else if self.context_menu.is_some() || self.popover.is_some() {
            self.context_menu = None;
            self.popover = None;
            self.keep_writing(window, cx);
            cx.notify();
        } else if self.composer.is_some() {
            self.composer_close(window, cx);
        } else if self.close_find(window, cx) || self.reply_escape(window, cx) {
        } else if matches!(self.view, Screen::Thread(_) | Screen::Settings | Screen::Results(_)) {
            self.back(window, cx);
        } else if matches!(self.view, Screen::Group(_)) {
            self.go_inbox(window, cx);
        } else {
            cx.propagate();
        }
    }

    pub fn on_open_search(&mut self, _: &OpenSearch, window: &mut Window, cx: &mut Context<Self>) {
        self.open_search(window, cx);
    }

    pub fn on_open_search_slash(&mut self, _: &OpenSearchSlash, window: &mut Window, cx: &mut Context<Self>) {
        if !self.bare_keys_act(window, cx) {
            cx.propagate();
            return;
        }
        self.open_search(window, cx);
    }

    pub fn on_new_message(&mut self, _: &NewMessage, window: &mut Window, cx: &mut Context<Self>) {
        if self.search.is_some() {
            if self.compose_target().is_some() {
                // Search advertises ⌘N as "Compose to …"
                self.search_compose(window, cx);
                return;
            }
            self.close_search(window, cx);
        }
        // Inert while composing: re-opening would wipe unsaved edits
        if self.composer.is_none() && self.connected() {
            self.open_compose(None, None, window, cx);
        }
    }

    pub fn on_open_settings(&mut self, _: &OpenSettings, window: &mut Window, cx: &mut Context<Self>) {
        if self.composer.is_none() {
            self.open_settings(window, cx);
        }
    }

    fn folder_shortcut(&mut self, folder: FolderView, window: &mut Window, cx: &mut Context<Self>) {
        if !self.bare_keys_act(window, cx) {
            cx.propagate();
            return;
        }
        self.open_folder(folder, window, cx);
    }

    pub fn on_go_pins(&mut self, _: &GoPins, window: &mut Window, cx: &mut Context<Self>) {
        self.folder_shortcut(FolderView::Pins, window, cx);
    }

    pub fn on_go_drafts(&mut self, _: &GoDrafts, window: &mut Window, cx: &mut Context<Self>) {
        self.folder_shortcut(FolderView::Drafts, window, cx);
    }

    pub fn on_go_sent(&mut self, _: &GoSent, window: &mut Window, cx: &mut Context<Self>) {
        self.folder_shortcut(FolderView::Sent, window, cx);
    }

    /// Saved once the keys settle, so a burst of presses can't land out of order
    fn apply_zoom(&mut self, _zoom: f32, cx: &mut Context<Self>) {
        self.zoom_save = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(400)).await;
            this.update(cx, |this, cx| {
                this.persist_setting(SETTING_ZOOM, crate::zoom::zoom().to_string(), cx)
            })
            .ok();
        }));
        cx.notify();
    }

    pub fn on_zoom_in(&mut self, _: &ZoomIn, _: &mut Window, cx: &mut Context<Self>) {
        let z = crate::zoom::step(1);
        self.apply_zoom(z, cx);
    }

    pub fn on_zoom_out(&mut self, _: &ZoomOut, _: &mut Window, cx: &mut Context<Self>) {
        let z = crate::zoom::step(-1);
        self.apply_zoom(z, cx);
    }

    pub fn on_zoom_reset(&mut self, _: &ZoomReset, _: &mut Window, cx: &mut Context<Self>) {
        let z = crate::zoom::set_zoom(1.0);
        self.apply_zoom(z, cx);
    }

    pub fn on_send(&mut self, _: &SendMessage, window: &mut Window, cx: &mut Context<Self>) {
        if self.composer.is_some() {
            self.composer_send(window, cx);
        } else {
            self.reply_send(window, cx);
        }
    }
}

/// Does `action` take a conversation out of the `view` list? Only for the
/// actions each list offers on its rows; anything unsure stays until reload.
/// Which rows a bulk clear takes
#[derive(Debug, Clone, PartialEq)]
enum SweepRule {
    /// One date section of one list
    Section(Screen, DateBucket),
    /// A smart-inbox group: its page, and its bundle on the inbox
    Category(Category),
}

/// Rows to leave off the list: refs a pending action took off, and sweeps
struct RowFilter {
    refs: std::collections::HashSet<ThreadRef>,
    sweeps: Vec<Sweep>,
}

impl RowFilter {
    fn shows(&self, t: &WireThread, now: chrono::DateTime<chrono::Local>) -> bool {
        !self.refs.contains(&t.thread_ref()) && !self.sweeps.iter().any(|w| w.takes(t, now))
    }
}

/// Most extra pages a load reads past rows that would only hide
const HIDDEN_PAGES_MAX: usize = 40;

#[derive(Clone)]
struct Sweep {
    id: u64,
    account: Option<AccountId>,
    rule: SweepRule,
    /// `list_seq` when the write landed, as for `hidden`
    landed: Option<u64>,
}

impl Sweep {
    fn applies_to(&self, view: &Screen) -> bool {
        match &self.rule {
            SweepRule::Section(screen, _) => screen == view,
            // Important mail of the category stays in the inbox, so only its
            // own page loses rows (the inbox loses just its bundle line)
            SweepRule::Category(c) => matches!(view, Screen::Group(g) if g == c),
        }
    }

    fn takes(&self, t: &WireThread, now: chrono::DateTime<chrono::Local>) -> bool {
        self.account.as_ref().is_none_or(|a| *a == t.account_id)
            && can_mark_done(t)
            && match &self.rule {
                SweepRule::Section(_, bucket) => date_bucket_at(t.latest_date_ms, now) == *bucket,
                SweepRule::Category(c) => *c == t.category,
            }
    }
}

fn removes_from(action: ThreadAction, view: &Screen, hide_done: bool) -> bool {
    use ThreadAction::*;
    match view {
        Screen::Inbox | Screen::Group(_) => matches!(action, Trash | Spam) || (action == Archive && hide_done),
        Screen::Folder(FolderView::Pins) => matches!(action, ToggleFlagged | Trash | Spam),
        Screen::Folder(FolderView::Archive) => matches!(action, ToggleArchive | Trash | Spam),
        Screen::Folder(FolderView::Trash) => matches!(action, Inbox | Spam),
        Screen::Folder(FolderView::Spam) => matches!(action, Inbox | Trash),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::nothing_being_written;
    use crate::views::thread::ReplyMode::{Collapsed, Full, Open};

    #[test]
    fn letters_do_nothing_while_something_is_being_written() {
        assert!(nothing_being_written(false, (Collapsed, false)));
        for (composing, reply) in [(true, (Collapsed, false)), (false, (Open, false)), (false, (Full, false)), (false, (Collapsed, true)), (true, (Open, true))] {
            assert!(!nothing_being_written(composing, reply), "{composing} {reply:?}");
        }
    }
}
