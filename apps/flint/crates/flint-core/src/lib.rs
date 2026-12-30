//! Flint's backend: the mail store, sync (Gmail's REST API, or IMAP/SMTP for
//! iCloud, both behind `google::gmail::GmailApi`), and the outbox.
//!
//! Two handles make up the public surface the GPUI app uses:
//!
//! - [`Store`]: the SQLite mail store
//!   (`~/Library/Application Support/flint/mail.db`, `user_version` 6).
//!   Every read the UI makes goes through it. Reads use their own WAL read
//!   connections, so they never wait on sync writes. Safe to call from any
//!   thread; calls block, so the UI runs them on a background executor.
//! - [`Engine`]: the sync engine and outbox (the Gmail side). Every user
//!   intent is written to SQLite first and then drained to Gmail. Methods
//!   block until their local effect is durable; network-bound ones
//!   (`get_thread`, `add_account`, `refresh`, `fetch_again`) block until
//!   the network part finishes too.
//!
//! The engine tells the UI that the store changed through the `on_change`
//! callback given to [`Engine::build`]: sync traffic is throttled (trailing
//! edge, 800 ms), user-initiated writes fire immediately. The UI re-runs
//! whatever queries it has on screen when it fires.

pub mod address;
pub mod attachments;
pub mod clock;
pub mod db;
pub mod google;
pub mod ids;
pub mod imap;
pub mod mime;
pub mod notify;
pub mod outbox;
pub mod outgoing;
pub mod queries;
pub mod search;
pub mod secrets;
pub mod storage;
pub mod sync;
pub mod types;

#[cfg(test)]
mod tests;

pub use address::one_line;
pub use imap::{looks_like_app_password, ImapConfig};
pub use sync::NewImapAccount;
pub use types::*;

use anyhow::Result;
use clock::Clock;
use db::Db;
use notify::Notifier;
use outbox::Outbox;
use secrets::SecretBox;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use storage::compactor::{Compactor, CompactorOptions};
use sync::SyncEngine;

/// Flint's folders: `flint` for data and caches, `Flint` for logs; `$FLINT_DB`
/// moves a run's store, caches and log beside the file it names
pub const DIRS: kiln_core::dirs::AppDirs = kiln_core::dirs::AppDirs::new("flint").logs_name("Flint").profile_env("FLINT_DB");

/// The local mail store
pub struct Store {
    pub(crate) db: Arc<Db>,
}

impl Store {
    /// `~/Library/Application Support/flint/mail.db`, or `$FLINT_DB` when set.
    pub fn default_path() -> PathBuf {
        DIRS.profile().unwrap_or_else(|| DIRS.data_dir().join("mail.db"))
    }

    /// Open (or create) the store and bring it to the current schema.
    /// Refresh tokens are sealed with the app's keychain key (read
    /// lazily, on the first token read or write).
    pub fn open(path: &Path) -> Result<Arc<Store>> {
        Store::open_with(path, clock::system(), Arc::new(secrets::KeychainSecrets::default()))
    }

