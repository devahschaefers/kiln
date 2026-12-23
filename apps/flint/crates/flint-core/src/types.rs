//! Wire types shared by the store, the engine, and the UI. Times are unix
//! ms (`i64`).
//!
//! The serde attributes matter only where a value is persisted as JSON in
//! SQLite (mailboxes in `to_json`/`cc_json`/`reply_to_json`, op payloads):
//! those must stay byte-compatible with the rows already in the database.

pub use crate::ids::*;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::sync::Arc;

/// A closed set of values stored as TEXT: `as_str`/`parse` give the stored
/// spelling, and `ToSql`/`FromSql` read and write it. With a `fallback`, a
/// value this build does not know reads as that (logged), as the old string
/// parsers did; without one it is a read error.
macro_rules! text_enum {
    ($ty:ident, fallback = $fallback:expr, { $($variant:ident => $text:literal),+ $(,)? }) => {
        $crate::types::text_enum!(@common $ty, { $($variant => $text),+ });

        impl rusqlite::types::FromSql for $ty {
            fn column_result(v: rusqlite::types::ValueRef<'_>) -> rusqlite::types::FromSqlResult<Self> {
                let s = v.as_str()?;
                Ok($ty::parse(s).unwrap_or_else(|| {
                    let fallback: $ty = $fallback;
                    log::warn!("[db] unknown {} {s:?}; treating as {fallback}", stringify!($ty));
                    fallback
                }))
            }
        }
    };
    ($ty:ident, { $($variant:ident => $text:literal),+ $(,)? }) => {
        $crate::types::text_enum!(@common $ty, { $($variant => $text),+ });

        impl rusqlite::types::FromSql for $ty {
            fn column_result(v: rusqlite::types::ValueRef<'_>) -> rusqlite::types::FromSqlResult<Self> {
                let s = v.as_str()?;
                $ty::parse(s).ok_or_else(|| {
                    rusqlite::types::FromSqlError::Other(format!("unknown {} {s:?}", stringify!($ty)).into())
                })
            }
        }
    };
    (@common $ty:ident, { $($variant:ident => $text:literal),+ }) => {
        impl $ty {
            pub const ALL: &'static [$ty] = &[$($ty::$variant),+];

            pub fn as_str(self) -> &'static str {
                match self {
                    $($ty::$variant => $text),+
                }
            }

            pub fn parse(s: &str) -> Option<$ty> {
                match s {
                    $($text => Some($ty::$variant),)+
                    _ => None,
                }
            }
        }

        impl std::fmt::Display for $ty {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.as_str())
            }
        }

        impl rusqlite::types::ToSql for $ty {
            fn to_sql(&self) -> rusqlite::Result<rusqlite::types::ToSqlOutput<'_>> {
                Ok(rusqlite::types::ToSqlOutput::Borrowed(rusqlite::types::ValueRef::Text(self.as_str().as_bytes())))
            }
        }
    };
}
pub(crate) use text_enum;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Folder {
    Inbox = 0,
    Archive = 1,
    Sent = 2,
    Drafts = 3,
    Trash = 4,
    Spam = 5,
}

text_enum!(Folder, fallback = Folder::Archive, {
    Inbox => "inbox",
    Archive => "archive",
    Sent => "sent",
    Drafts => "drafts",
    Trash => "trash",
    Spam => "spam",
});

/// Label-level actions the outbox writes back to Gmail
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MailAction {
    Seen,
    Flagged,
    Archive,
    Unarchive,
    Trash,
    Spam,
    Inbox,
}

text_enum!(MailAction, {
    Seen => "seen",
    Flagged => "flagged",
    Archive => "archive",
    Unarchive => "unarchive",
    Trash => "trash",
    Spam => "spam",
    Inbox => "inbox",
});

/// Lifecycle of a message row
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MessageState {
    Synced,
    Draft,
    Queued,
    Sending,
    Sent,
    Failed,
}

text_enum!(MessageState, fallback = MessageState::Synced, {
    Synced => "synced",
    Draft => "draft",
    Queued => "queued",
    Sending => "sending",
    Sent => "sent",
    Failed => "failed",
});

/// Outbox operation kinds (stored as text in `ops.kind`)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpKind {
    Action,
    Send,
    DraftPut,
    DraftDelete,
}

text_enum!(OpKind, {
    Action => "action",
    Send => "send",
    DraftPut => "draft_put",
    DraftDelete => "draft_delete",
});

/// The smart inbox's buckets (`messages.category`). Gmail's tabs and IMAP
/// list headers sort mail into these; anything else is mail from people.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Category {
    #[default]
    People,
    Notifications,
    Invites,
}

