//! Message rows: sync writes, the full-text index, body compaction, and
//! locally-authored mail (db.ts, from "synced messages" to "outbox").

use super::Db;
use crate::storage::bodies::{decode_body, encode_body, stored_size, StoredBody, DEFAULT_CODEC};
use crate::storage::html_to_text::best_plain_text;
use crate::storage::search::build_match_expression;
use crate::types::{
    text_enum, AccountId, Attachment, Category, DraftId, DraftRow, Downloaded, Folder, LocalMessageInput, MailAction, Mailbox, MessageId,
    MessageState, MsgIdHeader, OutgoingFile, PrefetchCandidate, RemoteId, ThreadKey,
    SenderReads, WireMessage,
};
use anyhow::Result;
use rusqlite::{named_params, params, Connection, ErrorCode, OptionalExtension};
use serde::de::DeserializeOwned;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// 'missing': metadata-only row whose bodies are still to be fetched
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BodyState {
    #[default]
    Full,
    Missing,
}

text_enum!(BodyState, fallback = BodyState::Full, {
    Full => "full",
    Missing => "missing",
});

/// Column-shaped message record (what the sync engine writes; db.MsgRecord
/// minus accountId, which `upsert_messages` takes separately)
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedMessage {
    pub gmail_id: RemoteId,
    pub thread_id: ThreadKey,
    pub message_id_hdr: Option<MsgIdHeader>,
    pub in_reply_to: Option<MsgIdHeader>,
    pub references: Vec<MsgIdHeader>,
    pub from_name: Option<String>,
    pub from_addr: String,
    pub to: Vec<Mailbox>,
    pub cc: Vec<Mailbox>,
    /// Only the user's own copies (drafts, sent) carry it
    pub bcc: Vec<Mailbox>,
    pub reply_to: Option<Mailbox>,
    pub subject: String,
    pub date_ms: i64,
    pub snippet: String,
    pub body_text: String,
    pub body_html: Option<String>,
    pub body_state: BodyState,
    pub folder: Folder,
    pub seen: bool,
    pub flagged: bool,
    pub category: Category,
    pub important: bool,
    /// Its attachment parts; None when this fetch didn't look (Gmail's
    /// metadata format), which leaves what is stored alone
    pub attachments: Option<Vec<Attachment>>,
}