    /// [`Store::open`] with an explicit clock and token sealer (tests, tools)
    pub fn open_with(path: &Path, clock: Arc<dyn Clock>, secrets: Arc<dyn SecretBox>) -> Result<Arc<Store>> {
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir)?;
        }
        Ok(Arc::new(Store { db: Arc::new(Db::open(path, clock, secrets)?) }))
    }

    /// The query layer underneath, for tools and tests
    pub fn db(&self) -> &Arc<Db> {
        &self.db
    }

    pub fn list_accounts(&self) -> Result<Vec<WireAccount>> {
        self.db.list_accounts()
    }

    /// One page of conversations, newest first, keyset-paged
    pub fn list_threads(&self, query: &ThreadQuery) -> Result<ThreadPage> {
        self.db.list_threads(query)
    }

    /// The smart inbox's bundle rows
    pub fn inbox_overview(&self, account_id: Option<&AccountId>, include_archived: bool) -> Result<InboxOverview> {
        self.db.inbox_overview(account_id, include_archived)
    }

    /// Every message in a conversation, oldest first, exactly as stored (no
    /// body fetch; see [`Engine::get_thread`])
    pub fn thread_messages(&self, thread: &ThreadRef) -> Result<Vec<WireMessage>> {
        self.db.query_thread(&thread.account_id, &thread.thread_key)
    }

    /// Recent inbox mail with HTML bodies, newest first, for image prefetch
    pub fn prefetch_candidates(&self, since_ms: i64, limit: usize) -> Result<Vec<PrefetchCandidate>> {
        self.db.prefetch_candidates(since_ms, limit)
    }

    /// How each sender's mail has been read since `since_ms`
    pub fn sender_reads(&self, since_ms: i64) -> Result<std::collections::HashMap<(AccountId, String), SenderReads>> {
        self.db.sender_reads(since_ms)
    }

    /// Full-text search, best match first, one row per conversation
    pub fn search_threads(&self, query: &str, account_id: Option<&AccountId>, limit: usize) -> Result<Vec<SearchResult>> {
        self.db.search_threads(query, account_id, limit)
    }

    /// Drafts as individual messages, newest first
    pub fn list_drafts(&self, account_id: Option<&AccountId>) -> Result<Vec<DraftRow>> {
        self.db.list_draft_rows(account_id)
    }

    /// One message in full, by its row (a draft opened from the list)
    pub fn message(&self, id: MessageId) -> Result<Option<WireMessage>> {
        self.db.get_message_wire_by_id(id)
    }

    /// What the user typed in a draft written here (see [`Db::draft_source`])
    pub fn draft_source(&self, id: MessageId) -> Result<Option<String>> {
        self.db.draft_source(id)
    }

    pub fn list_contacts(&self, account_id: Option<&AccountId>) -> Result<Vec<WireContact>> {
        self.db.list_contacts(account_id)
    }

    /// Everyone written to or heard from, across all accounts (see [`Correspondent`])
    pub fn correspondents(&self) -> Result<Vec<Correspondent>> {
        self.db.correspondents()
    }

    pub fn unread_counts(&self) -> Result<Vec<UnreadCount>> {
        self.db.unread_counts()
    }

    /// One message by its Message-ID header (drafts the composer edits)
    pub fn message_by_hdr(&self, account_id: &AccountId, hdr: &MsgIdHeader) -> Result<Option<WireMessage>> {
        self.db.get_message_wire_by_hdr(account_id, hdr)
    }

    /// User settings (the `setting:` slice of the config table, prefix stripped)
    pub fn settings(&self) -> Result<HashMap<String, String>> {
        self.db.get_settings()
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        self.db.set_setting(key, value)
    }
}

struct EngineInner {
    store: Arc<Store>,
    /// Downloaded attachments (see `attachments::default_cache_dir`)
    attachment_dir: PathBuf,
    /// Copies of files attached to drafts and sends (see `outgoing`)
    outgoing_dir: PathBuf,
    runtime: Option<tokio::runtime::Runtime>,
    sync: Arc<SyncEngine>,
    outbox: Arc<Outbox>,
    compactor: Compactor,
}

impl EngineInner {
    fn rt(&self) -> &tokio::runtime::Runtime {
        self.runtime.as_ref().expect("engine runtime")
    }
}

impl Drop for EngineInner {
    fn drop(&mut self) {
        self.compactor.stop();
        if let Some(rt) = self.runtime.take() {
            rt.shutdown_background();
        }
    }
}

/// Sync engine + outbox, running on their own threads
#[derive(Clone)]
pub struct Engine {
    inner: Arc<EngineInner>,
}

impl Engine {
    /// Start background sync (backfill, body fill, 60 s delta), the outbox
    /// worker, and the body compactor. Until this is called (once), nothing is
    /// sent: what is written waits in the outbox.
    pub fn start_background_work(&self) {
        let inner = &self.inner;
        let handle = inner.rt().handle().clone();
        inner.sync.start_scheduler();
        inner.outbox.start();
        // Compresses pre-v3 bodies in the background; a no-op once they are all done
        inner.compactor.start(&handle);
        let sweeper = self.clone();
        handle.spawn_blocking(move || sweeper.sweep_outgoing());
    }