text_enum!(Category, fallback = Category::People, {
    People => "people",
    Notifications => "notifications",
    Invites => "invites",
});

impl Category {
    /// Its name in the UI
    pub fn label(self) -> &'static str {
        match self {
            Category::People => "People",
            Category::Notifications => "Notifications",
            Category::Invites => "Invites",
        }
    }

    /// Where its bundle sits on the smart inbox, first to last
    pub fn overview_rank(self) -> u8 {
        match self {
            Category::Notifications => 0,
            Category::People => 1,
            Category::Invites => 2,
        }
    }
}

/// Which kind of server an account syncs with (`accounts.provider`, and
/// `provider` in an IMAP account's config JSON)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    #[default]
    Gmail,
    Icloud,
    /// Any other IMAP/SMTP server
    Imap,
}

text_enum!(Provider, fallback = Provider::Gmail, {
    Gmail => "gmail",
    Icloud => "icloud",
    Imap => "imap",
});

impl Provider {
    /// Its name in the UI
    pub fn label(self) -> &'static str {
        match self {
            Provider::Gmail => "Gmail",
            Provider::Icloud => "iCloud",
            Provider::Imap => "IMAP",
        }
    }
}

/// RFC 5322 name-addr. Serialized exactly like JSON.stringify of the TS
/// object: `name` is omitted when absent.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub struct Mailbox {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub address: String,
}

impl Mailbox {
    pub fn new(name: Option<String>, address: impl Into<String>) -> Self {
        Mailbox { name, address: address.into() }
    }
}

