//! Gmail REST v1: the [`GmailApi`]
//! trait the sync engine and outbox code against, a hand-written reqwest
//! client implementing it, and the message parsing pipeline. IMAP accounts
//! (iCloud) implement the same trait in `crate::imap`, translating labels,
//! history and drafts to mailboxes, rescans and APPENDs.
//!
//! Errors are [`GmailError`] with the HTTP status (0 for transport errors),
//! because callers branch on it: 404 means gone (or history expired), 429
//! and 5xx are transient.

use crate::search::SearchQuery;
use crate::db::{BodyState, LabelState, ParsedMessage};
use crate::google::oauth::TokenSource;
use crate::storage::html_to_text::best_plain_text;
use crate::attachments::{guess_inline, mark_inline};
use crate::imap::parse::is_file_part;
use crate::types::{Attachment, Category, Folder, Mailbox, MsgIdHeader};
use async_trait::async_trait;
use base64::Engine as _;
use regex::Regex;
use serde::de::{DeserializeOwned, IgnoredAny};
use serde::Deserialize;
use serde_json::json;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GmailError {
    /// HTTP status; 0 for transport-level failures (offline, DNS, reset)
    pub status: u16,
    pub message: String,
}

impl GmailError {
    pub fn new(status: u16, message: impl Into<String>) -> GmailError {
        GmailError { status, message: message.into() }
    }
}

impl fmt::Display for GmailError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for GmailError {}