/// Folder + flags derived from Gmail labels
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LabelState {
    pub folder: Folder,
    pub seen: bool,
    pub flagged: bool,
    pub important: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SearchHit {
    /// messages.id (the FTS rowid)
    pub message_id: MessageId,
    pub thread_id: Option<ThreadKey>,
    pub account_id: AccountId,
    /// bm25 score: lower is better
    pub rank: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CompactBatch {
    pub processed: u64,
    pub remaining: u64,
    pub bytes_before: u64,
    pub bytes_after: u64,
    pub text_derived: u64,
}

/// A local message row: what the outbox needs to build and send it
#[derive(Debug, Clone, PartialEq)]
pub struct LocalMessage {
    pub account_id: AccountId,
    pub message_id_hdr: MsgIdHeader,
    pub gmail_id: Option<RemoteId>,
    pub gmail_draft_id: Option<DraftId>,
    pub thread_id: Option<ThreadKey>,
    pub in_reply_to: Option<MsgIdHeader>,
    pub references: Vec<MsgIdHeader>,
    pub to: Vec<Mailbox>,
    pub cc: Vec<Mailbox>,
    pub bcc: Vec<Mailbox>,
    pub subject: String,
    pub body_text: String,
    pub body_html: Option<String>,
    pub state: MessageState,
    pub send_after: Option<i64>,
    /// Files attached to it (see `outgoing_files`)
    pub files: Vec<OutgoingFile>,
}

/// A partial update of a local row (setLocalState's patch); `None` leaves a
/// column alone, `Some(None)` writes NULL
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LocalPatch {
    pub state: Option<MessageState>,
    pub folder: Option<Folder>,
    pub send_after: Option<Option<i64>>,
    pub send_error: Option<Option<String>>,
    pub gmail_id: Option<Option<RemoteId>>,
    pub gmail_draft_id: Option<Option<DraftId>>,
    pub thread_id: Option<Option<ThreadKey>>,
}

/// Sync writes (db.ts UPSERT_SQL, unchanged)
const UPSERT_SQL: &str = "
INSERT INTO messages (
  account_id, gmail_id, thread_id, message_id_hdr, in_reply_to, refs,
  from_name, from_addr, to_json, cc_json, reply_to_json,
  subject, date, snippet, body_state,
  folder, seen, flagged, category, important, state
) VALUES (
  @accountId, @gmailId, @threadId, @messageIdHdr, @inReplyTo, @refs,
  @fromName, @fromAddr, @toJson, @ccJson, @replyToJson,
  @subject, @dateMs, @snippet, @bodyState,
  @folder, @seen, @flagged, @category, @important, 'synced'
)
ON CONFLICT(account_id, gmail_id) DO UPDATE SET
  folder = excluded.folder,
  seen = excluded.seen,
  flagged = excluded.flagged,
  category = excluded.category,
  important = excluded.important,
  snippet = CASE WHEN messages.snippet = '' THEN excluded.snippet ELSE messages.snippet END,
  state = CASE WHEN messages.state IN ('sent', 'synced') THEN 'synced' ELSE messages.state END,
  body_state = CASE WHEN messages.body_state = 'missing' AND excluded.body_state = 'full'
    THEN 'full' ELSE messages.body_state END
ON CONFLICT(account_id, message_id_hdr) DO UPDATE SET
  gmail_id = excluded.gmail_id,
  thread_id = excluded.thread_id,
  folder = excluded.folder,
  seen = excluded.seen,
  flagged = excluded.flagged,
  category = excluded.category,
  important = excluded.important,
  snippet = excluded.snippet,
  date = excluded.date,
  state = CASE
    WHEN excluded.folder = 'drafts' THEN messages.state
    ELSE 'synced'
  END,
  send_after = CASE WHEN excluded.folder = 'drafts' THEN messages.send_after ELSE NULL END,
  send_error = CASE WHEN excluded.folder = 'drafts' THEN messages.send_error ELSE NULL END
RETURNING id
";

/// JSON.stringify-compatible serialization (Mailbox omits an absent name)
pub(crate) fn to_json<T: serde::Serialize + ?Sized>(v: &T) -> String {
    serde_json::to_string(v).expect("serializable")
}

fn from_json<T: DeserializeOwned + Default>(s: &str, what: &str) -> T {
    serde_json::from_str(s).unwrap_or_else(|e| {
        log::warn!("[db] unreadable {what} JSON ({e}): {s}");
        T::default()
    })
}

fn is_unique_violation(e: &rusqlite::Error) -> bool {
    matches!(e, rusqlite::Error::SqliteFailure(f, _)
        if f.code == ErrorCode::ConstraintViolation
            && f.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE)
}

fn upsert_one(c: &Connection, account_id: &AccountId, r: &ParsedMessage, hdr: Option<&str>) -> rusqlite::Result<i64> {
    let mut stmt = c.prepare_cached(UPSERT_SQL)?;
    stmt.query_row(
        named_params! {
            "@accountId": account_id,
            "@gmailId": r.gmail_id,
            "@threadId": r.thread_id,
            "@messageIdHdr": hdr,
            "@inReplyTo": r.in_reply_to,
            "@refs": to_json(&r.references),
            "@fromName": r.from_name,
            "@fromAddr": r.from_addr,
            "@toJson": to_json(&r.to),
            "@ccJson": to_json(&r.cc),
            "@replyToJson": r.reply_to.as_ref().map(to_json),
            "@subject": r.subject,
            "@dateMs": r.date_ms,
            "@snippet": r.snippet,
            "@bodyState": r.body_state,
            "@folder": r.folder,
            "@seen": r.seen as i64,
            "@flagged": r.flagged as i64,
            "@category": r.category,
            "@important": r.important as i64,
        },
        |row| row.get(0),
    )
}

/// How a message's bodies row is written
#[derive(Clone, Copy, PartialEq, Eq)]
enum BodyWrite {
    /// Only if the message has none yet (a fresh row; an adopted local row keeps its own)
    IfAbsent,
    /// Replace what is there
    Replace,
}

/// Store a message's bodies, encoded with the current codec
fn write_bodies(c: &Connection, id: i64, text: &str, html: Option<&str>, how: BodyWrite) -> rusqlite::Result<()> {
    let verb = match how {
        BodyWrite::IfAbsent => "INSERT OR IGNORE",
        BodyWrite::Replace => "INSERT OR REPLACE",
    };
    c.prepare_cached(&format!(
        "{verb} INTO bodies (message_id, body_text, body_html, body_codec) VALUES (?, ?, ?, ?)"
    ))?
    .execute(params![id, encode_body(Some(text)), encode_body(html), DEFAULT_CODEC])?;
    Ok(())
}

/// (Re)index one row from what is stored: subject + decoded plain-text body
pub(crate) fn index_row(c: &Connection, id: i64) -> Result<()> {
    let row: Option<(String, Option<StoredBody>, String)> = c
        .query_row(
            "SELECT m.subject, b.body_text, COALESCE(b.body_codec, 'none')
             FROM messages m LEFT JOIN bodies b ON b.message_id = m.id WHERE m.id = ?",
            [id],
            |r| {
                Ok((r.get(0)?, StoredBody::from_ref(r.get_ref(1)?), r.get(2)?))
            },
        )
        .optional()?;
    let Some((subject, body, codec)) = row else { return Ok(()) };
    let body = decode_body(body.as_ref(), &codec)?.unwrap_or_default();
    c.prepare_cached("DELETE FROM messages_fts WHERE rowid = ?")?.execute([id])?;
    c.prepare_cached("INSERT INTO messages_fts (rowid, subject, body) VALUES (?, ?, ?)")?
        .execute(params![id, subject, body])?;
    Ok(())
}

fn unindex_row(c: &Connection, id: i64) -> Result<()> {
    c.prepare_cached("DELETE FROM messages_fts WHERE rowid = ?")?.execute([id])?;
    Ok(())
}

/// Every column a message read needs, bodies included; read from [`MSG_FROM`]
pub(crate) const MSG_COLS: &str = "id, account_id, gmail_id, gmail_draft_id, thread_id, thread_key, message_id_hdr, \
in_reply_to, refs, from_name, from_addr, to_json, cc_json, reply_to_json, subject, date, snippet, \
body_text, body_html, COALESCE(body_codec, 'none') AS body_codec, folder, seen, flagged, answered, category, \
important, state, send_after, send_error, att_count, body_state, \
(SELECT bcc_json FROM message_bcc WHERE message_id = messages.id) AS bcc_json";

/// A message with its bodies (a row without one reads as empty bodies)
pub(crate) const MSG_FROM: &str = "messages LEFT JOIN bodies ON bodies.message_id = messages.id";

/// A messages row as read (bodies still encoded)
pub(crate) struct MessageRow {
    id: MessageId,
    account_id: AccountId,
    gmail_id: Option<RemoteId>,
    gmail_draft_id: Option<DraftId>,
    thread_id: Option<ThreadKey>,
    thread_key: Option<ThreadKey>,
    message_id_hdr: Option<MsgIdHeader>,
    in_reply_to: Option<MsgIdHeader>,
    refs: String,
    from_name: Option<String>,
    from_addr: String,
    to_json: String,
    cc_json: String,
    reply_to_json: Option<String>,
    subject: String,
    date: i64,
    snippet: String,
    body_text: Option<StoredBody>,
    body_html: Option<StoredBody>,
    body_codec: String,
    folder: Folder,
    seen: bool,
    flagged: bool,
    answered: bool,
    category: Category,
    important: bool,
    state: MessageState,
    send_after: Option<i64>,
    send_error: Option<String>,
    att_count: Option<i64>,
    body_state: BodyState,
    bcc_json: Option<String>,
}

pub(crate) fn message_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<MessageRow> {
    Ok(MessageRow {
        id: r.get("id")?,
        account_id: r.get("account_id")?,
        gmail_id: r.get("gmail_id")?,
        gmail_draft_id: r.get("gmail_draft_id")?,
        thread_id: r.get("thread_id")?,
        thread_key: r.get("thread_key")?,
        message_id_hdr: r.get("message_id_hdr")?,
        in_reply_to: r.get("in_reply_to")?,
        refs: r.get("refs")?,
        from_name: r.get("from_name")?,
        from_addr: r.get("from_addr")?,
        to_json: r.get("to_json")?,
        cc_json: r.get("cc_json")?,
        reply_to_json: r.get("reply_to_json")?,
        subject: r.get("subject")?,
        date: r.get("date")?,
        snippet: r.get("snippet")?,
        body_text: StoredBody::from_ref(r.get_ref("body_text")?),
        body_html: StoredBody::from_ref(r.get_ref("body_html")?),
        body_codec: r.get("body_codec")?,
        folder: r.get("folder")?,
        seen: r.get("seen")?,
        flagged: r.get("flagged")?,
        answered: r.get("answered")?,
        category: r.get("category")?,
        important: r.get("important")?,
        state: r.get("state")?,
        send_after: r.get("send_after")?,
        send_error: r.get("send_error")?,
        att_count: r.get("att_count")?,
        body_state: r.get("body_state")?,
        bcc_json: r.get("bcc_json")?,
    })
}

fn decode_or_log(stored: Option<&StoredBody>, codec: &str) -> Option<String> {
    decode_body(stored, codec).unwrap_or_else(|e| {
        log::warn!("[db] body decode failed: {e}");
        None
    })
}

impl MessageRow {
    pub(crate) fn into_wire(self) -> WireMessage {
        let thread_key = self
            .thread_key
            .clone()
            .or_else(|| self.message_id_hdr.as_ref().map(MsgIdHeader::as_thread_key))
            .unwrap_or_else(|| ThreadKey::from(format!("row:{}", self.gmail_id.as_deref().unwrap_or("null"))));
        WireMessage {
            id: self.id,
            body_text: decode_or_log(self.body_text.as_ref(), &self.body_codec).unwrap_or_default(),
            body_html: decode_or_log(self.body_html.as_ref(), &self.body_codec).map(Arc::from),
            account_id: self.account_id,
            gmail_id: self.gmail_id,
            thread_id: self.thread_id,
            thread_key,
            message_id_hdr: self.message_id_hdr,
            in_reply_to: self.in_reply_to,
            references: from_json(&self.refs, "refs"),
            from: Mailbox { name: self.from_name, address: self.from_addr },
            to: from_json(&self.to_json, "to"),
            cc: from_json(&self.cc_json, "cc"),
            bcc: self.bcc_json.as_deref().map(|s| from_json(s, "bcc")).unwrap_or_default(),
            reply_to: self
                .reply_to_json
                .as_deref()
                .filter(|s| !s.is_empty())
                .and_then(|s| serde_json::from_str(s).ok()),
            subject: self.subject,
            date_ms: self.date,
            snippet: self.snippet,
            folder: self.folder,
            seen: self.seen,
            flagged: self.flagged,
            answered: self.answered,
            category: self.category,
            important: self.important,
            state: self.state,
            send_after_ms: self.send_after,
            send_error: self.send_error,
            attachments: Vec::new(),
            downloaded: Downloaded::new(self.body_state == BodyState::Full, self.att_count.is_some()),
        }
    }

    fn into_local(self) -> LocalMessage {
        LocalMessage {
            body_text: decode_or_log(self.body_text.as_ref(), &self.body_codec).unwrap_or_default(),
            body_html: decode_or_log(self.body_html.as_ref(), &self.body_codec),
            account_id: self.account_id,
            message_id_hdr: self.message_id_hdr.unwrap_or_default(),
            gmail_id: self.gmail_id,
            gmail_draft_id: self.gmail_draft_id,
            thread_id: self.thread_id,
            in_reply_to: self.in_reply_to,
            references: from_json(&self.refs, "refs"),
            to: from_json(&self.to_json, "to"),
            cc: from_json(&self.cc_json, "cc"),
            bcc: self.bcc_json.as_deref().map(|s| from_json(s, "bcc")).unwrap_or_default(),
            subject: self.subject,
            state: self.state,
            send_after: self.send_after,
            files: Vec::new(),
        }
    }
}

fn outgoing_files_of(c: &Connection, id: i64) -> Result<Vec<OutgoingFile>> {
    let mut stmt =
        c.prepare_cached("SELECT filename, mime_type, size, path, content_id FROM outgoing_files WHERE message_id = ? ORDER BY idx")?;
    let rows = stmt
        .query_map([id], |r| {
            Ok(OutgoingFile {
                filename: r.get(0)?,
                mime_type: r.get(1)?,
                size: r.get::<_, i64>(2)?.max(0) as u64,
                path: std::path::PathBuf::from(r.get::<_, String>(3)?),
                content_id: r.get(4)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

/// Replace a local message's files; `att_count` follows them so lists show the paperclip
fn write_outgoing_files(c: &Connection, id: i64, files: &[OutgoingFile]) -> Result<()> {
    c.prepare_cached("DELETE FROM outgoing_files WHERE message_id = ?")?.execute([id])?;
    let mut insert = c.prepare_cached(
        "INSERT INTO outgoing_files (message_id, idx, filename, mime_type, size, path, content_id) VALUES (?, ?, ?, ?, ?, ?, ?)",
    )?;
    for (i, f) in files.iter().enumerate() {
        insert.execute(params![
            id,
            i as i64,
            f.filename,
            f.mime_type,
            i64::try_from(f.size).unwrap_or(i64::MAX),
            f.path.to_string_lossy(),
            f.content_id
        ])?;
    }
    c.prepare_cached("INSERT OR IGNORE INTO outgoing_known (message_id) VALUES (?)")?.execute([id])?;
    // Images shown in the text are not files, here as for received mail
    let listed = files.iter().filter(|f| f.content_id.is_none()).count() as i64;
    c.prepare_cached("UPDATE messages SET att_count = ? WHERE id = ?")?.execute(params![listed, id])?;
    Ok(())
}

/// Record a message's Bcc recipients (no row when it has none)
fn write_bcc(c: &Connection, id: i64, bcc: &[Mailbox]) -> rusqlite::Result<()> {
    if bcc.is_empty() {
        c.prepare_cached("DELETE FROM message_bcc WHERE message_id = ?")?.execute([id])?;
    } else {
        c.prepare_cached("INSERT OR REPLACE INTO message_bcc (message_id, bcc_json) VALUES (?, ?)")?
            .execute(params![id, to_json(bcc)])?;
    }
    Ok(())
}

/// Record what the user typed in a local message (no row when it isn't known)
fn write_source(c: &Connection, id: i64, source: Option<&str>) -> rusqlite::Result<()> {
    match source {
        None => c.prepare_cached("DELETE FROM draft_source WHERE message_id = ?")?.execute([id])?,
        Some(s) => c.prepare_cached("INSERT OR REPLACE INTO draft_source (message_id, source) VALUES (?, ?)")?.execute(params![id, s])?,
    };
    Ok(())
}

fn query_messages(c: &Connection, sql_tail: &str, p: impl rusqlite::Params) -> Result<Vec<MessageRow>> {
    let mut stmt = c.prepare_cached(&format!("SELECT {MSG_COLS} FROM {MSG_FROM} {sql_tail}"))?;
    let rows = stmt.query_map(p, message_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

/// Rows as the UI sees them, attachments included
fn into_wire_with_attachments(c: &Connection, rows: Vec<MessageRow>) -> Result<Vec<WireMessage>> {
    let ids: Vec<i64> = rows.iter().filter(|r| r.att_count.is_some()).map(|r| r.id.get()).collect();
    let mut atts = super::attachments::attachments_of(c, &ids)?;
    Ok(rows
        .into_iter()
        .map(|r| {
            let id = r.id.get();
            let mut w = r.into_wire();
            w.attachments = atts.remove(&id).unwrap_or_default();
            w
        })
        .collect())
}

/// A row's HTML body, decoded, when it has one stored
pub(crate) fn decode_html_of(c: &Connection, id: i64) -> Result<Option<String>> {
    let row: Option<(Option<StoredBody>, String, BodyState)> = c
        .prepare_cached(
            "SELECT b.body_html, COALESCE(b.body_codec, 'none'), m.body_state
             FROM messages m LEFT JOIN bodies b ON b.message_id = m.id WHERE m.id = ?",
        )?
        .query_row([id], |r| Ok((StoredBody::from_ref(r.get_ref(0)?), r.get(1)?, r.get(2)?)))
        .optional()?;
    match row {
        Some((html, codec, BodyState::Full)) => decode_body(html.as_ref(), &codec),
        _ => Ok(None),
    }
}

pub(crate) fn strings(c: &Connection, sql: &str, p: impl rusqlite::Params) -> Result<Vec<String>> {
    let mut stmt = c.prepare_cached(sql)?;
    let rows = stmt.query_map(p, |r| r.get(0))?.collect::<rusqlite::Result<Vec<String>>>()?;
    Ok(rows)
}

fn count(c: &Connection, sql: &str, p: impl rusqlite::Params) -> Result<i64> {
    Ok(c.prepare_cached(sql)?.query_row(p, |r| r.get(0))?)
}

/// Codecs the compactor upgrades from (anything not the current default)
const STALE_CODECS: &[&str] = &["none"];

fn count_uncompacted_on(c: &Connection) -> Result<i64> {
    let marks = vec!["?"; STALE_CODECS.len()].join(", ");
    count(
        c,
        &format!("SELECT COUNT(*) FROM bodies WHERE body_codec IN ({marks})"),
        rusqlite::params_from_iter(STALE_CODECS),
    )
}

/// The first `n` UTF-16 code units of `s` (JS `slice(0, n)`), never splitting a char
fn js_slice(s: &str, n: usize) -> String {
    let mut units = 0;
    let mut out = String::new();
    for ch in s.chars() {
        units += ch.len_utf16();
        if units > n {
            break;
        }
        out.push(ch);
    }
    out
}

impl Db {
    // ---------- synced messages ----------

    /// Sync writes. A local row (queued/sent/draft) keyed by Message-ID is
    /// adopted rather than twinned; a known gmail_id refreshes labels and
    /// fills bodies into a metadata-only row.
    pub fn upsert_messages(&self, account_id: &AccountId, records: &[ParsedMessage]) -> Result<()> {
        if records.is_empty() {
            return Ok(());
        }
        self.write_tx(|tx| {
            for r in records {
                let before: Option<(i64, BodyState)> = tx
                    .prepare_cached("SELECT id, body_state FROM messages WHERE account_id = ? AND gmail_id = ?")?
                    .query_row(params![account_id, r.gmail_id], |row| Ok((row.get(0)?, row.get(1)?)))
                    .optional()?;
                // Like To and Cc, Bcc is written with the row and then stands: a
                // draft's older copy coming back must not undo an edit made here
                let new = before.is_none()
                    && !tx
                        .prepare_cached("SELECT EXISTS (SELECT 1 FROM messages WHERE account_id = ? AND message_id_hdr = ?)")?
                        .query_row(params![account_id, r.message_id_hdr], |row| row.get::<_, bool>(0))?;
                let id = match upsert_one(tx, account_id, r, r.message_id_hdr.as_deref()) {
                    Ok(id) => id,
                    // A synced message whose Message-ID collides with a
                    // *different* local row: store it without the header
                    Err(e) if is_unique_violation(&e) => upsert_one(tx, account_id, r, None)?,
                    Err(e) => return Err(e.into()),
                };
                if new && !r.bcc.is_empty() {
                    write_bcc(tx, id, &r.bcc)?;
                }
                if let Some(list) = &r.attachments {
                    super::attachments::write_attachments(tx, id, list)?;
                }
                let filled = before.is_some_and(|(_, s)| s == BodyState::Missing) && r.body_state == BodyState::Full;
                // A new row gets its bodies (empty while still missing); a
                // metadata-only row gets them once they arrive; otherwise the
                // stored ones stand, as they always did
                if filled {
                    write_bodies(tx, id, &r.body_text, r.body_html.as_deref(), BodyWrite::Replace)?;
                } else if before.is_none() {
                    let (text, html) = match r.body_state {
                        BodyState::Missing => ("", None),
                        BodyState::Full => (r.body_text.as_str(), r.body_html.as_deref()),
                    };
                    write_bodies(tx, id, text, html, BodyWrite::IfAbsent)?;
                }
                if before.is_none() || filled {
                    index_row(tx, id)?;
                }
            }
            Ok(())
        })
    }

    pub fn delete_message(&self, account_id: &AccountId, gmail_id: &RemoteId) -> Result<()> {
        self.write_tx(|tx| {
            let id: Option<i64> = tx
                .query_row("SELECT id FROM messages WHERE account_id = ? AND gmail_id = ?", (account_id, gmail_id), |r| r.get(0))
                .optional()?;
            if let Some(id) = id {
                unindex_row(tx, id)?;
                tx.execute("DELETE FROM messages WHERE id = ?", [id])?;
            }
            Ok(())
        })
    }

    // ---------- full-text index ----------

    /// Full-text search over subject + body, best match first (bm25, subject
    /// weighted 5× body). FTS syntax in the input is searched for, never interpreted.
    pub fn search_messages(&self, query: &str, account_id: Option<&AccountId>, limit: Option<usize>) -> Result<Vec<SearchHit>> {
        let Some(m) = build_match_expression(query) else { return Ok(Vec::new()) };
        let limit = limit.unwrap_or(100).clamp(1, 10_000) as i64;
        let res = self.read(|c| {
            let mut stmt = c.prepare_cached(
                "SELECT messages_fts.rowid AS messageId, m.thread_id AS threadId, m.account_id AS accountId,
                        bm25(messages_fts, 5.0, 1.0) AS rank
                 FROM messages_fts
                 JOIN messages m ON m.id = messages_fts.rowid
                 WHERE messages_fts MATCH @match AND (@accountId IS NULL OR m.account_id = @accountId)
                 ORDER BY rank
                 LIMIT @limit",
            )?;
            let hits = stmt
                .query_map(named_params! {"@match": m, "@accountId": account_id, "@limit": limit}, |r| {
                    Ok(SearchHit { message_id: r.get(0)?, thread_id: r.get(1)?, account_id: r.get(2)?, rank: r.get(3)? })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(hits)
        });
        match res {
            Ok(h) => Ok(h),
            Err(e) => {
                log::warn!("[db] search failed for {query:?}: {e}");
                Ok(Vec::new())
            }
        }
    }

    /// Rows in the index (test/diagnostic aid)
    pub fn count_indexed(&self) -> Result<i64> {
        self.read(|c| count(c, "SELECT COUNT(*) FROM messages_fts", []))
    }

    // ---------- body compaction ----------

    pub fn count_uncompacted(&self) -> Result<i64> {
        self.read(count_uncompacted_on)
    }

    /// Re-encode up to `limit` stale-codec rows into the current one, lowest
    /// id first, deriving an empty text body from the HTML on the way. One
    /// transaction per batch; idempotent.
    pub fn compact_bodies_batch(&self, limit: usize) -> Result<CompactBatch> {
        self.write_tx(|tx| {
            let marks = vec!["?"; STALE_CODECS.len()].join(", ");
            let mut select = tx.prepare(&format!(
                "SELECT message_id, body_text, body_html, body_codec FROM bodies
                 WHERE body_codec IN ({marks}) ORDER BY message_id LIMIT ?"
            ))?;
            let mut args: Vec<rusqlite::types::Value> =
                STALE_CODECS.iter().map(|s| rusqlite::types::Value::Text(s.to_string())).collect();
            args.push(rusqlite::types::Value::Integer(limit as i64));
            let rows: Vec<(i64, Option<StoredBody>, Option<StoredBody>, String)> = select
                .query_map(rusqlite::params_from_iter(args), |r| {
                    Ok((r.get(0)?, StoredBody::from_ref(r.get_ref(1)?), StoredBody::from_ref(r.get_ref(2)?), r.get(3)?))
                })?
                .collect::<rusqlite::Result<_>>()?;
            let mut out = CompactBatch::default();
            for (id, text_stored, html_stored, codec) in rows {
                let text = decode_body(text_stored.as_ref(), &codec)?.unwrap_or_default();
                let html = decode_body(html_stored.as_ref(), &codec)?;
                let best = best_plain_text(&text, html.as_deref());
                let enc_text = encode_body(Some(&best));
                let enc_html = encode_body(html.as_deref());
                tx.prepare_cached("UPDATE bodies SET body_text = ?, body_html = ?, body_codec = ? WHERE message_id = ?")?
                    .execute(params![enc_text, enc_html, DEFAULT_CODEC, id])?;
                out.processed += 1;
                out.bytes_before += stored_size(text_stored.as_ref()) + stored_size(html_stored.as_ref());
                out.bytes_after += stored_size(enc_text.as_ref()) + stored_size(enc_html.as_ref());
                if best != text {
                    out.text_derived += 1;
                    index_row(tx, id)?;
                }
            }
            out.remaining = count_uncompacted_on(tx)? as u64;
            Ok(out)
        })
    }

    // ---------- image prefetch ----------

    /// Inbox messages with an HTML body since `since_ms`, newest first
    pub fn prefetch_candidates(&self, since_ms: i64, limit: usize) -> Result<Vec<PrefetchCandidate>> {
        self.read(|c| {
            let mut stmt = c.prepare_cached(
                "SELECT m.account_id, m.thread_key, m.date, m.seen, m.flagged, m.important, m.category,
                        lower(m.from_addr),
                        EXISTS (SELECT 1 FROM messages o JOIN accounts a ON a.id = o.account_id
                                WHERE o.account_id = m.account_id AND o.thread_key = m.thread_key
                                  AND lower(o.from_addr) = lower(a.email)),
                        b.body_html, b.body_codec
                 FROM messages m JOIN bodies b ON b.message_id = m.id
                 WHERE m.date >= ? AND m.folder = 'inbox' AND b.body_html IS NOT NULL AND m.body_state = 'full'
                 ORDER BY m.date DESC LIMIT ?",
            )?;
            let rows = stmt.query_map(params![since_ms, limit as i64], |r| {
                let stored = StoredBody::from_ref(r.get_ref(9)?);
                let codec: String = r.get(10)?;
                Ok((
                    PrefetchCandidate {
                        account_id: r.get(0)?,
                        thread_key: r.get(1)?,
                        date_ms: r.get(2)?,
                        seen: r.get(3)?,
                        flagged: r.get(4)?,
                        important: r.get(5)?,
                        category: r.get(6)?,
                        from_addr: r.get(7)?,
                        own_thread: r.get(8)?,
                        html: String::new(),
                    },
                    stored,
                    codec,
                ))
            })?;
            let mut out = Vec::new();
            for row in rows {
                let (mut cand, stored, codec) = row?;
                match decode_body(stored.as_ref(), &codec) {
                    Ok(Some(html)) => {
                        cand.html = html;
                        out.push(cand);
                    }
                    Ok(None) => {}
                    Err(e) => log::warn!("prefetch: undecodable body: {e:#}"),
                }
            }
            Ok(out)
        })
    }

    /// Per (account, lowercased sender): mail received since `since_ms`
    /// (outside sent and drafts) and how much of it was read
    pub fn sender_reads(&self, since_ms: i64) -> Result<HashMap<(AccountId, String), SenderReads>> {
        self.read(|c| {
            let mut stmt = c.prepare_cached(
                "SELECT account_id, lower(from_addr), COUNT(*), SUM(seen) FROM messages
                 WHERE date >= ? AND folder NOT IN ('sent', 'drafts')
                 GROUP BY 1, 2",
            )?;
            let rows = stmt.query_map([since_ms], |r| {
                Ok(((r.get(0)?, r.get(1)?), SenderReads { received: r.get::<_, i64>(2)? as u32, seen: r.get::<_, i64>(3)? as u32 }))
            })?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    // ---------- missing bodies ----------

    pub fn count_missing_bodies(&self, account_id: &AccountId) -> Result<i64> {
        self.read(|c| count(c, "SELECT COUNT(*) FROM messages WHERE account_id = ? AND body_state = 'missing'", [account_id]))
    }

    /// Gmail ids of metadata-only rows, newest first
    pub fn list_missing_body_ids(&self, account_id: &AccountId, limit: usize) -> Result<Vec<String>> {
        self.read(|c| {
            strings(
                c,
                "SELECT gmail_id FROM messages
                 WHERE account_id = ? AND body_state = 'missing' AND gmail_id IS NOT NULL
                 ORDER BY date DESC LIMIT ?",
                params![account_id, limit as i64],
            )
        })
    }

    /// Gmail ids of metadata-only rows in one conversation
    pub fn list_missing_body_ids_in_thread(&self, account_id: &AccountId, thread_key: &ThreadKey) -> Result<Vec<String>> {
        self.read(|c| {
            strings(
                c,
                "SELECT gmail_id FROM messages
                 WHERE account_id = ? AND thread_key = ? AND body_state = 'missing' AND gmail_id IS NOT NULL",
                (account_id, thread_key),
            )
        })
    }

    /// Apply a label-state change from history sync (folder + flags only)
    pub fn update_message_state(&self, account_id: &AccountId, gmail_id: &RemoteId, s: LabelState) -> Result<()> {
        self.write(|c| {
            c.prepare_cached(
                "UPDATE messages SET folder = ?, seen = ?, flagged = ?, important = ? WHERE account_id = ? AND gmail_id = ?",
            )?
            .execute(params![s.folder, s.seen, s.flagged, s.important, account_id, gmail_id])?;
            Ok(())
        })
    }

    pub fn has_message(&self, account_id: &AccountId, gmail_id: &RemoteId) -> Result<bool> {
        self.read(|c| {
            Ok(c.prepare_cached("SELECT 1 FROM messages WHERE account_id = ? AND gmail_id = ?")?
                .query_row((account_id, gmail_id), |_| Ok(()))
                .optional()?
                .is_some())
        })
    }

    /// Of the messages a server found, the ones it has to be believed about:
    /// held without their text or their list of files
    pub fn unread_by_index(&self, account_id: &AccountId, gmail_ids: &[String]) -> Result<Vec<MessageId>> {
        let ids = serde_json::to_string(gmail_ids)?;
        self.read(|c| {
            let mut stmt = c.prepare_cached(
                "SELECT id FROM messages
                 WHERE account_id = ? AND gmail_id IN (SELECT value FROM json_each(?))
                   AND (body_state = 'missing' OR att_count IS NULL)
                 ORDER BY id",
            )?;
            let rows = stmt.query_map(params![account_id, ids], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
            Ok(rows)
        })
    }

    /// Every Gmail id we hold for an account (synced rows only)
    pub fn list_gmail_ids(&self, account_id: &AccountId) -> Result<Vec<String>> {
        self.read(|c| {
            strings(
                c,
                "SELECT gmail_id FROM messages WHERE account_id = ? AND gmail_id IS NOT NULL AND state = 'synced'",
                [account_id],
            )
        })
    }

    /// Label-derived state for every synced message (reconciliation input)
    pub fn list_label_state(&self, account_id: &AccountId) -> Result<Vec<(String, LabelState)>> {
        self.read(|c| {
            let mut stmt = c.prepare_cached(
                "SELECT gmail_id, folder, seen, flagged, important FROM messages WHERE account_id = ? AND gmail_id IS NOT NULL AND state = 'synced'",
            )?;
            let rows = stmt
                .query_map([account_id], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        LabelState {
                            folder: r.get(1)?,
                            seen: r.get(2)?,
                            flagged: r.get(3)?,
                            important: r.get(4)?,
                        },
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
    }

    /// Per account, the newest `per_account` messages plus everything flagged,
    /// drafted, or still leaving the machine (test aid, as in db.ts)
    pub fn query_window(&self, per_account: usize) -> Result<Vec<WireMessage>> {
        let accounts = self.list_accounts()?;
        self.read(|c| {
            let mut out = Vec::new();
            for account in accounts {
                let mut seen = HashSet::new();
                let mut stmt = c.prepare_cached(&format!(
                    "SELECT {MSG_COLS} FROM {MSG_FROM} WHERE account_id = ? ORDER BY date DESC LIMIT ?"
                ))?;
                let latest = stmt
                    .query_map(params![account.id, per_account as i64], |r| Ok((r.get::<_, i64>("id")?, message_row(r)?)))?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                let mut stmt = c.prepare_cached(&format!(
                    "SELECT {MSG_COLS} FROM {MSG_FROM} WHERE account_id = ? AND (flagged = 1 OR folder = 'drafts' OR state NOT IN ('synced'))"
                ))?;
                let pinned = stmt
                    .query_map([&account.id], |r| Ok((r.get::<_, i64>("id")?, message_row(r)?)))?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                for (id, row) in latest.into_iter().chain(pinned) {
                    if seen.insert(id) {
                        out.push(row.into_wire());
                    }
                }
            }
            Ok(out)
        })
    }

    pub fn get_message_wire(&self, account_id: &AccountId, gmail_id: &RemoteId) -> Result<Option<WireMessage>> {
        self.read(|c| {
            let rows = query_messages(c, "WHERE account_id = ? AND gmail_id = ?", (account_id, gmail_id))?;
            Ok(into_wire_with_attachments(c, rows)?.into_iter().next())
        })
    }

    /// Every message in a conversation, oldest first, with its attachments
    pub fn query_thread(&self, account_id: &AccountId, thread_key: &ThreadKey) -> Result<Vec<WireMessage>> {
        self.read(|c| {
            let rows = query_messages(c, "WHERE account_id = ? AND thread_key = ? ORDER BY date, id", (account_id, thread_key))?;
            into_wire_with_attachments(c, rows)
        })
    }

    /// Drafts, newest first (shown as individual messages)
    /// The Drafts list, newest first; bodies stay on disk until one is opened
    pub fn list_draft_rows(&self, account_id: Option<&AccountId>) -> Result<Vec<DraftRow>> {
        self.read(|c| {
            let mut stmt = c.prepare_cached(
                "SELECT id, account_id, message_id_hdr, to_json, subject, date FROM messages
                 WHERE folder = 'drafts' AND (@accountId IS NULL OR account_id = @accountId)
                 ORDER BY date DESC LIMIT 500",
            )?;
            let rows = stmt.query_map(named_params! {"@accountId": account_id}, |r| {
                Ok(DraftRow {
                    id: r.get(0)?,
                    account_id: r.get(1)?,
                    message_id_hdr: r.get(2)?,
                    to: from_json(&r.get::<_, String>(3)?, "to"),
                    subject: r.get(4)?,
                    date_ms: r.get(5)?,
                })
            })?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    /// One message by its row, with its attachments
    pub fn get_message_wire_by_id(&self, id: MessageId) -> Result<Option<WireMessage>> {
        self.read(|c| {
            let rows = query_messages(c, "WHERE id = ?", [id])?;
            Ok(into_wire_with_attachments(c, rows)?.into_iter().next())
        })
    }

    /// One message by its Message-ID header
    pub fn get_message_wire_by_hdr(&self, account_id: &AccountId, hdr: &MsgIdHeader) -> Result<Option<WireMessage>> {
        self.read(|c| {
            Ok(query_messages(c, "WHERE account_id = ? AND message_id_hdr = ?", (account_id, hdr))?
                .into_iter()
                .next()
                .map(MessageRow::into_wire))
        })
    }

    /// Optimistic local mirror of a Gmail label action (remote writeback follows)
    pub fn apply_local_action(&self, account_id: &AccountId, gmail_ids: &[RemoteId], action: MailAction, value: Option<bool>) -> Result<()> {
        let sql = match action {
            MailAction::Seen => "UPDATE messages SET seen = ?3 WHERE account_id = ?1 AND gmail_id = ?2",
            MailAction::Flagged => "UPDATE messages SET flagged = ?3 WHERE account_id = ?1 AND gmail_id = ?2",
            MailAction::Archive => {
                "UPDATE messages SET folder = 'archive' WHERE account_id = ?1 AND gmail_id = ?2 AND folder = 'inbox'"
            }
            MailAction::Unarchive => {
                "UPDATE messages SET folder = 'inbox' WHERE account_id = ?1 AND gmail_id = ?2 AND folder = 'archive'"
            }
            MailAction::Trash => "UPDATE messages SET folder = 'trash' WHERE account_id = ?1 AND gmail_id = ?2",
            MailAction::Spam => "UPDATE messages SET folder = 'spam' WHERE account_id = ?1 AND gmail_id = ?2",
            MailAction::Inbox => "UPDATE messages SET folder = 'inbox' WHERE account_id = ?1 AND gmail_id = ?2",
        };
        let wants_value = matches!(action, MailAction::Seen | MailAction::Flagged);
        let v = value.unwrap_or(false);
        self.write_tx(|tx| {
            let mut stmt = tx.prepare(sql)?;
            for g in gmail_ids {
                if wants_value {
                    stmt.execute(params![account_id, g, v])?;
                } else {
                    stmt.execute(params![account_id, g])?;
                }
            }
            Ok(())
        })
    }

    pub fn count_messages(&self, account_id: &AccountId) -> Result<u32> {
        self.read(|c| Ok(c.prepare_cached("SELECT COUNT(*) FROM messages WHERE account_id = ?")?.query_row([account_id], |r| r.get(0))?))
    }

    // ---------- locally-authored messages ----------

    pub fn get_local_message(&self, account_id: &AccountId, hdr: &MsgIdHeader) -> Result<Option<LocalMessage>> {
        self.read(|c| {
            let Some(row) = query_messages(c, "WHERE account_id = ? AND message_id_hdr = ?", (account_id, hdr))?.into_iter().next()
            else {
                return Ok(None);
            };
            let id = row.id.get();
            let mut local = row.into_local();
            local.files = outgoing_files_of(c, id)?;
            Ok(Some(local))
        })
    }

    /// The files Flint attached to a local message, in order; None when
    /// Flint never wrote its file list (a draft made elsewhere, whose files
    /// are Gmail's)
    pub fn outgoing_files(&self, id: MessageId) -> Result<Option<Vec<OutgoingFile>>> {
        self.read(|c| {
            let files = outgoing_files_of(c, id.get())?;
            let known: bool = c
                .prepare_cached("SELECT EXISTS (SELECT 1 FROM outgoing_known WHERE message_id = ?)")?
                .query_row([id.get()], |r| r.get(0))?;
            Ok((known || !files.is_empty()).then_some(files))
        })
    }

    /// What the user typed in a draft written here. The draft may have been
    /// changed elsewhere since: it holds for the HTML it still makes.
    pub fn draft_source(&self, id: MessageId) -> Result<Option<String>> {
        self.read(|c| Ok(c.prepare_cached("SELECT source FROM draft_source WHERE message_id = ?")?.query_row([id.get()], |r| r.get(0)).optional()?))
    }

    /// Forget what only an unsent message needs: its attached files (Gmail's
    /// copy describes them) and what was typed
    pub fn clear_outgoing(&self, account_id: &AccountId, hdr: &MsgIdHeader) -> Result<()> {
        self.write_tx(|tx| {
            for table in ["outgoing_files", "draft_source"] {
                tx.execute(
                    &format!("DELETE FROM {table} WHERE message_id IN (SELECT id FROM messages WHERE account_id = ? AND message_id_hdr = ?)"),
                    (account_id, hdr),
                )?;
            }
            Ok(())
        })
    }

    /// Every file path some local message still refers to
    pub fn outgoing_paths(&self) -> Result<HashSet<std::path::PathBuf>> {
        self.read(|c| {
            let mut stmt = c.prepare("SELECT path FROM outgoing_files")?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows.into_iter().map(std::path::PathBuf::from).collect())
        })
    }

    /// Insert or replace the content of a locally-authored message. Existing
    /// rows keep their Gmail ids (and thread); new rows start with none.
    pub fn put_local_message(
        &self,
        input: &LocalMessageInput,
        hdr: &MsgIdHeader,
        from: &Mailbox,
        state: MessageState,
        folder: Folder,
        send_after: Option<i64>,
    ) -> Result<()> {
        let now = self.now();
        self.write_tx(|tx| {
            let id: i64 = tx.prepare_cached(
                "INSERT INTO messages (
                  account_id, thread_id, message_id_hdr, in_reply_to, refs,
                  from_name, from_addr, to_json, cc_json,
                  subject, date, snippet, body_state,
                  folder, seen, flagged, answered, category, important, state, send_after, send_error, att_count
                ) VALUES (
                  @accountId, @threadId, @messageIdHdr, @inReplyTo, @refs,
                  @fromName, @fromAddr, @toJson, @ccJson,
                  @subject, @date, @snippet, 'full',
                  @folder, 1, 0, 0, @category, 0, @state, @sendAfter, NULL, 0
                )
                ON CONFLICT(account_id, message_id_hdr) DO UPDATE SET
                  thread_id = COALESCE(messages.thread_id, excluded.thread_id),
                  in_reply_to = excluded.in_reply_to,
                  refs = excluded.refs,
                  from_name = excluded.from_name,
                  from_addr = excluded.from_addr,
                  to_json = excluded.to_json,
                  cc_json = excluded.cc_json,
                  subject = excluded.subject,
                  date = excluded.date,
                  snippet = excluded.snippet,
                  body_state = 'full',
                  folder = excluded.folder,
                  category = excluded.category,
                  state = excluded.state,
                  send_after = excluded.send_after,
                  send_error = NULL
                RETURNING id",
            )?
            .query_row(
                named_params! {
                    "@accountId": input.account_id,
                    "@threadId": input.thread_id,
                    "@messageIdHdr": hdr,
                    "@inReplyTo": input.in_reply_to,
                    "@refs": to_json(&input.references),
                    "@fromName": from.name,
                    "@fromAddr": from.address,
                    "@toJson": to_json(&input.to),
                    "@ccJson": to_json(&input.cc),
                    "@subject": input.subject,
                    "@date": now,
                    "@snippet": js_slice(&input.text, 200),
                    "@folder": folder,
                    "@category": input.category.unwrap_or_default(),
                    "@state": state,
                    "@sendAfter": send_after,
                },
                |r| r.get(0),
            )?;
            write_bodies(tx, id, &input.text, input.html.as_deref(), BodyWrite::Replace)?;
            write_bcc(tx, id, &input.bcc)?;
            write_source(tx, id, input.source.as_deref())?;
            write_outgoing_files(tx, id, &input.files)?;
            index_row(tx, id)
        })
    }

    pub fn delete_local_message(&self, account_id: &AccountId, hdr: &MsgIdHeader) -> Result<()> {
        self.write_tx(|tx| {
            let id: Option<i64> = tx
                .query_row("SELECT id FROM messages WHERE account_id = ? AND message_id_hdr = ?", (account_id, hdr), |r| r.get(0))
                .optional()?;
            if let Some(id) = id {
                unindex_row(tx, id)?;
                tx.execute("DELETE FROM messages WHERE id = ?", [id])?;
            }
            Ok(())
        })
    }

    pub fn set_local_state(&self, account_id: &AccountId, hdr: &MsgIdHeader, patch: &LocalPatch) -> Result<()> {
        use rusqlite::types::Value;
        let mut sets: Vec<&str> = Vec::new();
        let mut vals: Vec<Value> = Vec::new();
        fn opt<T: AsRef<str>>(v: &Option<T>) -> Value {
            v.as_ref().map(|s| Value::Text(s.as_ref().to_owned())).unwrap_or(Value::Null)
        }
        if let Some(s) = patch.state {
            sets.push("state = ?");
            vals.push(Value::Text(s.as_str().into()));
        }
        if let Some(f) = patch.folder {
            sets.push("folder = ?");
            vals.push(Value::Text(f.as_str().into()));
        }
        if let Some(v) = patch.send_after {
            sets.push("send_after = ?");
            vals.push(v.map(Value::Integer).unwrap_or(Value::Null));
        }
        if let Some(v) = &patch.send_error {
            sets.push("send_error = ?");
            vals.push(opt(v));
        }
        if let Some(v) = &patch.gmail_id {
            sets.push("gmail_id = ?");
            vals.push(opt(v));
        }
        if let Some(v) = &patch.gmail_draft_id {
            sets.push("gmail_draft_id = ?");
            vals.push(opt(v));
        }
        if let Some(v) = &patch.thread_id {
            sets.push("thread_id = ?");
            vals.push(opt(v));
        }
        if sets.is_empty() {
            return Ok(());
        }
        vals.push(Value::Text(account_id.to_string()));
        vals.push(Value::Text(hdr.to_string()));
        self.write(|c| {
            c.execute(
                &format!("UPDATE messages SET {} WHERE account_id = ? AND message_id_hdr = ?", sets.join(", ")),
                rusqlite::params_from_iter(vals),
            )?;
            Ok(())
        })
    }

    /// \Answered on the parent of one of our replies (Gmail never reports it)
    pub fn set_answered(&self, account_id: &AccountId, parent_hdr: &MsgIdHeader, answered: bool) -> Result<()> {
        self.write(|c| {
            c.execute(
                "UPDATE messages SET answered = ? WHERE account_id = ? AND message_id_hdr = ?",
                params![answered, account_id, parent_hdr],
            )?;
            Ok(())
        })
    }

    /// Does any of our outgoing mail (other than `except`) still reply to this parent?
    pub fn has_own_reply(&self, account_id: &AccountId, parent_hdr: &MsgIdHeader, own_address: &str, except: &MsgIdHeader) -> Result<bool> {
        self.read(|c| {
            Ok(c.query_row(
                "SELECT 1 FROM messages
                 WHERE account_id = ? AND in_reply_to = ? AND LOWER(from_addr) = LOWER(?)
                   AND message_id_hdr != ? LIMIT 1",
                rusqlite::params![account_id, parent_hdr, own_address, except],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
        })
    }
}