impl fmt::Display for Mailbox {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.name {
            Some(n) => write!(f, "{n} <{}>", self.address),
            None => write!(f, "{}", self.address),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WireAccount {
    pub id: AccountId,
    pub email: String,
    /// Google profile display name
    pub name: String,
    /// 0xRRGGBB (stored as CSS hex, `#4E9BF5`)
    pub color: u32,
    pub backfill_done: bool,
    pub provider: Provider,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WireMessage {
    /// The stored row; stable for the message's life in this store
    pub id: MessageId,
    pub account_id: AccountId,
    pub gmail_id: Option<RemoteId>,
    pub thread_id: Option<ThreadKey>,
    /// Gmail's thread id, or the Message-ID for local mail; unique per account
    pub thread_key: ThreadKey,
    pub message_id_hdr: Option<MsgIdHeader>,
    pub in_reply_to: Option<MsgIdHeader>,
    pub references: Vec<MsgIdHeader>,
    pub from: Mailbox,
    pub to: Vec<Mailbox>,
    pub cc: Vec<Mailbox>,
    /// Blind copies: only on the user's own drafts and sent mail
    pub bcc: Vec<Mailbox>,
    pub reply_to: Option<Mailbox>,
    pub subject: String,
    pub date_ms: i64,
    pub snippet: String,
    pub body_text: String,
    /// Shared with the renderer's documents, never copied
    pub body_html: Option<Arc<str>>,
    pub folder: Folder,
    pub seen: bool,
    pub flagged: bool,
    pub answered: bool,
    pub category: Category,
    pub important: bool,
    pub state: MessageState,
    pub send_after_ms: Option<i64>,
    pub send_error: Option<String>,
    /// Its attachments, inline images included (see [`Attachment::inline`]);
    /// empty when it has none or they are not known yet
    pub attachments: Vec<Attachment>,
    /// What of it the store holds
    pub downloaded: Downloaded,
}

/// A row of the Drafts list: what it shows, without the body. Opening one
/// reads the full message by `id`.
#[derive(Debug, Clone, PartialEq)]
pub struct DraftRow {
    pub id: MessageId,
    pub account_id: AccountId,
    pub message_id_hdr: Option<MsgIdHeader>,
    pub to: Vec<Mailbox>,
    pub subject: String,
    pub date_ms: i64,
}

/// Which parts of a message are here, in one byte
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Downloaded(u8);

impl Downloaded {
    pub const ALL: Self = Self::new(true, true);

    pub const fn new(body: bool, attachments: bool) -> Self {
        Self(body as u8 | (attachments as u8) << 1)
    }
}

impl WireMessage {
    /// Whether the body was downloaded; until then the two bodies are empty
    pub fn body_known(&self) -> bool {
        self.downloaded.0 & 1 != 0
    }

    /// Whether `attachments` is known (filled in the background for mail
    /// synced before attachments were recorded)
    pub fn attachments_known(&self) -> bool {
        self.downloaded.0 & 2 != 0
    }

    /// The attachments offered as files (inline images the body shows are not)
    pub fn file_attachments(&self) -> impl Iterator<Item = &Attachment> {
        self.attachments.iter().filter(|a| !a.inline)
    }
}

/// A part of a message that is neither its text nor its HTML body: a file,
/// or an image the HTML shows inline through a `cid:` reference. Only the
/// description is stored; the bytes are fetched when asked for
/// (`Engine::download_attachment`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Attachment {
    /// Position among the message's attachments, in structure order
    pub idx: u32,
    /// Gmail's `partId` ("1", "0.2", or "" for a whole-message part), or the
    /// IMAP body section ("2", "1.2")
    pub part_id: String,
    /// As the sender named it; may be empty (see [`Attachment::display_name`])
    pub filename: String,
    /// Lowercased, e.g. "application/pdf"
    pub mime_type: String,
    /// Bytes once decoded (for IMAP, estimated from the encoded size)
    pub size: u64,
    /// Content-ID, without angle brackets
    pub content_id: Option<String>,
    /// Content-Disposition type as sent: "inline", "attachment", or none
    pub disposition: Option<String>,
    /// Shown inside the body (an image the HTML references by `cid:`), so
    /// not offered as a file
    pub inline: bool,
    /// Gmail's attachmentId. It can change between fetches, so a failed one
    /// is refreshed from the message's parts (located by `part_id`).
    pub fetch_id: Option<String>,
    /// IMAP: the part's Content-Transfer-Encoding, to decode what is fetched
    pub encoding: Option<String>,
}

impl Attachment {
    /// The name to show and save under: the sender's, else one made from the type
    pub fn display_name(&self) -> String {
        let name = self.filename.trim();
        if !name.is_empty() {
            return name.to_string();
        }
        let (ty, sub) = self.mime_type.split_once('/').unwrap_or((self.mime_type.as_str(), ""));
        let ext = match (ty, sub) {
            ("message", "rfc822") => "eml",
            ("text", "calendar") | ("application", "ics") => "ics",
            ("text", "plain") => "txt",
            ("text", "html") => "html",
            ("image", "jpeg") => "jpg",
            ("image", "svg+xml") => "svg",
            ("application", "pdf") => "pdf",
            ("image" | "audio" | "video", s) if !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric()) => s,
            _ => "bin",
        };
        let stem = match ty {
            "message" => "message",
            "image" => "image",
            "audio" => "audio",
            "video" => "video",
            _ if ext == "ics" => "invite",
            _ => "attachment",
        };
        format!("{stem}.{ext}")
    }
}

// ---------- thread lists ----------

/// Which conversations a list shows (Gmail semantics: a thread is in a folder
/// when any of its messages is).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ThreadListView {
    Inbox {
        include_archived: bool,
        /// Smart-inbox group: latest message has this category and nothing is important
        category: Option<Category>,
        /// Only threads with an important message (the smart inbox's main list)
        important_only: bool,
    },
    /// Only Archive, Sent, Trash, Spam are valid here
    Folder(Folder),
    /// Flagged conversations not in Trash or Spam
    Pins,
    /// Conversations with a message that matches, in any folder
    Search(std::sync::Arc<SearchView>),
}

/// A search as a list (see [`crate::search`] for what a query may say)
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct SearchView {
    pub query: String,
    /// Messages a server said match, whose text isn't all here to tell by
    pub server_hits: Vec<MessageId>,
}

/// What one round of asking the servers brought (see `Engine::search_servers`)
#[derive(Debug, Clone, Default)]
pub struct ServerSearch {
    /// For [`SearchView::server_hits`], with those of earlier rounds
    pub hits: Vec<MessageId>,
    /// Accounts with more to find, and where to go on; empty when done
    pub next: Vec<(AccountId, Option<String>)>,
    /// Accounts that couldn't be asked (offline, signed out)
    pub failed: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ThreadCursor {
    pub latest_date_ms: i64,
    pub account_id: AccountId,
    pub thread_key: ThreadKey,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ThreadQuery {
    /// None = every account merged by date
    pub account_id: Option<AccountId>,
    pub view: ThreadListView,
    pub cursor: Option<ThreadCursor>,
    pub limit: usize,
}

/// The folders a conversation has messages in (one bit per [`Folder`])
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct FolderSet(u8);

impl FolderSet {
    pub const EMPTY: FolderSet = FolderSet(0);

    const fn bit(f: Folder) -> u8 {
        1 << f as u8
    }

    pub const fn with(self, f: Folder) -> FolderSet {
        FolderSet(self.0 | Self::bit(f))
    }

    pub fn insert(&mut self, f: Folder) {
        *self = self.with(f);
    }

    pub const fn contains(self, f: Folder) -> bool {
        self.0 & Self::bit(f) != 0
    }

    /// Has a message in any of `folders`
    pub fn any(self, folders: &[Folder]) -> bool {
        folders.iter().any(|f| self.contains(*f))
    }

    pub fn iter(self) -> impl Iterator<Item = Folder> {
        Folder::ALL.iter().copied().filter(move |f| self.contains(*f))
    }
}

impl FromIterator<Folder> for FolderSet {
    fn from_iter<I: IntoIterator<Item = Folder>>(iter: I) -> Self {
        iter.into_iter().fold(FolderSet::EMPTY, FolderSet::with)
    }
}

impl fmt::Debug for FolderSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_set().entries(self.iter()).finish()
    }
}