pub type GResult<T> = Result<T, GmailError>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    pub email_address: String,
    pub history_id: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ListOpts {
    pub label_ids: Option<Vec<String>>,
    pub max_results: Option<u32>,
    pub q: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IdPage {
    pub ids: Vec<String>,
    pub next_page_token: Option<String>,
}

/// One history record, normalized (nulls dropped)
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HistoryEntry {
    pub messages_added: Vec<String>,
    pub messages_deleted: Vec<String>,
    /// (message id, its labels after the change)
    pub label_changes: Vec<(String, Vec<String>)>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HistoryPage {
    pub history: Vec<HistoryEntry>,
    pub history_id: Option<String>,
    pub next_page_token: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SentRef {
    pub id: String,
    pub thread_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftRef {
    pub draft_id: String,
    pub message_id: String,
    pub thread_id: String,
}

/// Everything the engine asks of Gmail (the TS GmailApi class's surface)
#[async_trait]
pub trait GmailApi: Send + Sync {
    async fn get_profile(&self) -> GResult<Profile>;
    async fn list_message_ids(&self, page_token: Option<&str>, opts: ListOpts) -> GResult<IdPage>;
    /// Ids of the messages the server finds for a search, a page at a time,
    /// newest first. It may find more than match exactly (see `crate::search`).
    async fn search(&self, query: &SearchQuery, page_token: Option<&str>) -> GResult<IdPage> {
        let Some(q) = crate::search::gmail::query(query) else { return Ok(IdPage::default()) };
        self.list_message_ids(page_token, ListOpts { q: Some(q), ..ListOpts::default() }).await
    }
    /// Every message id carrying a label (or every id at all), across pages,
    /// deduplicated, in listing order (newest first, like the TS Set)
    async fn list_all_message_ids(&self, label_ids: Option<Vec<String>>) -> GResult<Vec<String>>;
    /// Gmail id of a message by its Message-ID header
    async fn find_by_message_id(&self, message_id_hdr: &str) -> GResult<Option<String>>;
    /// Full fetch; None when the message no longer exists
    async fn get_message(&self, id: &str) -> GResult<Option<ParsedMessage>>;
    /// Headers, labels, snippet, dates (bodies 'missing'); None when gone
    async fn get_message_metadata(&self, id: &str) -> GResult<Option<ParsedMessage>>;
    async fn list_history(&self, start_history_id: &str, page_token: Option<&str>) -> GResult<HistoryPage>;
    async fn batch_modify(&self, ids: &[String], add: &[&str], remove: &[&str]) -> GResult<()>;
    async fn send(&self, raw: &[u8], thread_id: Option<&str>) -> GResult<SentRef>;
    async fn create_draft(&self, raw: &[u8], thread_id: Option<&str>) -> GResult<DraftRef>;
    async fn update_draft(&self, draft_id: &str, raw: &[u8], thread_id: Option<&str>) -> GResult<DraftRef>;
    /// A 404 means it is already gone, which is the goal
    async fn delete_draft(&self, draft_id: &str) -> GResult<()>;
    /// The draft id wrapping a draft message id (synced drafts don't carry it)
    async fn find_draft_id_for_message(&self, message_id: &str) -> GResult<Option<String>>;
    async fn trash(&self, id: &str) -> GResult<()>;
    async fn untrash(&self, id: &str) -> GResult<()>;
    /// Attachment parts of these messages, without their bodies (Gmail: the
    /// part structure only; IMAP: BODYSTRUCTURE), in input order; None for a
    /// message that no longer exists. Which parts are inline is the parser's
    /// guess here (no HTML); the store settles it against the stored body.
    async fn list_attachments(&self, ids: &[String]) -> GResult<Vec<Option<Vec<Attachment>>>>;
    /// One attachment's bytes, decoded. A stale Gmail attachment id fails
    /// with a 4xx; callers refresh it with `list_attachments` and retry.
    async fn get_attachment(&self, id: &str, att: &Attachment) -> GResult<Vec<u8>>;
    /// A hint that these messages are about to be fetched one by one
    /// (metadata, or in full), so a backend that can batch may fetch them
    /// together now. Best effort: failures are left to the single fetches.
    async fn prefetch(&self, _ids: &[String], _metadata: bool) {}
}

// ---------- REST client ----------

const BASE: &str = "https://gmail.googleapis.com/gmail/v1/users/me";

/// Gmail's retry rules: three retries at 1, 2 and 4 s on 429, 500, 502 and
/// 503 (Retry-After not read: flint#3); a network error is not retried (the
/// caller sees status 0); the first 401 refreshes the token once, without
/// using up a retry; 404 is the caller's business
pub(crate) fn retry_policy() -> kiln_net::retry::Policy {
    use kiln_net::retry::{Backoff, Policy, Reauth};
    Policy {
        attempts: 4,
        backoff: Backoff { base: Duration::from_secs(1), factor: 2, cap: Duration::from_secs(4) },
        retry_5xx: false,
        retry_statuses: &[429, 500, 502, 503],
        retry_transport: false,
        honor_retry_after: false,
        max_wait: Duration::from_secs(30),
        rate_limit: None,
        not_found: &[],
        reauth: Reauth::Once,
    }
}

pub struct GmailClient {
    http: reqwest::Client,
    auth: Arc<dyn TokenSource>,
    base: String,
}

fn b64url(raw: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(raw)
}

/// Google's error JSON (`{"error": {"message": ...}}`), else the raw body
fn error_message(body: &str, status: u16) -> String {
    #[derive(Deserialize)]
    struct Env {
        error: Option<serde_json::Value>,
    }
    if let Ok(Env { error: Some(e) }) = serde_json::from_str::<Env>(body) {
        if let Some(m) = e.get("message").and_then(|m| m.as_str()) {
            return m.to_string();
        }
        if let Some(s) = e.as_str() {
            return s.to_string();
        }
    }
    if body.trim().is_empty() {
        format!("Request failed with status code {status}")
    } else {
        body.chars().take(300).collect()
    }
}

impl GmailClient {
    pub fn new(http: reqwest::Client, auth: Arc<dyn TokenSource>) -> GmailClient {
        GmailClient { http, auth, base: BASE.to_string() }
    }

    /// Point at another server (tests)
    pub fn with_base(mut self, base: impl Into<String>) -> GmailClient {
        self.base = base.into();
        self
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }

    /// The media-upload form of an endpoint (`/upload/gmail/v1/...?uploadType=multipart`)
    fn upload_url(&self, path: &str) -> String {
        let base = match self.base.split_once("/gmail/v1/") {
            Some((host, rest)) => format!("{host}/upload/gmail/v1/{rest}"),
            None => format!("{}/upload", self.base),
        };
        format!("{base}{path}?uploadType=multipart")
    }

    /// One API call with backoff on transient failures, as GmailError
    async fn call<T: DeserializeOwned>(
        &self,
        label: &str,
        build: impl Fn(&reqwest::Client) -> reqwest::RequestBuilder + Send + Sync,
    ) -> GResult<T> {
        use kiln_net::retry::{Outcome, Step};
        let fail = |status: u16, msg: String| GmailError::new(status, format!("Gmail {label} failed: {msg}"));
        let policy = retry_policy();
        let mut refreshed = false;
        // Tries that count toward the policy's attempts (a refresh doesn't)
        let mut attempt = 1u32;
        loop {
            let token = self.auth.access_token(false).await?;
            let res = build(&self.http).bearer_auth(&token).send().await;
            let (status, body) = match res {
                Ok(r) => {
                    let status = r.status().as_u16();
                    match r.text().await {
                        Ok(b) => (status, b),
                        Err(e) => (0, e.to_string()),
                    }
                }
                Err(e) => (0, e.to_string()),
            };
            let outcome = if status == 0 { Outcome::Transport } else { Outcome::Status(status) };
            match policy.step(attempt, refreshed, outcome, None) {
                Step::Done => {
                    let text = if body.trim().is_empty() { "{}" } else { body.as_str() };
                    return serde_json::from_str(text).map_err(|e| fail(status, format!("unreadable response: {e}")));
                }
                // An access token Google no longer accepts: refresh once and retry
                Step::Reauth => {
                    refreshed = true;
                    self.auth.access_token(true).await?;
                }
                Step::Retry(wait) => {
                    tokio::time::sleep(wait).await;
                    attempt += 1;
                }
                // A transport error carries its own message
                _ if status == 0 => return Err(fail(0, body)),
                Step::NotFound | Step::RateLimited(_) | Step::Fail => {
                    return Err(fail(status, error_message(&body, status)))
                }
            }
        }
    }

    async fn get_parsed(&self, id: &str, format: &str, state: BodyState) -> GResult<Option<ParsedMessage>> {
        let url = self.url(&format!("/messages/{}", urlencode(id)));
        let res: GResult<GmailMessage> =
            self.call("messages.get", |h| h.get(&url).query(&[("format", format)])).await;
        match res {
            Ok(m) => Ok(Some(parse_gmail_message(&m, state))),
            // Messages can vanish between list and get (e.g. spam purge)
            Err(e) if e.status == 404 => Ok(None),
            Err(e) => Err(e),
        }
    }
}

/// Messages larger than this go through the upload endpoint: the plain
/// JSON one takes the message base64-encoded in the body, and Google turns
/// large request bodies away there (the upload endpoint takes up to 35 MB)
pub(crate) const INLINE_RAW_MAX: usize = 4 * 1024 * 1024;

/// A `multipart/related` upload body: the JSON metadata, then the message
/// itself. Returns the Content-Type (with its boundary) and the body.
pub(crate) fn related_upload(metadata: &serde_json::Value, raw: &[u8]) -> (String, Vec<u8>) {
    let boundary = format!("flint-{}", uuid::Uuid::new_v4().simple());
    let mut body = Vec::with_capacity(raw.len() + 256);
    body.extend_from_slice(format!("--{boundary}\r\nContent-Type: application/json; charset=UTF-8\r\n\r\n").as_bytes());
    body.extend_from_slice(metadata.to_string().as_bytes());
    body.extend_from_slice(format!("\r\n--{boundary}\r\nContent-Type: message/rfc822\r\n\r\n").as_bytes());
    body.extend_from_slice(raw);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    (format!("multipart/related; boundary={boundary}"), body)
}

/// `threadId` only when there is one (JSON.stringify drops undefined)
fn with_thread(mut v: serde_json::Value, thread_id: Option<&str>) -> serde_json::Value {
    if let Some(t) = thread_id {
        v["threadId"] = json!(t);
    }
    v
}

fn urlencode(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct ListResponse {
    #[serde(default)]
    messages: Vec<IdOnly>,
    next_page_token: Option<String>,
}

#[derive(Deserialize, Default)]
struct IdOnly {
    id: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct ProfileResponse {
    email_address: Option<String>,
    history_id: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct HistoryMessage {
    id: Option<String>,
    #[serde(default)]
    label_ids: Vec<String>,
}

#[derive(Deserialize, Default)]
struct HistoryMessageRef {
    message: Option<HistoryMessage>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct HistoryRecord {
    #[serde(default)]
    messages_added: Vec<HistoryMessageRef>,
    #[serde(default)]
    messages_deleted: Vec<HistoryMessageRef>,
    #[serde(default)]
    labels_added: Vec<HistoryMessageRef>,
    #[serde(default)]
    labels_removed: Vec<HistoryMessageRef>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct HistoryResponse {
    #[serde(default)]
    history: Vec<HistoryRecord>,
    history_id: Option<String>,
    next_page_token: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct SendResponse {
    id: Option<String>,
    thread_id: Option<String>,
}

#[derive(Deserialize, Default)]
struct DraftResponse {
    id: Option<String>,
    message: Option<SendResponse>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct DraftListResponse {
    #[serde(default)]
    drafts: Vec<DraftResponse>,
    next_page_token: Option<String>,
}

#[async_trait]
impl GmailApi for GmailClient {
    async fn get_profile(&self) -> GResult<Profile> {
        let url = self.url("/profile");
        let p: ProfileResponse = self.call("getProfile", |h| h.get(&url)).await?;
        Ok(Profile { email_address: p.email_address.unwrap_or_default(), history_id: p.history_id.unwrap_or_default() })
    }

    async fn list_message_ids(&self, page_token: Option<&str>, opts: ListOpts) -> GResult<IdPage> {
        let url = self.url("/messages");
        let mut query: Vec<(&str, String)> = vec![
            ("maxResults", opts.max_results.unwrap_or(100).to_string()),
            ("includeSpamTrash", "true".into()),
        ];
        for l in opts.label_ids.iter().flatten() {
            query.push(("labelIds", l.clone()));
        }
        if let Some(q) = &opts.q {
            query.push(("q", q.clone()));
        }
        if let Some(t) = page_token {
            query.push(("pageToken", t.to_string()));
        }
        let res: ListResponse = self.call("messages.list", |h| h.get(&url).query(&query)).await?;
        Ok(IdPage {
            ids: res.messages.into_iter().filter_map(|m| m.id).collect(),
            next_page_token: res.next_page_token.filter(|t| !t.is_empty()),
        })
    }

    async fn list_all_message_ids(&self, label_ids: Option<Vec<String>>) -> GResult<Vec<String>> {
        let mut seen = HashSet::new();
        let mut ids = Vec::new();
        let mut token: Option<String> = None;
        loop {
            let page = self
                .list_message_ids(
                    token.as_deref(),
                    ListOpts { label_ids: label_ids.clone(), max_results: Some(500), q: None },
                )
                .await?;
            ids.extend(page.ids.into_iter().filter(|id| seen.insert(id.clone())));
            token = page.next_page_token;
            if token.is_none() {
                return Ok(ids);
            }
        }
    }

    async fn find_by_message_id(&self, hdr: &str) -> GResult<Option<String>> {
        let page = self
            .list_message_ids(
                None,
                ListOpts { label_ids: None, max_results: Some(1), q: Some(format!("rfc822msgid:{hdr}")) },
            )
            .await?;
        Ok(page.ids.into_iter().next())
    }

    async fn get_message(&self, id: &str) -> GResult<Option<ParsedMessage>> {
        self.get_parsed(id, "full", BodyState::Full).await
    }

    async fn get_message_metadata(&self, id: &str) -> GResult<Option<ParsedMessage>> {
        self.get_parsed(id, "metadata", BodyState::Missing).await
    }

    async fn list_history(&self, start: &str, page_token: Option<&str>) -> GResult<HistoryPage> {
        let url = self.url("/history");
        let mut query: Vec<(&str, String)> = vec![("startHistoryId", start.to_string()), ("maxResults", "100".into())];
        if let Some(t) = page_token {
            query.push(("pageToken", t.to_string()));
        }
        let res: HistoryResponse = self.call("history.list", |h| h.get(&url).query(&query)).await?;
        let ids = |v: Vec<HistoryMessageRef>| -> Vec<String> {
            v.into_iter().filter_map(|m| m.message.and_then(|m| m.id)).collect()
        };
        let history = res
            .history
            .into_iter()
            .map(|h| HistoryEntry {
                messages_added: ids(h.messages_added),
                messages_deleted: ids(h.messages_deleted),
                label_changes: h
                    .labels_added
                    .into_iter()
                    .chain(h.labels_removed)
                    .filter_map(|l| l.message.and_then(|m| m.id.map(|id| (id, m.label_ids))))
                    .collect(),
            })
            .collect();
        Ok(HistoryPage {
            history,
            history_id: res.history_id,
            next_page_token: res.next_page_token.filter(|t| !t.is_empty()),
        })
    }

    async fn batch_modify(&self, ids: &[String], add: &[&str], remove: &[&str]) -> GResult<()> {
        if ids.is_empty() {
            return Ok(());
        }
        let url = self.url("/messages/batchModify");
        let body = json!({ "ids": ids, "addLabelIds": add, "removeLabelIds": remove });
        let _: IgnoredAny = self.call("messages.batchModify", |h| h.post(&url).json(&body)).await?;
        Ok(())
    }

    async fn send(&self, raw: &[u8], thread_id: Option<&str>) -> GResult<SentRef> {
        let res: SendResponse = if raw.len() > INLINE_RAW_MAX {
            let url = self.upload_url("/messages/send");
            let (content_type, body) = related_upload(&with_thread(json!({}), thread_id), raw);
            self.call("messages.send", |h| h.post(&url).header("content-type", &content_type).body(body.clone())).await?
        } else {
            let url = self.url("/messages/send");
            let body = with_thread(json!({ "raw": b64url(raw) }), thread_id);
            self.call("messages.send", |h| h.post(&url).json(&body)).await?
        };
        Ok(SentRef { id: res.id.unwrap_or_default(), thread_id: res.thread_id.unwrap_or_default() })
    }

    async fn create_draft(&self, raw: &[u8], thread_id: Option<&str>) -> GResult<DraftRef> {
        let res: DraftResponse = if raw.len() > INLINE_RAW_MAX {
            let url = self.upload_url("/drafts");
            let (content_type, body) = related_upload(&json!({ "message": with_thread(json!({}), thread_id) }), raw);
            self.call("drafts.create", |h| h.post(&url).header("content-type", &content_type).body(body.clone())).await?
        } else {
            let url = self.url("/drafts");
            let body = json!({ "message": with_thread(json!({ "raw": b64url(raw) }), thread_id) });
            self.call("drafts.create", |h| h.post(&url).json(&body)).await?
        };
        let m = res.message.unwrap_or_default();
        Ok(DraftRef {
            draft_id: res.id.unwrap_or_default(),
            message_id: m.id.unwrap_or_default(),
            thread_id: m.thread_id.unwrap_or_default(),
        })
    }

    async fn update_draft(&self, draft_id: &str, raw: &[u8], thread_id: Option<&str>) -> GResult<DraftRef> {
        let res: DraftResponse = if raw.len() > INLINE_RAW_MAX {
            let url = self.upload_url(&format!("/drafts/{}", urlencode(draft_id)));
            let (content_type, body) = related_upload(&json!({ "message": with_thread(json!({}), thread_id) }), raw);
            self.call("drafts.update", |h| h.put(&url).header("content-type", &content_type).body(body.clone())).await?
        } else {
            let url = self.url(&format!("/drafts/{}", urlencode(draft_id)));
            let body = json!({ "message": with_thread(json!({ "raw": b64url(raw) }), thread_id) });
            self.call("drafts.update", |h| h.put(&url).json(&body)).await?
        };
        let m = res.message.unwrap_or_default();
        Ok(DraftRef {
            draft_id: res.id.unwrap_or_else(|| draft_id.to_string()),
            message_id: m.id.unwrap_or_default(),
            thread_id: m.thread_id.unwrap_or_default(),
        })
    }

    async fn delete_draft(&self, draft_id: &str) -> GResult<()> {
        let url = self.url(&format!("/drafts/{}", urlencode(draft_id)));
        match self.call::<IgnoredAny>("drafts.delete", |h| h.delete(&url)).await {
            Ok(_) => Ok(()),
            Err(e) if e.status == 404 => Ok(()),
            Err(e) => Err(e),
        }
    }

    async fn find_draft_id_for_message(&self, message_id: &str) -> GResult<Option<String>> {
        let url = self.url("/drafts");
        let mut token: Option<String> = None;
        loop {
            let mut query: Vec<(&str, String)> = vec![("maxResults", "500".into())];
            if let Some(t) = &token {
                query.push(("pageToken", t.clone()));
            }
            let res: DraftListResponse = self.call("drafts.list", |h| h.get(&url).query(&query)).await?;
            let hit = res
                .drafts
                .into_iter()
                .find(|d| d.message.as_ref().and_then(|m| m.id.as_deref()) == Some(message_id))
                .and_then(|d| d.id);
            if hit.is_some() {
                return Ok(hit);
            }
            token = res.next_page_token.filter(|t| !t.is_empty());
            if token.is_none() {
                return Ok(None);
            }
        }
    }

    async fn trash(&self, id: &str) -> GResult<()> {
        let url = self.url(&format!("/messages/{}/trash", urlencode(id)));
        let _: IgnoredAny = self.call("messages.trash", |h| h.post(&url)).await?;
        Ok(())
    }

    async fn untrash(&self, id: &str) -> GResult<()> {
        let url = self.url(&format!("/messages/{}/untrash", urlencode(id)));
        let _: IgnoredAny = self.call("messages.untrash", |h| h.post(&url)).await?;
        Ok(())
    }

    async fn list_attachments(&self, ids: &[String]) -> GResult<Vec<Option<Vec<Attachment>>>> {
        use futures::{StreamExt, TryStreamExt};
        let fields = attachment_fields(PART_DEPTH);
        // Collected first: a lazy map would put its closure in the future's type
        let futs: Vec<_> = ids.iter().map(|id| self.attachment_parts(id, &fields)).collect();
        futures::stream::iter(futs).buffered(LIST_ATTACHMENTS_CONCURRENCY).try_collect().await
    }

    async fn get_attachment(&self, id: &str, att: &Attachment) -> GResult<Vec<u8>> {
        if let Some(fetch_id) = att.fetch_id.as_deref().filter(|f| !f.is_empty()) {
            return self.attachment_data(id, fetch_id).await;
        }
        // No attachment id: a small part, whose data comes with the message
        let url = self.url(&format!("/messages/{}", urlencode(id)));
        let m: GmailMessage = self.call("messages.get", |h| h.get(&url).query(&[("format", "full")])).await?;
        let gone = || GmailError::new(404, "Gmail no longer has this attachment");
        let part = m.payload.as_ref().and_then(|p| find_part(p, &att.part_id)).ok_or_else(gone)?;
        let body = part.body.clone().unwrap_or_default();
        if let Some(data) = body.data.as_deref().filter(|d| !d.is_empty()) {
            return Ok(decode_part_bytes(data));
        }
        match body.attachment_id.as_deref().filter(|a| !a.is_empty()) {
            Some(fetch_id) => self.attachment_data(id, fetch_id).await,
            None if body.size.unwrap_or(0) == 0 => Ok(Vec::new()),
            None => Err(gone()),
        }
    }
}

/// Messages whose part structure is fetched at once
const LIST_ATTACHMENTS_CONCURRENCY: usize = 6;

impl GmailClient {
    /// One message's part structure, bodies left out by the fields mask
    async fn attachment_parts(&self, id: &str, fields: &str) -> GResult<Option<Vec<Attachment>>> {
        let url = self.url(&format!("/messages/{}", urlencode(id)));
        let res: GResult<GmailMessage> =
            self.call("messages.get", |h| h.get(&url).query(&[("format", "full"), ("fields", fields)])).await;
        match res {
            Ok(m) => Ok(Some(extract_attachments(m.payload.as_ref()))),
            Err(e) if e.status == 404 => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// users.messages.attachments.get, decoded
    async fn attachment_data(&self, id: &str, fetch_id: &str) -> GResult<Vec<u8>> {
        let url = self.url(&format!("/messages/{}/attachments/{}", urlencode(id), urlencode(fetch_id)));
        let body: AttachmentBody = self.call("attachments.get", |h| h.get(&url)).await?;
        Ok(decode_part_bytes(body.data.as_deref().unwrap_or("")))
    }
}

// ---------- parsing ----------

/// Gmail's Message resource (the parts the parser reads)
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GmailMessage {
    pub id: Option<String>,
    pub thread_id: Option<String>,
    #[serde(default)]
    pub label_ids: Option<Vec<String>>,
    pub snippet: Option<String>,
    pub internal_date: Option<String>,
    pub payload: Option<MessagePart>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessagePart {
    pub part_id: Option<String>,
    pub mime_type: Option<String>,
    pub filename: Option<String>,
    #[serde(default)]
    pub headers: Option<Vec<Header>>,
    pub body: Option<PartBody>,
    #[serde(default)]
    pub parts: Option<Vec<MessagePart>>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Header {
    pub name: Option<String>,
    pub value: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PartBody {
    pub data: Option<String>,
    /// Decoded size in bytes
    pub size: Option<i64>,
    /// Set when the content must be fetched with attachments.get
    pub attachment_id: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct AttachmentBody {
    data: Option<String>,
}

static ANGLE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(.*?)<([^<>]+)>\s*$").unwrap());
static QUOTED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"^"(.*)"$"#).unwrap());
static BRACKETS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^<|>$").unwrap());

fn js_trim(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
}

/// Minimal RFC 5322 address-list parser (same forms the TS parser handles)
pub fn parse_address_list(input: Option<&str>) -> Vec<Mailbox> {
    let Some(input) = input.filter(|s| !s.is_empty()) else { return Vec::new() };
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut in_angle = false;
    for ch in input.chars() {
        if ch == '"' {
            in_quotes = !in_quotes;
        } else if ch == '<' && !in_quotes {
            in_angle = true;
        } else if ch == '>' && !in_quotes {
            in_angle = false;
        }
        if ch == ',' && !in_quotes && !in_angle {
            parts.push(std::mem::take(&mut current));
        } else {
            current.push(ch);
        }
    }
    parts.push(current);

    let mut out = Vec::new();
    for raw in parts {
        let trimmed = js_trim(&raw);
        if trimmed.is_empty() {
            continue;
        }
        if let Some(c) = ANGLE.captures(trimmed) {
            let name = js_trim(&QUOTED.replace(js_trim(&c[1]), "$1")).to_string();
            let address = js_trim(&c[2]).to_lowercase();
            if address.contains('@') {
                out.push(Mailbox { name: (!name.is_empty()).then_some(name), address });
            }
        } else if trimmed.contains('@') {
            out.push(Mailbox { name: None, address: BRACKETS.replace_all(trimmed, "").to_lowercase() });
        }
    }
    out
}

/// Node's lenient base64url decode (padding optional, standard alphabet tolerated)
fn decode_part_data(data: &str) -> String {
    String::from_utf8_lossy(&decode_part_bytes(data)).into_owned()
}

/// The bytes of a base64url `data` field (lenient, as [`decode_part_data`])
pub fn decode_part_bytes(data: &str) -> Vec<u8> {
    let cleaned: String = data
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '=')
        .map(|c| match c {
            '+' => '-',
            '/' => '_',
            c => c,
        })
        .collect();
    base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(cleaned.as_bytes()).unwrap_or_else(|_| {
        // Trailing garbage: decode what forms whole quanta, as Node does
        let usable = cleaned.len() - cleaned.len() % 4;
        base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(&cleaned.as_bytes()[..usable]).unwrap_or_default()
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bodies {
    pub text: String,
    pub html: Option<String>,
    pub has_calendar: bool,
}

/// A part header's value (first of that name)
fn part_header<'a>(p: &'a MessagePart, name: &str) -> Option<&'a str> {
    p.headers.iter().flatten().find(|h| h.name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(name)))?.value.as_deref()
}

/// Content-Disposition type, lowercased ("inline", "attachment")
fn disposition_of(p: &MessagePart) -> Option<String> {
    let v = part_header(p, "content-disposition")?;
    let ty = v.split(';').next().unwrap_or("").trim().to_lowercase();
    (!ty.is_empty()).then_some(ty)
}

/// A text part that is a file rather than a body: marked as an attachment,
/// or named without being marked inline
fn is_text_file(p: &MessagePart) -> bool {
    is_file_part(disposition_of(p).as_deref(), p.filename.as_deref())
}

/// Depth-first walk for the first text/plain and text/html parts that
/// aren't files, plus calendar detection; HTML-only (or token-text) mail
/// gets derived text
pub fn extract_bodies(part: Option<&MessagePart>) -> Bodies {
    fn walk(p: &MessagePart, text: &mut String, html: &mut Option<String>, cal: &mut bool) {
        let mime = p.mime_type.as_deref().unwrap_or("");
        if mime == "text/calendar" || p.filename.as_deref().unwrap_or("").to_lowercase().ends_with(".ics") {
            *cal = true;
        }
        let data =
            p.body.as_ref().and_then(|b| b.data.as_deref()).filter(|d| !d.is_empty() && !is_text_file(p));
        match data {
            Some(d) if mime == "text/plain" && text.is_empty() => *text = decode_part_data(d),
            Some(d) if mime == "text/html" && html.is_none() => *html = Some(decode_part_data(d)),
            _ => {}
        }
        for child in p.parts.iter().flatten() {
            walk(child, text, html, cal);
        }
    }
    let mut text = String::new();
    let mut html = None;
    let mut has_calendar = false;
    if let Some(p) = part {
        walk(p, &mut text, &mut html, &mut has_calendar);
    }
    Bodies { text: best_plain_text(&text, html.as_deref()), html, has_calendar }
}

/// Every part that is not the message's text or HTML body, in structure
/// order: files, inline images, attached messages. Multiparts are walked
/// into; an attached message (message/rfc822) is one attachment, its own
/// parts are not. Which parts are inline is guessed (a Content-ID inside a
/// multipart/related, or marked inline); [`parse_gmail_message`] settles it
/// against the HTML when it has it.
pub fn extract_attachments(part: Option<&MessagePart>) -> Vec<Attachment> {
    fn walk(p: &MessagePart, in_related: bool, out: &mut Vec<Attachment>) {
        let mime = p.mime_type.as_deref().unwrap_or("application/octet-stream").trim().to_lowercase();
        if mime.starts_with("multipart/") {
            let related = mime == "multipart/related";
            for child in p.parts.iter().flatten() {
                walk(child, related, out);
            }
            return;
        }
        let filename = p.filename.as_deref().unwrap_or("").trim().to_string();
        let disposition = disposition_of(p);
        let is_file = is_file_part(disposition.as_deref(), Some(&filename));
        // Bodies, and a calendar alternative to them (invites attach the .ics again)
        if matches!(mime.as_str(), "text/plain" | "text/html" | "text/calendar") && !is_file {
            return;
        }
        let body = p.body.as_ref();
        let fetch_id = body.and_then(|b| b.attachment_id.clone()).filter(|a| !a.is_empty());
        let size = body
            .and_then(|b| b.size)
            .map(|n| n.max(0) as u64)
            .or_else(|| body.and_then(|b| b.data.as_deref()).map(|d| decode_part_bytes(d).len() as u64))
            .unwrap_or(0);
        // An empty, nameless leaf is structure, not a file
        if filename.is_empty() && fetch_id.is_none() && size == 0 && mime != "message/rfc822" {
            return;
        }
        let content_id = part_header(p, "content-id")
            .map(|c| c.trim().trim_start_matches('<').trim_end_matches('>').trim().to_string())
            .filter(|c| !c.is_empty());
        out.push(Attachment {
            idx: out.len() as u32,
            part_id: p.part_id.clone().unwrap_or_default(),
            filename,
            inline: guess_inline(content_id.as_deref(), disposition.as_deref(), in_related),
            mime_type: mime,
            size,
            content_id,
            disposition,
            fetch_id,
            encoding: None,
        });
    }
    let mut out = Vec::new();
    if let Some(p) = part {
        walk(p, false, &mut out);
    }
    out
}

/// The part with this `partId` (the payload itself is "")
fn find_part<'a>(p: &'a MessagePart, part_id: &str) -> Option<&'a MessagePart> {
    if p.part_id.as_deref().unwrap_or("") == part_id {
        return Some(p);
    }
    p.parts.iter().flatten().find_map(|c| find_part(c, part_id))
}

/// Nesting levels of parts the attachment fields mask reaches (mixed →
/// related → alternative is three; mail rarely goes past five)
pub const PART_DEPTH: usize = 8;

/// A `fields` mask for messages.get that keeps the part structure (ids,
/// types, names, headers, sizes, attachment ids) and drops every body's data
pub fn attachment_fields(depth: usize) -> String {
    fn part(depth: usize) -> String {
        let mut s = String::from("partId,mimeType,filename,headers(name,value),body(size,attachmentId)");
        if depth > 0 {
            s.push_str(&format!(",parts({})", part(depth - 1)));
        }
        s
    }
    format!("id,payload({})", part(depth))
}

/// Gmail snippets are HTML-entity encoded (same replacement order as TS)
fn decode_snippet(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ")
}

pub fn labels_to_state(labels: &[String]) -> LabelState {
    let has = |l: &str| labels.iter().any(|x| x == l);
    let folder = if has("DRAFT") {
        Folder::Drafts
    } else if has("SPAM") {
        Folder::Spam
    } else if has("TRASH") {
        Folder::Trash
    } else if has("INBOX") {
        Folder::Inbox
    } else if has("SENT") {
        Folder::Sent
    } else {
        Folder::Archive
    };
    LabelState { folder, seen: !has("UNREAD"), flagged: has("STARRED"), important: has("IMPORTANT") }
}

pub fn category_of(labels: &[String], has_calendar: bool) -> Category {
    let has = |l: &str| labels.iter().any(|x| x == l);
    if has_calendar {
        return Category::Invites;
    }
    if has("CATEGORY_PERSONAL") {
        return Category::People;
    }
    if has("CATEGORY_UPDATES") || has("CATEGORY_PROMOTIONS") || has("CATEGORY_SOCIAL") || has("CATEGORY_FORUMS") {
        return Category::Notifications;
    }
    Category::People
}

use kiln_core::time::now_ms;

pub fn parse_gmail_message(res: &GmailMessage, body_state: BodyState) -> ParsedMessage {
    let mut headers: HashMap<String, String> = HashMap::new();
    if let Some(hs) = res.payload.as_ref().and_then(|p| p.headers.as_ref()) {
        for h in hs {
            if let (Some(name), Some(value)) = (&h.name, &h.value) {
                let key = name.to_lowercase();
                if !key.is_empty() {
                    headers.entry(key).or_insert_with(|| value.clone());
                }
            }
        }
    }
    let header = |k: &str| headers.get(k).map(String::as_str);
    let labels: &[String] = res.label_ids.as_deref().unwrap_or(&[]);
    let bodies = extract_bodies(res.payload.as_ref());
    // The metadata format carries no parts: leave what is stored alone
    let attachments = (body_state == BodyState::Full).then(|| {
        let mut a = extract_attachments(res.payload.as_ref());
        mark_inline(&mut a, bodies.html.as_deref());
        a
    });
    let from = parse_address_list(header("from")).into_iter().next().unwrap_or_default();
    let reply_to = parse_address_list(header("reply-to")).into_iter().next();
    let references = header("references")
        .unwrap_or("")
        .split(|c: char| c.is_whitespace())
        .filter(|r| r.starts_with('<'))
        .map(MsgIdHeader::from)
        .collect();
    let state = labels_to_state(labels);
    // Number(internalDate ?? Date.now()); a non-numeric value is NaN in JS, 0 here
    let date_ms = match &res.internal_date {
        Some(d) => d.trim().parse::<f64>().map(|f| f as i64).unwrap_or(0),
        None => now_ms(),
    };
    ParsedMessage {
        gmail_id: res.id.as_deref().unwrap_or_default().into(),
        thread_id: res.thread_id.as_deref().unwrap_or_default().into(),
        message_id_hdr: header("message-id").map(MsgIdHeader::from),
        in_reply_to: header("in-reply-to").map(MsgIdHeader::from),
        references,
        from_name: from.name,
        from_addr: from.address,
        to: parse_address_list(header("to")),
        cc: parse_address_list(header("cc")),
        bcc: parse_address_list(header("bcc")),
        reply_to,
        subject: header("subject").unwrap_or("").to_string(),
        date_ms,
        snippet: decode_snippet(res.snippet.as_deref().unwrap_or("")),
        body_text: bodies.text,
        body_html: bodies.html,
        body_state,
        folder: state.folder,
        seen: state.seen,
        flagged: state.flagged,
        category: category_of(labels, bodies.has_calendar),
        important: state.important,
        attachments,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b64(s: &str) -> String {
        b64url(s.as_bytes())
    }

    fn part(mime: &str, data: &str) -> serde_json::Value {
        json!({ "mimeType": mime, "body": { "data": b64(data) } })
    }

    fn message(mut payload: serde_json::Value) -> GmailMessage {
        payload["headers"] = json!([
            { "name": "From", "value": "Sender <sender@example.com>" },
            { "name": "Subject", "value": "Hello" },
            { "name": "Message-ID", "value": "<m1@example.com>" }
        ]);
        serde_json::from_value(json!({
            "id": "g1",
            "threadId": "t1",
            "labelIds": ["INBOX", "UNREAD"],
            "internalDate": "1700000000000",
            "snippet": "snip &amp; more",
            "payload": payload
        }))
        .unwrap()
    }

    #[test]
    fn keeps_a_real_text_part_alongside_html() {
        let m = message(json!({
            "mimeType": "multipart/alternative",
            "parts": [part("text/plain", "The plain version of this message."), part("text/html", "<p>The <b>HTML</b> version</p>")]
        }));
        let p = parse_gmail_message(&m, BodyState::Full);
        assert_eq!(p.body_text, "The plain version of this message.");
        assert_eq!(p.body_html.as_deref(), Some("<p>The <b>HTML</b> version</p>"));
        assert_eq!(p.body_state, BodyState::Full);
        assert_eq!(p.date_ms, 1_700_000_000_000);
        assert_eq!(p.message_id_hdr.as_deref(), Some("<m1@example.com>"));
    }

    #[test]
    fn derives_text_from_html_only_mail() {
        let m = message(part(
            "text/html",
            "<html><head><style>p{}</style></head><body><h1>Invoice #42</h1><p>Amount due: &euro;12</p></body></html>",
        ));
        let p = parse_gmail_message(&m, BodyState::Full);
        assert_eq!(p.body_text, "Invoice #42\nAmount due: €12");
        assert!(p.body_html.unwrap().contains("<h1>Invoice #42</h1>"));
    }

    #[test]
    fn replaces_a_token_text_part() {
        let m = message(json!({
            "mimeType": "multipart/alternative",
            "parts": [part("text/plain", "View online"), part("text/html", "<p>Your order has shipped and will arrive Tuesday.</p>")]
        }));
        assert_eq!(parse_gmail_message(&m, BodyState::Full).body_text, "Your order has shipped and will arrive Tuesday.");
    }

    #[test]
    fn finds_nested_parts_and_flags_calendar_invites() {
        let p: MessagePart = serde_json::from_value(json!({
            "mimeType": "multipart/mixed",
            "parts": [
                { "mimeType": "multipart/alternative", "parts": [part("text/plain", "Meeting at ten, bring the slides."), part("text/html", "<p>x</p>")] },
                { "mimeType": "text/calendar", "filename": "invite.ics", "body": { "data": b64("BEGIN:VCALENDAR") } }
            ]
        }))
        .unwrap();
        assert_eq!(
            extract_bodies(Some(&p)),
            Bodies { text: "Meeting at ten, bring the slides.".into(), html: Some("<p>x</p>".into()), has_calendar: true }
        );
    }

    #[test]
    fn metadata_only_fetch_is_missing_its_bodies() {
        let m = message(json!({ "mimeType": "multipart/alternative", "parts": [] }));
        let p = parse_gmail_message(&m, BodyState::Missing);
        assert_eq!(p.gmail_id, "g1");
        assert_eq!(p.thread_id, "t1");
        assert_eq!(p.subject, "Hello");
        assert_eq!(p.from_addr, "sender@example.com");
        assert_eq!(p.from_name.as_deref(), Some("Sender"));
        assert_eq!(p.snippet, "snip & more");
        assert_eq!(p.body_text, "");
        assert_eq!(p.body_html, None);
        assert_eq!(p.body_state, BodyState::Missing);
        assert_eq!(p.folder, Folder::Inbox);
        assert!(!p.seen);
    }

    #[test]
    fn parses_address_lists() {
        let mb = |n: Option<&str>, a: &str| Mailbox { name: n.map(str::to_string), address: a.into() };
        assert_eq!(
            parse_address_list(Some(r#""Doe, Jane" <Jane@X.com>, bob@y.com, <c@z.com>, Name Only, Al <al@q.io> "#)),
            vec![mb(Some("Doe, Jane"), "jane@x.com"), mb(None, "bob@y.com"), mb(None, "c@z.com"), mb(Some("Al"), "al@q.io")]
        );
        assert_eq!(parse_address_list(None), vec![]);
        assert_eq!(parse_address_list(Some("<nobody>")), vec![]);
    }

    #[test]
    fn labels_and_categories() {
        let l = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(labels_to_state(&l(&["INBOX", "DRAFT"])).folder, Folder::Drafts);
        assert_eq!(labels_to_state(&l(&["INBOX", "SPAM"])).folder, Folder::Spam);
        assert_eq!(labels_to_state(&l(&["TRASH", "INBOX"])).folder, Folder::Trash);
        assert_eq!(labels_to_state(&l(&["SENT", "INBOX"])).folder, Folder::Inbox);
        assert_eq!(labels_to_state(&l(&["SENT"])).folder, Folder::Sent);
        let s = labels_to_state(&l(&["STARRED", "IMPORTANT"]));
        assert_eq!((s.folder, s.seen, s.flagged, s.important), (Folder::Archive, true, true, true));
        assert_eq!(category_of(&l(&["CATEGORY_PROMOTIONS"]), false), Category::Notifications);
        assert_eq!(category_of(&l(&["CATEGORY_PERSONAL", "CATEGORY_UPDATES"]), false), Category::People);
        assert_eq!(category_of(&l(&["CATEGORY_UPDATES"]), true), Category::Invites);
        assert_eq!(category_of(&[], false), Category::People);
    }

    #[test]
    fn snippet_entities_decode_in_order() {
        assert_eq!(decode_snippet("a &amp;lt; b &#39;c&#39; &quot;d&quot;&nbsp;e"), "a < b 'c' \"d\" e");
    }

    #[test]
    fn references_keep_only_message_ids() {
        let mut m = message(json!({ "mimeType": "text/plain" }));
        m.payload.as_mut().unwrap().headers.as_mut().unwrap().push(Header {
            name: Some("References".into()),
            value: Some("<a@x>  junk\n <b@y>".into()),
        });
        assert_eq!(parse_gmail_message(&m, BodyState::Full).references, vec!["<a@x>", "<b@y>"]);
    }

    #[test]
    fn decodes_padded_and_standard_base64() {
        assert_eq!(decode_part_data("aGk_"), String::from_utf8_lossy(&[0x68, 0x69, 0x3f]));
        assert_eq!(decode_part_data("aGVsbG8="), "hello");
        assert_eq!(decode_part_data("aGVs\nbG8"), "hello");
    }

    fn hdrs(pairs: &[(&str, &str)]) -> serde_json::Value {
        json!(pairs.iter().map(|(n, v)| json!({ "name": n, "value": v })).collect::<Vec<_>>())
    }

    /// mixed[ related[ alternative[plain, html], logo ], pdf, unreferenced image, notes.txt (data inline), calendar alt ]
    fn newsletter_with_files() -> serde_json::Value {
        json!({
            "partId": "", "mimeType": "multipart/mixed",
            "parts": [
                { "partId": "0", "mimeType": "multipart/related", "parts": [
                    { "partId": "0.0", "mimeType": "multipart/alternative", "parts": [
                        { "partId": "0.0.0", "mimeType": "text/plain", "body": { "data": b64("Plain version of the newsletter."), "size": 31 } },
                        { "partId": "0.0.1", "mimeType": "text/html", "body": { "data": b64(r#"<p><img src="cid:logo@news"> Hello</p>"#) } }
                    ]},
                    { "partId": "0.1", "mimeType": "image/png", "filename": "logo.png",
                      "headers": hdrs(&[("Content-ID", "<logo@news>"), ("Content-Disposition", "inline; filename=logo.png")]),
                      "body": { "attachmentId": "ATT-logo", "size": 1234 } }
                ]},
                { "partId": "1", "mimeType": "application/pdf", "filename": "Q3 plan.pdf",
                  "headers": hdrs(&[("Content-Disposition", "attachment; filename=\"Q3 plan.pdf\"")]),
                  "body": { "attachmentId": "ATT-pdf", "size": 48200 } },
                { "partId": "2", "mimeType": "image/jpeg", "filename": "",
                  "headers": hdrs(&[("Content-ID", "<unused@news>")]),
                  "body": { "attachmentId": "ATT-jpg", "size": 900 } },
                { "partId": "3", "mimeType": "text/plain", "filename": "notes.txt",
                  "headers": hdrs(&[("Content-Disposition", "attachment; filename=notes.txt")]),
                  "body": { "data": b64("attached notes") } },
                { "partId": "4", "mimeType": "text/calendar", "body": { "data": b64("BEGIN:VCALENDAR") } },
                { "partId": "5", "mimeType": "application/octet-stream", "body": { "size": 0 } }
            ]
        })
    }

    #[test]
    fn records_every_file_and_inline_image_of_a_full_fetch() {
        let p = parse_gmail_message(&message(newsletter_with_files()), BodyState::Full);
        assert_eq!(p.body_text, "Plain version of the newsletter.", "a named text part is a file, not the body");
        let atts = p.attachments.expect("full fetches record attachments");
        let summary: Vec<(&str, &str, &str, u64, bool)> =
            atts.iter().map(|a| (a.part_id.as_str(), a.filename.as_str(), a.mime_type.as_str(), a.size, a.inline)).collect();
        assert_eq!(
            summary,
            vec![
                ("0.1", "logo.png", "image/png", 1234, true),
                ("1", "Q3 plan.pdf", "application/pdf", 48200, false),
                ("2", "", "image/jpeg", 900, false),
                ("3", "notes.txt", "text/plain", 14, false),
            ]
        );
        assert_eq!(atts.iter().map(|a| a.idx).collect::<Vec<_>>(), vec![0, 1, 2, 3]);
        assert_eq!(atts[0].content_id.as_deref(), Some("logo@news"));
        assert_eq!(atts[0].disposition.as_deref(), Some("inline"));
        assert_eq!(atts[0].fetch_id.as_deref(), Some("ATT-logo"));
        assert_eq!(atts[1].disposition.as_deref(), Some("attachment"));
        // A Content-ID the HTML never references is a file to offer
        assert_eq!(atts[2].content_id.as_deref(), Some("unused@news"));
        assert_eq!(atts[2].display_name(), "image.jpg");
        // Small parts come with their data and no attachment id
        assert_eq!(atts[3].fetch_id, None);
    }

    #[test]
    fn the_structure_alone_guesses_which_parts_are_inline() {
        let p: MessagePart = serde_json::from_value(newsletter_with_files()).unwrap();
        let atts = extract_attachments(Some(&p));
        // Without the HTML: a Content-ID in a multipart/related is inline,
        // one elsewhere without an inline disposition is a file
        assert_eq!(atts.iter().map(|a| a.inline).collect::<Vec<_>>(), vec![true, false, false, false]);
    }

    #[test]
    fn metadata_fetches_leave_attachments_unknown() {
        let p = parse_gmail_message(&message(newsletter_with_files()), BodyState::Missing);
        assert_eq!(p.attachments, None);
        let plain = parse_gmail_message(&message(part("text/plain", "just text")), BodyState::Full);
        assert_eq!(plain.attachments, Some(vec![]));
    }

    #[test]
    fn an_attachment_only_message_is_its_own_part() {
        let m = message(json!({ "partId": "", "mimeType": "application/pdf", "filename": "scan.pdf", "body": { "attachmentId": "A1", "size": 5 } }));
        let p = parse_gmail_message(&m, BodyState::Full);
        assert_eq!(p.body_text, "");
        let atts = p.attachments.unwrap();
        assert_eq!(atts.len(), 1);
        assert_eq!((atts[0].part_id.as_str(), atts[0].filename.as_str(), atts[0].inline), ("", "scan.pdf", false));
    }

    #[test]
    fn an_attached_message_is_one_attachment() {
        let m = message(json!({ "mimeType": "multipart/mixed", "parts": [
            part("text/plain", "Forwarding this."),
            { "partId": "1", "mimeType": "message/rfc822", "filename": "", "body": { "attachmentId": "M1", "size": 2000 }, "parts": [
                part("text/plain", "the inner message"),
                { "partId": "1.1", "mimeType": "image/png", "filename": "inner.png", "body": { "attachmentId": "I1", "size": 10 } }
            ]}
        ]}));
        let p = parse_gmail_message(&m, BodyState::Full);
        let atts = p.attachments.unwrap();
        assert_eq!(atts.len(), 1);
        assert_eq!((atts[0].mime_type.as_str(), atts[0].display_name().as_str()), ("message/rfc822", "message.eml"));
        assert_eq!(p.body_text, "Forwarding this.");
    }

    #[test]
    fn finds_parts_by_id() {
        let p: MessagePart = serde_json::from_value(newsletter_with_files()).unwrap();
        assert_eq!(find_part(&p, "0.1").and_then(|x| x.filename.as_deref()), Some("logo.png"));
        assert_eq!(find_part(&p, "").and_then(|x| x.mime_type.as_deref()), Some("multipart/mixed"));
        assert!(find_part(&p, "9").is_none());
    }

    #[test]
    fn the_fields_mask_keeps_structure_and_drops_data() {
        assert_eq!(
            attachment_fields(1),
            "id,payload(partId,mimeType,filename,headers(name,value),body(size,attachmentId),parts(partId,mimeType,filename,headers(name,value),body(size,attachmentId)))"
        );
        let full = attachment_fields(PART_DEPTH);
        assert_eq!(full.matches("parts(").count(), PART_DEPTH);
        assert!(!full.contains("data"));
        assert_eq!(full.matches('(').count(), full.matches(')').count());
    }

    #[test]
    fn decodes_attachment_bytes_exactly() {
        let bytes: Vec<u8> = (0..=255).collect();
        assert_eq!(decode_part_bytes(&b64url(&bytes)), bytes);
        assert_eq!(decode_part_bytes(&base64::engine::general_purpose::STANDARD.encode(&bytes)), bytes);
    }

    #[test]
    fn error_messages_come_from_google_json() {
        assert_eq!(error_message(r#"{"error":{"code":404,"message":"Requested entity was not found."}}"#, 404), "Requested entity was not found.");
        assert_eq!(error_message("", 502), "Request failed with status code 502");
    }

    /// `call`'s rules before kiln-net, verbatim: what to do after a try
    /// that got `status` (0: transport error) with `retries` retries so far
    #[derive(Debug, PartialEq)]
    enum Old {
        Done,
        Refresh,
        Sleep(Duration),
        Fail,
    }

    fn old_call_step(status: u16, retries: u32, refreshed: bool) -> Old {
        const RETRIABLE: [u16; 4] = [429, 500, 502, 503];
        if status == 0 {
            return Old::Fail;
        }
        if (200..300).contains(&status) {
            return Old::Done;
        }
        if status == 401 && !refreshed {
            return Old::Refresh;
        }
        if RETRIABLE.contains(&status) && retries < 3 {
            return Old::Sleep(Duration::from_millis(1000 * 2u64.pow(retries)));
        }
        Old::Fail
    }

    #[test]
    fn retry_policy_is_the_old_call_loop_everywhere() {
        use kiln_net::retry::{Outcome, Step};
        let policy = retry_policy();
        for retries in 0..=6 {
            for refreshed in [false, true] {
                for status in 0..=1000u16 {
                    // Retry-After never changes anything (flint#3)
                    for retry_after in [None, Some(Duration::ZERO), Some(Duration::from_secs(120))] {
                        let outcome = if status == 0 { Outcome::Transport } else { Outcome::Status(status) };
                        let new = match policy.step(retries + 1, refreshed, outcome, retry_after) {
                            Step::Done => Old::Done,
                            Step::Reauth => Old::Refresh,
                            Step::Retry(d) => Old::Sleep(d),
                            Step::NotFound | Step::RateLimited(_) | Step::Fail => Old::Fail,
                        };
                        assert_eq!(new, old_call_step(status, retries, refreshed), "{status} {retries} {refreshed}");
                    }
                }
            }
        }
    }
}