    /// Wire everything up without starting background work. `on_change` may be
    /// called from any thread.
    pub fn build(store: Arc<Store>, on_change: impl Fn() + Send + Sync + 'static) -> Engine {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .thread_name("flint-engine")
            .enable_all()
            .build()
            .expect("starting the engine runtime");
        let handle = runtime.handle().clone();
        let notifier = Arc::new(Notifier::new(on_change, Some(handle.clone())));
        let http = reqwest::Client::builder()
            .user_agent(concat!("flint/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(std::time::Duration::from_secs(20))
            .timeout(std::time::Duration::from_secs(120))
            .build()
            .expect("building the HTTP client");
        let db = store.db.clone();
        let sync = Arc::new(SyncEngine::new(db.clone(), notifier.clone(), handle.clone(), http));
        let s = sync.clone();
        let outbox = Arc::new(Outbox::new(db.clone(), Arc::new(move |id| s.api(id)), notifier, Some(handle)));
        let compactor = Compactor::new(CompactorOptions::for_db(db));
        Engine {
            inner: Arc::new(EngineInner {
                store,
                attachment_dir: attachments::default_cache_dir(),
                outgoing_dir: outgoing::default_dir(),
                runtime: Some(runtime),
                sync,
                outbox,
                compactor,
            }),
        }
    }

    /// [`Engine::build`] with downloads kept in `dir`, and attached files
    /// copied beside it (tests)
    #[cfg(test)]
    pub(crate) fn build_with_attachment_dir(store: Arc<Store>, dir: PathBuf) -> Engine {
        let mut engine = Engine::build(store, || {});
        let inner = Arc::get_mut(&mut engine.inner).expect("sole owner");
        inner.outgoing_dir = dir.with_extension("outgoing");
        inner.attachment_dir = dir;
        engine
    }

    #[cfg(test)]
    pub(crate) fn sync_engine(&self) -> &Arc<SyncEngine> {
        &self.inner.sync
    }

    fn block_on<F: std::future::Future>(&self, f: F) -> F::Output {
        self.inner.rt().block_on(f)
    }

    pub fn store(&self) -> &Arc<Store> {
        &self.inner.store
    }

    /// Fetch the bodies a thread is still missing (errors are logged, not
    /// returned: offline, the thread shows what it has), then return it.
    pub fn get_thread(&self, thread: &ThreadRef) -> Result<Vec<WireMessage>> {
        let sync = self.inner.sync.clone();
        if let Err(e) = self.block_on(sync.ensure_bodies(&thread.account_id, &thread.thread_key)) {
            log::warn!("[engine] body fetch on open failed: {e:#}");
        }
        self.inner.store.thread_messages(thread)
    }

    /// Look for `query` on the mail servers: every account in scope, or go on
    /// from an earlier round's `next`. Mail found that the store didn't hold
    /// is in it when this returns. An account that can't be asked is counted,
    /// not an error; the local results stand without it.
    pub fn search_servers(&self, query: &str, account_id: Option<&AccountId>, next: Option<Vec<(AccountId, Option<String>)>>) -> Result<ServerSearch> {
        let db = &self.inner.store.db;
        let parsed = search::SearchQuery::parse(query, db.now());
        let mut out = ServerSearch::default();
        if parsed.is_empty() {
            return Ok(out);
        }
        let ask = match next {
            Some(next) => next,
            None => db
                .list_accounts()?
                .into_iter()
                .filter(|a| account_id.is_none_or(|id| *id == a.id))
                .map(|a| (a.id, None))
                .collect(),
        };
        let sync = &self.inner.sync;
        let rounds = ask.into_iter().map(|(id, token)| {
            let parsed = &parsed;
            async move { (sync.search_server(&id, parsed, token).await, id) }
        });
        for (round, id) in self.block_on(futures::future::join_all(rounds)) {
            match round {
                Ok((hits, token)) => {
                    out.hits.extend(hits);
                    if token.is_some() {
                        out.next.push((id, token));
                    }
                }
                Err(e) => {
                    log::warn!("[engine] search on the server failed for {id}: {e:#}");
                    out.failed += 1;
                }
            }
        }
        Ok(out)
    }

    /// Apply an intent to whole conversations: mirrored locally at once, queued for Gmail
    pub fn thread_action(&self, threads: &[ThreadRef], action: ThreadAction) -> Result<()> {
        let db = &self.inner.store.db;
        for t in threads {
            for r in db.resolve_thread_action(t, action)? {
                self.inner.outbox.apply_action(&t.account_id, &r.gmail_ids, r.action, r.value)?;
            }
        }
        Ok(())
    }

    /// Store a draft (local row + queued push to Gmail Drafts); returns its Message-ID
    /// Save a draft. A file that can't be read is left out: the draft is
    /// saved without it, and the error names it.
    pub fn save_draft(&self, input: LocalMessageInput) -> Result<MsgIdHeader> {
        let (input, unreadable) = self.stage_files(input);
        let hdr = self.inner.outbox.save_draft(&input)?;
        if !unreadable.is_empty() {
            anyhow::bail!("Couldn't read {}, so the draft was saved without it", outgoing::name_files(&unreadable));
        }
        Ok(hdr)
    }

    /// Copy newly attached files into Flint's folder (see `outgoing`); the
    /// names of those that couldn't be read
    fn stage_files(&self, mut input: LocalMessageInput) -> (LocalMessageInput, Vec<String>) {
        if input.files.is_empty() {
            return (input, Vec::new());
        }
        let staged = outgoing::stage(&input.files, &self.inner.outgoing_dir);
        input.files = staged.files;
        (input, staged.unreadable)
    }

    /// The files Flint attached to a local message (a draft being
    /// reopened); None for a draft made elsewhere, whose files are Gmail's
    pub fn outgoing_files(&self, id: MessageId) -> Result<Option<Vec<OutgoingFile>>> {
        self.inner.store.db.outgoing_files(id)
    }

    /// A message's files and in-body images, ready to go out with another
    /// one (a forward, or a draft made elsewhere): downloaded now if they
    /// aren't on disk yet. All of them or an error: a forward never quietly
    /// loses a file.
    pub fn message_files(&self, id: MessageId) -> Result<Vec<OutgoingFile>> {
        let m = self.inner.store.message(id)?.ok_or_else(|| anyhow::anyhow!("This message is no longer here"))?;
        // Not sent yet: Flint's own copies
        let gmail_id = match (&m.gmail_id, m.state) {
            (Some(g), MessageState::Synced | MessageState::Sent) => g.clone(),
            (Some(g), _) if self.outgoing_files(id)?.is_none() => g.clone(),
            _ => return Ok(self.outgoing_files(id)?.unwrap_or_default()),
        };
        // Not recorded yet (mail synced before attachments were, or sent just now)
        let unknown = !m.attachments_known() || m.state == MessageState::Sent;
        let mut parts = m.attachments;
        if unknown {
            let sync = self.inner.sync.clone();
            let (a, ids) = (m.account_id.clone(), [gmail_id.to_string()]);
            self.block_on(async move { sync.fetch_attachment_meta(&a, &ids).await })?;
            parts = self.inner.store.db.message_attachments(&m.account_id, &gmail_id)?;
        }
        parts
            .iter()
            .map(|att| {
                let path = self.download_attachment(&m.account_id, &gmail_id, att)?;
                let size = std::fs::metadata(&path).map(|f| f.len()).unwrap_or(att.size);
                Ok(OutgoingFile {
                    filename: att.display_name(),
                    mime_type: att.mime_type.clone(),
                    size,
                    path,
                    content_id: att.content_id.clone().filter(|_| att.inline),
                })
            })
            .collect()
    }

    /// Delete copies of attached files no message refers to any more
    pub fn sweep_outgoing(&self) {
        match self.inner.store.db.outgoing_paths() {
            Ok(referenced) => {
                let n = outgoing::sweep(&self.inner.outgoing_dir, &referenced);
                if n > 0 {
                    log::info!("[outgoing] removed {n} unused attachment copies");
                }
            }
            Err(e) => log::warn!("[outgoing] sweep skipped: {e:#}"),
        }
    }

    /// Delete a local message (draft or failed send), and its Gmail draft if any
    pub fn delete_local(&self, account_id: &AccountId, hdr: &MsgIdHeader) -> Result<()> {
        self.inner.outbox.delete_local(account_id, hdr)
    }

    /// Queue a message to leave at `send_after_ms` (now, or the end of an undo window)
    /// A file that can't be read keeps the message from going: it's saved
    /// as a draft (without that file) and the error says so.
    pub fn queue_send(&self, input: LocalMessageInput, send_after_ms: i64) -> Result<MsgIdHeader> {
        let (input, unreadable) = self.stage_files(input);
        if !unreadable.is_empty() {
            self.inner.outbox.save_draft(&input)?;
            anyhow::bail!("Couldn't read {}, so the message wasn't sent. It's in Drafts", outgoing::name_files(&unreadable));
        }
        self.inner.outbox.queue_send(&input, send_after_ms)
    }

    /// Pull a queued/failed message back; false once it is sending or sent
    pub fn cancel_send(&self, account_id: &AccountId, hdr: &MsgIdHeader, as_draft: bool) -> Result<bool> {
        self.inner.outbox.cancel_send(account_id, hdr, as_draft)
    }

    pub fn retry_send(&self, account_id: &AccountId, hdr: &MsgIdHeader) -> Result<()> {
        self.inner.outbox.retry_send(account_id, hdr)
    }

    /// Ops that have hit at least one error (still retrying, or parked)
    pub fn list_outbox(&self) -> Result<Vec<WireOp>> {
        self.inner.outbox.list_troubled()
    }

    pub fn retry_outbox(&self, ids: Option<Vec<OpId>>) -> Result<()> {
        self.inner.outbox.retry(ids.as_deref())
    }

    /// Drop ops; returns the messages to [`fetch_again`](Self::fetch_again),
    /// so local state matches Gmail
    pub fn discard_outbox(&self, ids: Option<Vec<OpId>>) -> Result<Vec<(AccountId, Vec<RemoteId>)>> {
        self.inner.outbox.discard(ids.as_deref())
    }

    /// Take over these messages as Gmail has them now
    pub fn fetch_again(&self, messages: Vec<(AccountId, Vec<RemoteId>)>) {
        let outbox = self.inner.outbox.clone();
        self.block_on(async move { outbox.fetch_again(messages).await })
    }

    /// Browser OAuth flow; returns once the account exists and is syncing
    pub fn add_account(&self) -> Result<WireAccount> {
        let sync = self.inner.sync.clone();
        self.block_on(async move { sync.add_account().await })
    }

    /// Check an IMAP login (iCloud preset unless `config` says otherwise),
    /// then add the account; returns once it exists and is syncing
    pub fn add_imap_account(&self, req: sync::NewImapAccount) -> Result<WireAccount> {
        let sync = self.inner.sync.clone();
        self.block_on(async move { sync.add_imap_account(req).await })
    }

    pub fn remove_account(&self, account_id: &AccountId) -> Result<()> {
        self.inner.sync.remove_account(account_id)
    }

    /// Delta-sync every account now
    pub fn refresh(&self) -> Result<()> {
        let sync = self.inner.sync.clone();
        self.block_on(async move { sync.delta_all().await });
        Ok(())
    }

    pub fn sync_status(&self) -> Result<Vec<SyncStatus>> {
        self.inner.sync.status()
    }

    // ---------- attachments ----------

    /// Where an attachment's file is kept once downloaded
    pub fn attachment_path(&self, account_id: &AccountId, gmail_id: &RemoteId, att: &Attachment) -> PathBuf {
        attachments::cache_path(&self.inner.attachment_dir, account_id, gmail_id, att)
    }

    /// The downloaded file, if it has been downloaded (no network)
    pub fn cached_attachment(&self, account_id: &AccountId, gmail_id: &RemoteId, att: &Attachment) -> Option<PathBuf> {
        Some(self.attachment_path(account_id, gmail_id, att)).filter(|p| p.is_file())
    }

    /// The attachment as a file on disk: the one downloaded before, else
    /// fetched from the server now (blocks until it is written)
    pub fn download_attachment(&self, account_id: &AccountId, gmail_id: &RemoteId, att: &Attachment) -> Result<PathBuf> {
        let path = self.attachment_path(account_id, gmail_id, att);
        if path.is_file() {
            return Ok(path);
        }
        let sync = self.inner.sync.clone();
        let (a, g, at) = (account_id.clone(), gmail_id.clone(), att.clone());
        let bytes = self.block_on(async move { sync.fetch_attachment(&a, &g, &at).await })?;
        attachments::write_file(&path, &bytes)?;
        log::info!("[attachments] downloaded {} bytes", bytes.len());
        Ok(path)
    }

    /// A copy in `~/Downloads` under a free name (downloading it first if
    /// needed); returns where it went
    pub fn save_attachment(&self, account_id: &AccountId, gmail_id: &RemoteId, att: &Attachment) -> Result<PathBuf> {
        let src = self.download_attachment(account_id, gmail_id, att)?;
        Ok(attachments::save_copy(&src, &attachments::downloads_dir(), &att.display_name())?)
    }
}