/// The newest message's fields a list row shows
#[derive(Debug, Clone, PartialEq)]
pub struct ThreadLatest {
    pub from: Mailbox,
    pub to: Vec<Mailbox>,
    pub folder: Folder,
    pub state: MessageState,
}

/// What a list row needs, computed in SQL over the thread's messages
#[derive(Debug, Clone, PartialEq)]
pub struct WireThread {
    pub account_id: AccountId,
    pub thread_key: ThreadKey,
    /// Subject of the newest message (reply prefixes not stripped)
    pub subject: String,
    pub latest_date_ms: i64,
    /// Messages in it
    pub count: u32,
    /// Of them unread
    pub unread: u32,
    pub flagged: bool,
    pub category: Category,
    pub folders: FolderSet,
    pub latest: ThreadLatest,
    /// Newest sender who is not one of the user's own addresses
    pub counterpart: Option<Mailbox>,
    /// Some message in it has an attachment offered as a file
    pub has_attachments: bool,
}

impl WireThread {
    pub fn thread_ref(&self) -> ThreadRef {
        ThreadRef { account_id: self.account_id.clone(), thread_key: self.thread_key.clone() }
    }

    /// Where it stands in a newest-first list
    pub fn cursor(&self) -> ThreadCursor {
        ThreadCursor {
            latest_date_ms: self.latest_date_ms,
            account_id: self.account_id.clone(),
            thread_key: self.thread_key.clone(),
        }
    }
}

impl ThreadCursor {
    /// Does `self` come before `other` in a newest-first list?
    pub fn is_before(&self, other: &ThreadCursor) -> bool {
        let key = |c: &ThreadCursor| (std::cmp::Reverse(c.latest_date_ms), c.account_id.clone(), c.thread_key.clone());
        key(self) < key(other)
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ThreadPage {
    pub threads: Vec<WireThread>,
    /// None when this was the last page
    pub next_cursor: Option<ThreadCursor>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct InboxChip {
    pub mailbox: Mailbox,
    pub count: u32,
    pub unread: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct InboxGroup {
    pub category: Category,
    /// Conversations in it
    pub count: u32,
    /// Of them with unread mail
    pub unread: u32,
    pub chips: Vec<InboxChip>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct InboxOverview {
    pub groups: Vec<InboxGroup>,
}

/// Thread-level intents; the engine resolves which messages each one touches
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ThreadAction {
    ToggleArchive,
    Archive,
    ToggleFlagged,
    ToggleSeen,
    MarkSeen,
    Trash,
    Spam,
    Inbox,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SearchMatch {
    pub message_id_hdr: Option<MsgIdHeader>,
    pub subject: String,
    pub snippet: String,
    pub rank: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SearchResult {
    pub thread: WireThread,
    /// The best-matching message in the thread
    pub matched: SearchMatch,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WireContact {
    /// Lowercased
    pub address: String,
    pub name: String,
}

/// Someone the user has exchanged mail with, and how much: what recipient
/// suggestions are ranked by
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Correspondent {
    /// Lowercased
    pub address: String,
    /// The newest non-empty display name seen with the address; may be empty
    pub name: String,
    /// Messages the user sent to it (To or Cc), drafts not counted
    pub sent: u32,
    /// Messages received from it (spam not counted)
    pub received: u32,
    /// The newest of those messages, unix ms
    pub last_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnreadCount {
    pub account_id: AccountId,
    pub inbox_unread: u32,
}

// ---------- writes ----------

/// A file going out with a draft or a message being sent
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OutgoingFile {
    /// The name it is sent under
    pub filename: String,
    /// Lowercased, e.g. "application/pdf"
    pub mime_type: String,
    pub size: u64,
    /// Where its bytes are: the user's own file until the message is first
    /// saved, Flint's copy after that (see [`crate::outgoing`])
    pub path: std::path::PathBuf,
    /// Set for an image the HTML shows in place (`cid:`), as in forwarded
    /// mail; None for a file
    pub content_id: Option<String>,
}

/// A locally-authored message: what the UI hands the engine for drafts and sends
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LocalMessageInput {
    pub account_id: AccountId,
    /// Existing local row to update; None for new mail
    pub message_id_hdr: Option<MsgIdHeader>,
    pub to: Vec<Mailbox>,
    pub cc: Vec<Mailbox>,
    /// Blind copies: they get the message, the others never see them
    pub bcc: Vec<Mailbox>,
    pub subject: String,
    /// text/plain part
    pub text: String,
    /// text/html part, when composed rich
    pub html: Option<String>,
    /// What the user typed, that both parts were made from; kept here only,
    /// so that a draft can be taken up exactly as it was left
    pub source: Option<String>,
    /// Parent Message-ID header, for reply threading
    pub in_reply_to: Option<MsgIdHeader>,
    pub references: Vec<MsgIdHeader>,
    /// Gmail conversation to append to (replies)
    pub thread_id: Option<ThreadKey>,
    pub category: Option<Category>,
    /// Files attached, in order
    pub files: Vec<OutgoingFile>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OpState {
    Pending,
    Running,
    Failed,
}

text_enum!(OpState, fallback = OpState::Pending, {
    Pending => "pending",
    Running => "running",
    Failed => "failed",
});

/// An outbox op that has hit trouble, as the UI's banner counts it
#[derive(Debug, Clone, PartialEq)]
pub struct WireOp {
    pub id: OpId,
    pub account_id: AccountId,
    pub kind: OpKind,
    pub state: OpState,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncStatus {
    pub account_id: AccountId,
    pub email: String,
    pub message_count: u32,
    pub backfill_done: bool,
}

// ---------- image prefetch ----------

/// A recent inbox message with an HTML body, and what predicts whether the
/// reader will open it
#[derive(Debug, Clone)]
pub struct PrefetchCandidate {
    pub account_id: AccountId,
    pub thread_key: ThreadKey,
    pub date_ms: i64,
    pub seen: bool,
    pub flagged: bool,
    pub important: bool,
    pub category: Category,
    /// Lowercased
    pub from_addr: String,
    /// The reader wrote a message in this conversation
    pub own_thread: bool,
    pub html: String,
}

/// How a sender's mail has been read: messages received, of them seen
#[derive(Debug, Clone, Copy, Default)]
pub struct SenderReads {
    pub received: u32,
    pub seen: u32,
}

/// Upper bounds on the hot types' sizes (64-bit), so they don't creep back.
/// Before the type cleanup they were: WireThread 392, WireMessage 512,
/// ThreadRef 48, ThreadLatest 168, ThreadCursor 56, Attachment 192,
/// InboxGroup 64, WireAccount 128, WireOp 160, SearchResult 472 bytes, and
/// a thread's folders took a 48-byte struct of counts.
#[cfg(all(test, target_pointer_width = "64"))]
mod size_tests {
    use super::*;
    use std::mem::size_of;

    #[test]
    fn hot_types_stay_small() {
        assert!(size_of::<WireThread>() <= 208, "WireThread {}", size_of::<WireThread>());
        assert!(size_of::<WireMessage>() <= 464, "WireMessage {}", size_of::<WireMessage>());
        assert!(size_of::<ThreadRef>() <= 32, "ThreadRef {}", size_of::<ThreadRef>());
        assert!(size_of::<ThreadLatest>() <= 80, "ThreadLatest {}", size_of::<ThreadLatest>());
        assert!(size_of::<ThreadCursor>() <= 40, "ThreadCursor {}", size_of::<ThreadCursor>());
        assert!(size_of::<Attachment>() <= 184, "Attachment {}", size_of::<Attachment>());
        assert!(size_of::<InboxGroup>() <= 40, "InboxGroup {}", size_of::<InboxGroup>());
        assert!(size_of::<WireAccount>() <= 72, "WireAccount {}", size_of::<WireAccount>());
        assert!(size_of::<WireOp>() <= 56, "WireOp {}", size_of::<WireOp>());
        assert!(size_of::<SearchResult>() <= 280, "SearchResult {}", size_of::<SearchResult>());
        assert!(size_of::<DraftRow>() <= 96, "DraftRow {}", size_of::<DraftRow>());
        assert_eq!(size_of::<FolderSet>(), 1);
        assert_eq!(size_of::<MessageId>(), 8);
        assert_eq!(size_of::<Option<AccountId>>(), 16);
    }
}
