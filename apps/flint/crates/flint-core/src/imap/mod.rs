//! IMAP/SMTP accounts (iCloud Mail first) behind the same [`GmailApi`]
//! trait the sync engine and outbox already drive.
//!
//! Why the Gmail trait and not a new provider-neutral one: everything above
//! the trait (resumable backfill, body fill, on-open fetch, the delta loop,
//! the outbox with its lanes, undo window and crash recovery, the store and
//! the UI) talks in Gmail's terms: a stable message id, a thread id, labels
//! (INBOX, UNREAD, STARRED, TRASH, SPAM, DRAFT, SENT) and a history cursor.
//! Each of those has a faithful IMAP rendering, so this client translates
//! at the edge and the rest of Flint runs unchanged for both providers:
//!
//! - **Message id**: a hash of the Message-ID ([`parse`]), stable across
//!   moves. A location map in SQLite (`imap_uids`, see `db/imap.rs`) records
//!   every (mailbox, UID) copy of each id. The same Message-ID in two
//!   mailboxes (mail to yourself) is one message, as in Gmail.
//! - **Labels**: a copy's mailbox role (SPECIAL-USE, else iCloud's names;
//!   [`mailboxes`]) plus `\Seen`/`\Flagged`. Label changes become UID MOVEs
//!   between mailboxes (COPY + `\Deleted` + EXPUNGE without MOVE) and flag
//!   STOREs.
//! - **History**: each delta rescans the mailboxes (STATUS with CONDSTORE's
//!   HIGHESTMODSEQ skips unchanged ones; otherwise UIDs and flags are
//!   compared) and diffs the map against the store ([`delta`]). The cursor is
//!   only a timestamp; the diff needs no commit protocol because it is
//!   recomputed from both sides every time.
//! - **Sending** goes out over SMTP ([`smtp`]), then the copy is filed in
//!   Sent (iCloud may file it itself: looked for briefly before appending).
//!   **Drafts** are APPENDed to Drafts with `\Draft`, replacing the previous
//!   version.
//!
//! Backfill pages through the map (filled by the first scan, which also
//! anchors deltas) and fetches headers in batches; body fill fetches whole
//! messages in batches, and large ones (attachments) part by part from
//! BODYSTRUCTURE so attachments are never downloaded. The app-specific
//! password is sealed like a refresh token and never logged.

pub mod config;
pub mod conn;
pub mod delta;
pub mod mailboxes;
pub mod parse;
pub mod smtp;

pub use config::{looks_like_app_password, normalize_app_password, ImapConfig, Security};

use crate::attachments::{guess_inline, mark_inline};
use crate::db::{Db, ImapCopy, ImapMailboxRow, ImapScanResult, ParsedMessage};
use crate::google::gmail::{
    DraftRef, GResult, GmailApi, GmailError, HistoryPage, IdPage, ListOpts, Profile, SentRef,
};
use crate::search::{self, SearchQuery};
use crate::storage::html_to_text::best_plain_text;
use crate::types::{AccountId, Attachment, MsgIdHeader, RemoteId};
use async_imap::imap_proto::{BodyContentCommon, BodyContentSinglePart, BodyStructure, ContentEncoding, SectionPath};
use async_imap::types::{Fetch, Flag};
use async_trait::async_trait;
use conn::{Conn, Lease, Pool};
use mailboxes::{flag, labels_for, Role};
use parse::{Bodies, Envelope, HeaderInfo};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const POOL_SIZE: usize = 3;
const DEFAULT_PAGE: usize = 100;
/// UIDs per FETCH/STORE command (keeps command lines short)
const UID_CHUNK: usize = 500;
/// Messages whose headers come back in one metadata FETCH
const META_CHUNK: usize = 100;
/// Messages up to this size are fetched whole; larger ones part by part
const RAW_LIMIT: u32 = 1_000_000;
/// Bytes of whole messages asked for in one FETCH
const RAW_BATCH_BYTES: u64 = 8_000_000;
const KEY_QUERY: &str = "(UID FLAGS INTERNALDATE RFC822.SIZE BODY.PEEK[HEADER.FIELDS (MESSAGE-ID DATE FROM SUBJECT)])";
/// Prefetched records kept for the get_message calls that follow
const CACHE_MAX: usize = 4000;

/// Tests: behave as if the server lacked MOVE (COPY + \Deleted + EXPUNGE)
pub(crate) static NO_MOVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

use kiln_core::time::now_ms;

fn db_err(e: anyhow::Error) -> GmailError {
    GmailError::new(500, format!("local store: {e:#}"))
}

/// "1:5,7,9:10" from UIDs (any order, duplicates fine)
pub fn uid_set(uids: &[u32]) -> String {
    let mut v = uids.to_vec();
    v.sort_unstable();
    v.dedup();
    let mut out = String::new();
    let mut i = 0;
    while i < v.len() {
        let start = v[i];
        let mut end = start;
        while i + 1 < v.len() && v[i + 1] == end + 1 {
            i += 1;
            end = v[i];
        }
        if !out.is_empty() {
            out.push(',');
        }
        if start == end {
            out.push_str(&start.to_string());
        } else {
            out.push_str(&format!("{start}:{end}"));
        }
        i += 1;
    }
    out
}

/// An IMAP quoted string
fn quote(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

fn flags_of(f: &Fetch) -> u8 {
    let mut bits = 0;
    for fl in f.flags() {
        bits |= match fl {
            Flag::Seen => flag::SEEN,
            Flag::Flagged => flag::FLAGGED,
            Flag::Answered => flag::ANSWERED,
            Flag::Draft => flag::DRAFT,
            Flag::Deleted => flag::DELETED,
            _ => 0,
        };
    }
    bits
}

/// A text part chosen from BODYSTRUCTURE
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartSpec {
    pub path: Vec<u32>,
    pub mime: String,
    pub charset: Option<String>,
    pub encoding: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PartPlan {
    pub text: Option<PartSpec>,
    pub html: Option<PartSpec>,
    pub has_calendar: bool,
}

fn param<'a>(params: &'a async_imap::imap_proto::BodyParams<'_>, name: &str) -> Option<&'a str> {
    params.as_ref()?.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_ref())
}

fn encoding_name(e: &ContentEncoding<'_>) -> String {
    match e {
        ContentEncoding::SevenBit => "7bit".into(),
        ContentEncoding::EightBit => "8bit".into(),
        ContentEncoding::Binary => "binary".into(),
        ContentEncoding::Base64 => "base64".into(),
        ContentEncoding::QuotedPrintable => "quoted-printable".into(),
        ContentEncoding::Other(o) => o.to_lowercase(),
    }
}

fn params_of<'a>(params: &'a async_imap::imap_proto::BodyParams<'_>) -> Vec<(&'a str, &'a str)> {
    params.iter().flatten().map(|(k, v)| (k.as_ref(), v.as_ref())).collect()
}

/// A part's file name, decoded from its BODYSTRUCTURE parameters
fn structure_filename(common: &BodyContentCommon<'_>) -> String {
    let ctype = format!("{}/{}", common.ty.ty, common.ty.subtype);
    let ctype_params = params_of(&common.ty.params);
    let disp_params = common.disposition.as_ref().map(|d| params_of(&d.params)).unwrap_or_default();
    let disposition = common.disposition.as_ref().map(|d| (d.ty.as_ref(), disp_params.as_slice()));
    parse::decode_filename(&ctype, &ctype_params, disposition)
}

/// Every part that is not the text or HTML body, from BODYSTRUCTURE: files,
/// inline images, attached messages (one attachment each; their own parts
/// are not walked). `part_id` is the IMAP section to fetch it by. Which are
/// inline is guessed (a Content-ID in a multipart/related, or marked inline)
/// until the HTML settles it.
pub fn attachments_from_structure(bs: &BodyStructure<'_>) -> Vec<Attachment> {
    fn leaf(common: &BodyContentCommon<'_>, other: &BodyContentSinglePart<'_>, path: &[u32], in_related: bool, message: bool, out: &mut Vec<Attachment>) {
        let mime = format!("{}/{}", common.ty.ty.to_lowercase(), common.ty.subtype.to_lowercase());
        let disposition = common.disposition.as_ref().map(|d| d.ty.to_lowercase()).filter(|d| !d.is_empty());
        let filename = structure_filename(common);
        let is_file = parse::is_file_part(disposition.as_deref(), Some(&filename));
        if !message && matches!(mime.as_str(), "text/plain" | "text/html" | "text/calendar") && !is_file {
            return;
        }
        let encoding = encoding_name(&other.transfer_encoding);
        let octets = u64::from(other.octets);
        if !message && filename.is_empty() && octets == 0 {
            return;
        }
        // BODYSTRUCTURE counts encoded octets: base64 is 57 bytes per 78-octet line
        let size = if encoding == "base64" { octets * 57 / 78 } else { octets };
        let content_id = other
            .id
            .as_deref()
            .map(|c| c.trim().trim_start_matches('<').trim_end_matches('>').trim().to_string())
            .filter(|c| !c.is_empty());
        out.push(Attachment {
            idx: out.len() as u32,
            part_id: if path.is_empty() { "1".into() } else { path_str(path) },
            filename,
            mime_type: mime,
            size,
            inline: guess_inline(content_id.as_deref(), disposition.as_deref(), in_related),
            content_id,
            disposition,
            fetch_id: None,
            encoding: Some(encoding),
        });
    }
    fn walk(bs: &BodyStructure<'_>, path: Vec<u32>, in_related: bool, out: &mut Vec<Attachment>) {
        match bs {
            BodyStructure::Multipart { common, bodies, .. } => {
                let related = common.ty.subtype.eq_ignore_ascii_case("related");
                for (i, b) in bodies.iter().enumerate() {
                    let mut p = path.clone();
                    p.push(i as u32 + 1);
                    walk(b, p, related, out);
                }
            }
            BodyStructure::Text { common, other, .. } | BodyStructure::Basic { common, other, .. } => {
                leaf(common, other, &path, in_related, false, out)
            }
            BodyStructure::Message { common, other, .. } => leaf(common, other, &path, in_related, true, out),
        }
    }
    let mut out = Vec::new();
    walk(bs, Vec::new(), false, &mut out);
    out
}

/// Which parts hold the text and HTML bodies (first non-attachment of each,
/// depth first, not descending into attached messages), and whether any
/// part is a calendar
pub fn plan_parts(bs: &BodyStructure<'_>) -> PartPlan {
    fn walk(bs: &BodyStructure<'_>, path: Vec<u32>, plan: &mut PartPlan) {
        match bs {
            BodyStructure::Multipart { bodies, .. } => {
                for (i, b) in bodies.iter().enumerate() {
                    let mut p = path.clone();
                    p.push(i as u32 + 1);
                    walk(b, p, plan);
                }
            }
            BodyStructure::Text { common, other, .. } | BodyStructure::Basic { common, other, .. } => {
                let ty = common.ty.ty.to_lowercase();
                let sub = common.ty.subtype.to_lowercase();
                let filename = common
                    .disposition
                    .as_ref()
                    .and_then(|d| param(&d.params, "filename"))
                    .or_else(|| param(&common.ty.params, "name"));
                if parse::is_calendar(&ty, &sub, filename) {
                    plan.has_calendar = true;
                }
                let disposition = common.disposition.as_ref().map(|d| d.ty.to_lowercase());
                if ty != "text" || parse::is_file_part(disposition.as_deref(), filename) {
                    return;
                }
                let spec = || PartSpec {
                    path: if path.is_empty() { vec![1] } else { path.clone() },
                    mime: format!("{ty}/{sub}"),
                    charset: param(&common.ty.params, "charset").map(str::to_string),
                    encoding: encoding_name(&other.transfer_encoding),
                };
                if sub == "plain" && plan.text.is_none() {
                    plan.text = Some(spec());
                } else if sub == "html" && plan.html.is_none() {
                    plan.html = Some(spec());
                }
            }
            BodyStructure::Message { .. } => {}
        }
    }
    let mut plan = PartPlan::default();
    walk(bs, Vec::new(), &mut plan);
    plan
}

fn path_str(p: &[u32]) -> String {
    p.iter().map(u32::to_string).collect::<Vec<_>>().join(".")
}

pub struct ImapClient {
    db: Arc<Db>,
    account_id: AccountId,
    cfg: ImapConfig,
    password: String,
    pool: Pool,
    /// Serializes everything that rewrites the location map (scans, moves,
    /// appends), so a scan can't put back a copy a move just took away
    map_lock: tokio::sync::Mutex<()>,
    /// (key, full) → record fetched ahead by `prefetch`
    cache: Mutex<HashMap<(String, bool), ParsedMessage>>,
    /// The last search and what it found, newest first, for its later pages
    found: Mutex<Option<(SearchQuery, Vec<String>)>>,
    /// How long to look for a copy the server may have filed in Sent itself
    sent_wait: Duration,
}

impl ImapClient {
    pub fn new(db: Arc<Db>, account_id: &AccountId, cfg: ImapConfig, password: String) -> ImapClient {
        ImapClient {
            db,
            account_id: account_id.clone(),
            cfg,
            password,
            pool: Pool::new(POOL_SIZE),
            map_lock: tokio::sync::Mutex::new(()),
            cache: Mutex::default(),
            found: Mutex::default(),
            sent_wait: Duration::from_secs(4),
        }
    }

    pub fn config(&self) -> &ImapConfig {
        &self.cfg
    }

    /// Log in to IMAP (trying each LOGIN name the provider may expect) and
    /// SMTP; returns the config with the working IMAP username
    pub async fn probe(mut cfg: ImapConfig, password: &str) -> GResult<ImapConfig> {
        let mut last: Option<GmailError> = None;
        let mut ok = false;
        for name in cfg.login_candidates() {
            match conn::connect(&cfg, &name, password).await {
                Ok(mut c) => {
                    let _ = conn::timed(c.s.logout()).await;
                    cfg.imap_username = name;
                    ok = true;
                    break;
                }
                Err(e) if e.status == 401 => last = Some(e),
                Err(e) => return Err(e),
            }
        }
        if !ok {
            return Err(last.unwrap_or_else(|| GmailError::new(401, "IMAP login refused")));
        }
        smtp::check_login(&cfg, password).await?;
        Ok(cfg)
    }

    async fn lease(&self) -> GResult<Lease> {
        self.pool.get(&self.cfg, &self.password).await
    }

    fn token() -> String {
        format!("imap:{}", now_ms())
    }

    fn roles(&self) -> GResult<HashMap<String, Role>> {
        Ok(self.db.imap_mailboxes(&self.account_id).map_err(db_err)?.into_iter().map(|m| (m.name, m.role)).collect())
    }

    fn copies(&self, key: &str) -> GResult<Vec<ImapCopy>> {
        self.db.imap_copies(&self.account_id, key).map_err(db_err)
    }

    fn labels_of(&self, key: &str, roles: &HashMap<String, Role>) -> GResult<Vec<String>> {
        let copies: Vec<(Role, u8)> =
            self.copies(key)?.iter().map(|c| (roles.get(&c.mailbox).copied().unwrap_or(Role::Other), c.flags)).collect();
        Ok(labels_for(&copies))
    }

    /// The conversation: a known parent's thread when the message names only
    /// its direct parent (In-Reply-To without References), else from headers
    fn thread_id(&self, info: &HeaderInfo) -> String {
        if info.references.is_empty() {
            if let Some(parent) = &info.in_reply_to {
                if let Ok(Some(t)) = self.db.thread_of_hdr(&self.account_id, &MsgIdHeader::from(parent)) {
                    return t.to_string();
                }
            }
        }
        info.thread_id()
    }

    // ---------- scanning ----------

    /// First contact: list and scan every mailbox; what it finds is backfill's
    async fn ensure_anchored(&self, c: &mut Conn) -> GResult<bool> {
        if !self.db.imap_mailboxes(&self.account_id).map_err(db_err)?.is_empty() {
            return Ok(false);
        }
        log::info!("[imap] first scan of {}", self.account_id);
        self.scan_all(c, true).await?;
        Ok(true)
    }

    async fn scan_all(&self, c: &mut Conn, initial: bool) -> GResult<()> {
        let listed = c.list().await?;
        // A listing without INBOX is a server hiccup, not an empty account:
        // acting on it would forget (and then re-download) every message
        if !listed.iter().any(|m| m.name.eq_ignore_ascii_case("INBOX")) {
            return Err(GmailError::new(503, "IMAP server listed no INBOX"));
        }
        let assigned = mailboxes::assign_roles(&listed);
        let stored = self.db.imap_mailboxes(&self.account_id).map_err(db_err)?;
        for s in &stored {
            if !assigned.iter().any(|(n, _)| *n == s.name) {
                log::info!("[imap] mailbox {:?} is gone", s.name);
                self.db.drop_imap_mailbox(&self.account_id, &s.name).map_err(db_err)?;
            }
        }
        for (name, role) in assigned {
            let mut row = stored.iter().find(|s| s.name == name).cloned().unwrap_or(ImapMailboxRow {
                name: name.clone(),
                role,
                uidvalidity: 0,
                uidnext: 0,
                modseq: 0,
            });
            row.role = role;
            self.scan_mailbox(c, row, initial).await?;
        }
        Ok(())
    }

    async fn scan_mailbox(&self, c: &mut Conn, mut row: ImapMailboxRow, initial: bool) -> GResult<()> {
        let st = c.status(&row.name).await?;
        let validity = st.uid_validity.unwrap_or(0);
        let uidnext = st.uid_next.unwrap_or(0);
        let modseq = st.highest_modseq.unwrap_or(0);
        let reset = validity != row.uidvalidity;
        let known: HashMap<u32, (String, u8)> = if reset {
            HashMap::new()
        } else {
            self.db
                .imap_uids_in(&self.account_id, &row.name)
                .map_err(db_err)?
                .into_iter()
                .map(|(u, k, f)| (u, (k, f)))
                .collect()
        };
        let unchanged = !reset
            && c.caps.condstore
            && modseq != 0
            && modseq == row.modseq
            && uidnext == row.uidnext
            && st.exists as usize == known.len();
        if unchanged {
            return Ok(());
        }
        if reset && row.uidvalidity != 0 {
            log::warn!("[imap] UIDVALIDITY of {:?} changed; rescanning it", row.name);
        }
        let mut scan = ImapScanResult { reset, ..Default::default() };
        if st.exists == 0 {
            scan.removed = known.keys().copied().collect();
        } else {
            c.select(&row.name).await?;
            let server: Vec<(u32, u8)> =
                c.uid_fetch("1:*", "(UID FLAGS)").await?.iter().filter_map(|f| Some((f.uid?, flags_of(f)))).collect();
            let on_server: HashSet<u32> = server.iter().map(|(u, _)| *u).collect();
            let mut fresh = Vec::new();
            for (uid, flags) in &server {
                match known.get(uid) {
                    Some((_, old)) if old != flags => scan.flags.push((*uid, *flags)),
                    Some(_) => {}
                    None => fresh.push(*uid),
                }
            }
            scan.removed = known.keys().filter(|u| !on_server.contains(u)).copied().collect();
            scan.added = self.fetch_keys(c, &row.name, &fresh, |_| initial).await?;
        }
        if !scan.added.is_empty() || !scan.removed.is_empty() || !scan.flags.is_empty() {
            log::debug!(
                "[imap] {:?}: +{} -{} ~{}",
                row.name,
                scan.added.len(),
                scan.removed.len(),
                scan.flags.len()
            );
        }
        row.uidvalidity = validity;
        row.uidnext = uidnext;
        row.modseq = modseq;
        self.db.apply_imap_scan(&self.account_id, &row, &scan).map_err(db_err)
    }

    /// Keys (and flags, dates, sizes) of these UIDs in the selected mailbox
    async fn fetch_keys(
        &self,
        c: &mut Conn,
        mailbox: &str,
        uids: &[u32],
        announced: impl Fn(&str) -> bool,
    ) -> GResult<Vec<ImapCopy>> {
        let mut out = Vec::new();
        for chunk in uids.chunks(UID_CHUNK) {
            for f in c.uid_fetch(&uid_set(chunk), KEY_QUERY).await? {
                let Some(uid) = f.uid else { continue };
                let info = parse::parse_header_block(f.header().unwrap_or_default());
                let key = info.key();
                out.push(ImapCopy {
                    mailbox: mailbox.to_string(),
                    uid,
                    announced: announced(&key),
                    key,
                    flags: flags_of(&f),
                    date: f.internal_date().map(|d| d.timestamp_millis()).or(info.date_ms).unwrap_or(0),
                    size: f.size.unwrap_or(0),
                });
            }
        }
        Ok(out)
    }

    /// Pick up the messages that landed in `mailbox` at or after `from_uid`
    /// (our own MOVE/COPY/APPEND). Keys in `ours` count as announced; anything
    /// else that arrived meanwhile is left for the next delta to report.
    async fn absorb(&self, c: &mut Conn, mailbox: &str, from_uid: u32, ours: &HashSet<String>) -> GResult<Vec<ImapCopy>> {
        c.select(mailbox).await?;
        let from = from_uid.max(1);
        // "n:*" with n past the last UID still returns the last message
        let uids: Vec<u32> =
            c.uid_fetch(&format!("{from}:*"), "(UID)").await?.iter().filter_map(|f| f.uid).filter(|u| *u >= from).collect();
        let copies = self.fetch_keys(c, mailbox, &uids, |k| ours.contains(k)).await?;
        self.db.insert_imap_copies(&self.account_id, &copies).map_err(db_err)?;
        Ok(copies)
    }

    /// The mailbox for a role, created (with iCloud's name) when missing
    async fn mailbox_for(&self, c: &mut Conn, role: Role) -> GResult<String> {
        let rows = self.db.imap_mailboxes(&self.account_id).map_err(db_err)?;
        if let Some(m) = rows.iter().find(|m| m.role == role) {
            return Ok(m.name.clone());
        }
        let name = role.default_name().to_string();
        log::info!("[imap] creating mailbox {name:?}");
        if let Err(e) = c.create(&name).await {
            // Created meanwhile by someone else is fine
            log::warn!("[imap] CREATE {name:?}: {e}");
        }
        let st = c.status(&name).await?;
        self.db
            .put_imap_mailbox(
                &self.account_id,
                &ImapMailboxRow { name: name.clone(), role, uidvalidity: st.uid_validity.unwrap_or(0), uidnext: 0, modseq: 0 },
            )
            .map_err(db_err)?;
        Ok(name)
    }

    async fn uidnext(&self, c: &mut Conn, mailbox: &str) -> GResult<u32> {
        Ok(c.status(mailbox).await?.uid_next.unwrap_or(1))
    }

    /// Move copies into the mailbox for `role` and record where they went
    async fn move_copies(&self, c: &mut Conn, copies: &[ImapCopy], role: Role) -> GResult<()> {
        if copies.is_empty() {
            return Ok(());
        }
        if cfg!(test) && NO_MOVE.load(std::sync::atomic::Ordering::Relaxed) {
            c.caps.moves = false;
        }
        let dest = self.mailbox_for(c, role).await?;
        let before = self.uidnext(c, &dest).await?;
        let mut by_box: BTreeMap<&str, Vec<u32>> = BTreeMap::new();
        for x in copies.iter().filter(|x| x.mailbox != dest) {
            by_box.entry(x.mailbox.as_str()).or_default().push(x.uid);
        }
        if by_box.is_empty() {
            return Ok(());
        }
        for (src, uids) in &by_box {
            c.select(src).await?;
            for chunk in uids.chunks(UID_CHUNK) {
                c.uid_move(&uid_set(chunk), &dest).await?;
            }
            self.db.remove_imap_copies(&self.account_id, src, uids).map_err(db_err)?;
        }
        let ours: HashSet<String> = copies.iter().map(|x| x.key.clone()).collect();
        self.absorb(c, &dest, before, &ours).await?;
        Ok(())
    }

    /// Copy (not move) into the mailbox for `role`: a sent-only message put back in the inbox
    async fn copy_into(&self, c: &mut Conn, copies: &[ImapCopy], role: Role) -> GResult<()> {
        if copies.is_empty() {
            return Ok(());
        }
        let dest = self.mailbox_for(c, role).await?;
        let before = self.uidnext(c, &dest).await?;
        let mut by_box: BTreeMap<&str, Vec<u32>> = BTreeMap::new();
        for x in copies {
            by_box.entry(x.mailbox.as_str()).or_default().push(x.uid);
        }
        for (src, uids) in &by_box {
            c.select(src).await?;
            conn::timed(c.s.uid_copy(uid_set(uids), &dest)).await?;
            c.drain();
        }
        let ours: HashSet<String> = copies.iter().map(|x| x.key.clone()).collect();
        self.absorb(c, &dest, before, &ours).await?;
        Ok(())
    }

    /// +FLAGS / -FLAGS on every copy, mirrored into the map
    async fn store_flags(&self, c: &mut Conn, copies: &[ImapCopy], add: bool, bits: u8) -> GResult<()> {
        let names: Vec<&str> = [
            (flag::SEEN, "\\Seen"),
            (flag::FLAGGED, "\\Flagged"),
            (flag::ANSWERED, "\\Answered"),
        ]
        .iter()
        .filter(|(b, _)| bits & b != 0)
        .map(|(_, n)| *n)
        .collect();
        if copies.is_empty() || names.is_empty() {
            return Ok(());
        }
        let query = format!("{}FLAGS.SILENT ({})", if add { "+" } else { "-" }, names.join(" "));
        let mut by_box: BTreeMap<&str, Vec<&ImapCopy>> = BTreeMap::new();
        for x in copies {
            by_box.entry(x.mailbox.as_str()).or_default().push(x);
        }
        for (mailbox, xs) in by_box {
            c.select(mailbox).await?;
            let uids: Vec<u32> = xs.iter().map(|x| x.uid).collect();
            for chunk in uids.chunks(UID_CHUNK) {
                c.uid_store(&uid_set(chunk), &query).await?;
            }
            let updated: Vec<(u32, u8)> =
                xs.iter().map(|x| (x.uid, if add { x.flags | bits } else { x.flags & !bits })).collect();
            self.db.set_imap_flags(&self.account_id, mailbox, &updated).map_err(db_err)?;
        }
        Ok(())
    }

    /// Delete copies outright (old draft versions)
    async fn expunge_copies(&self, c: &mut Conn, copies: &[ImapCopy]) -> GResult<()> {
        let mut by_box: BTreeMap<&str, Vec<u32>> = BTreeMap::new();
        for x in copies {
            by_box.entry(x.mailbox.as_str()).or_default().push(x.uid);
        }
        for (mailbox, uids) in by_box {
            c.select(mailbox).await?;
            c.delete_uids(&uid_set(&uids)).await?;
            self.db.remove_imap_copies(&self.account_id, mailbox, &uids).map_err(db_err)?;
        }
        Ok(())
    }

    /// APPEND a message and record its copy
    async fn append_to(&self, c: &mut Conn, role: Role, flags: &str, raw: &[u8], key: &str) -> GResult<()> {
        let mailbox = self.mailbox_for(c, role).await?;
        let before = self.uidnext(c, &mailbox).await?;
        c.append(&mailbox, flags, raw).await?;
        self.absorb(c, &mailbox, before, &HashSet::from([key.to_string()])).await?;
        Ok(())
    }

    /// Look for a message by Message-ID in one mailbox on the server; records it when found
    async fn search_hdr(&self, c: &mut Conn, mailbox: &str, hdr: &str, key: &str) -> GResult<bool> {
        c.select(mailbox).await?;
        let uids = c.uid_search(&format!("HEADER Message-ID {}", quote(hdr))).await?;
        if uids.is_empty() {
            return Ok(false);
        }
        let copies = self.fetch_keys(c, mailbox, &uids, |_| true).await?;
        let found = copies.iter().any(|x| x.key == key);
        let ours: Vec<ImapCopy> = copies.into_iter().filter(|x| x.key == key).collect();
        self.db.insert_imap_copies(&self.account_id, &ours).map_err(db_err)?;
        Ok(found)
    }

    /// Everything a search finds, in every mailbox it could be in, newest
    /// first. A message the location map doesn't have yet is left to the
    /// delta that will report it.
    async fn search_all(&self, query: &SearchQuery) -> GResult<Vec<String>> {
        let Some(program) = search::imap::program(query) else { return Ok(Vec::new()) };
        let mailboxes = self.db.imap_mailboxes(&self.account_id).map_err(db_err)?;
        let mut found: HashMap<String, i64> = HashMap::new();
        let mut refused = None;
        let mut answered = false;
        let mut lease = self.lease().await?;
        let c = &mut lease.conn;
        for m in mailboxes.iter().filter(|m| program.wants(m.role)) {
            let searched = match c.select(&m.name).await {
                // Renumbered since the last scan: its UIDs aren't ours to read
                Ok(s) if s.uid_validity.is_some_and(|v| v != m.uidvalidity) => continue,
                Ok(_) => c.search(&program.pieces).await,
                Err(e) => Err(e),
            };
            let uids = match searched {
                Ok(uids) => uids,
                // Gone, or a search this server won't do: the others may still
                Err(e) if matches!(e.status, 400 | 404 | 503) => {
                    log::warn!("[imap] search of {:?} failed: {}", m.name, e.message);
                    refused = Some(e);
                    continue;
                }
                Err(e) => return Err(e),
            };
            answered = true;
            if uids.is_empty() {
                continue;
            }
            let held = self.db.imap_keys_in(&self.account_id, &m.name).map_err(db_err)?;
            for (key, date) in uids.iter().filter_map(|uid| held.get(uid)) {
                let at = found.entry(key.clone()).or_insert(*date);
                *at = (*at).max(*date);
            }
        }
        self.pool.done(lease);
        if let (false, Some(e)) = (answered, refused) {
            return Err(e);
        }
        let mut found: Vec<(String, i64)> = found.into_iter().collect();
        found.sort_by(|(ak, ad), (bk, bd)| bd.cmp(ad).then(ak.cmp(bk)));
        Ok(found.into_iter().map(|(key, _)| key).collect())
    }

    // ---------- reading ----------

    /// One readable copy per key, grouped by mailbox
    fn locate(&self, ids: &[String]) -> GResult<BTreeMap<String, Vec<ImapCopy>>> {
        let roles = self.roles()?;
        let mut by_box: BTreeMap<String, Vec<ImapCopy>> = BTreeMap::new();
        for id in ids {
            let mut copies = self.copies(id)?;
            copies.retain(|c| c.flags & flag::DELETED == 0);
            // Prefer the inbox copy, then anything but trash
            copies.sort_by_key(|c| match roles.get(&c.mailbox) {
                Some(Role::Inbox) => 0,
                Some(Role::Trash) => 2,
                _ => 1,
            });
            if let Some(c) = copies.into_iter().next() {
                by_box.entry(c.mailbox.clone()).or_default().push(c);
            }
        }
        Ok(by_box)
    }

    fn envelope(&self, key: &str, info: &HeaderInfo, date: i64, roles: &HashMap<String, Role>) -> GResult<Envelope> {
        Ok(Envelope {
            key: key.to_string(),
            thread_id: self.thread_id(info),
            labels: self.labels_of(key, roles)?,
            internal_date: (date > 0).then_some(date),
        })
    }

    /// Fetch records for these keys (headers only, or with bodies)
    async fn fetch_records(&self, ids: &[String], full: bool) -> GResult<HashMap<String, ParsedMessage>> {
        let located = self.locate(ids)?;
        if located.is_empty() {
            return Ok(HashMap::new());
        }
        let roles = self.roles()?;
        let mut out = HashMap::new();
        let mut lease = self.lease().await?;
        let c = &mut lease.conn;
        for (mailbox, copies) in &located {
            c.select(mailbox).await?;
            let by_uid: HashMap<u32, &ImapCopy> = copies.iter().map(|x| (x.uid, x)).collect();
            if !full {
                for chunk in copies.chunks(META_CHUNK) {
                    let uids: Vec<u32> = chunk.iter().map(|x| x.uid).collect();
                    for f in c.uid_fetch(&uid_set(&uids), "(UID BODYSTRUCTURE BODY.PEEK[HEADER])").await? {
                        let Some(x) = f.uid.and_then(|u| by_uid.get(&u)) else { continue };
                        let info = parse::parse_header_block(f.header().unwrap_or_default());
                        let env = self.envelope(&x.key, &info, x.date, &roles)?;
                        let mut p = parse::to_parsed(&info, None, &env);
                        // Attachments come with the metadata: BODYSTRUCTURE is cheap
                        p.attachments = f.bodystructure().map(attachments_from_structure);
                        out.insert(x.key.clone(), p);
                    }
                }
                continue;
            }
            let (small, large): (Vec<&ImapCopy>, Vec<&ImapCopy>) = copies.iter().partition(|x| x.size <= RAW_LIMIT);
            let mut batch: Vec<u32> = Vec::new();
            let mut bytes: u64 = 0;
            let mut batches: Vec<Vec<u32>> = Vec::new();
            for x in small {
                if !batch.is_empty() && bytes + x.size as u64 > RAW_BATCH_BYTES {
                    batches.push(std::mem::take(&mut batch));
                    bytes = 0;
                }
                batch.push(x.uid);
                bytes += x.size as u64;
            }
            if !batch.is_empty() {
                batches.push(batch);
            }
            for b in batches {
                for f in c.uid_fetch(&uid_set(&b), "(UID BODYSTRUCTURE BODY.PEEK[])").await? {
                    let Some(x) = f.uid.and_then(|u| by_uid.get(&u)) else { continue };
                    let raw = f.body().unwrap_or_default();
                    let info = parse::parse_header_block(raw);
                    let env = self.envelope(&x.key, &info, x.date, &roles)?;
                    let mut p = parse::parse_full(raw, &env);
                    p.attachments = f.bodystructure().map(|bs| with_inline(attachments_from_structure(bs), p.body_html.as_deref()));
                    out.insert(x.key.clone(), p);
                }
            }
            for x in large {
                if let Some(p) = self.fetch_by_parts(c, x, &roles).await? {
                    out.insert(x.key.clone(), p);
                }
            }
        }
        self.pool.done(lease);
        Ok(out)
    }

    /// A large message: headers, then only its text parts
    async fn fetch_by_parts(&self, c: &mut Conn, x: &ImapCopy, roles: &HashMap<String, Role>) -> GResult<Option<ParsedMessage>> {
        let uid = x.uid.to_string();
        let first = c.uid_fetch(&uid, "(UID BODYSTRUCTURE BODY.PEEK[HEADER])").await?;
        let Some(f) = first.first() else { return Ok(None) };
        let info = parse::parse_header_block(f.header().unwrap_or_default());
        let plan = f.bodystructure().map(plan_parts).unwrap_or_default();
        let parts: Vec<&PartSpec> = plan.text.iter().chain(plan.html.iter()).collect();
        let mut text = String::new();
        let mut html = None;
        if !parts.is_empty() {
            let items: Vec<String> = parts.iter().map(|p| format!("BODY.PEEK[{}]", path_str(&p.path))).collect();
            let fetched = c.uid_fetch(&uid, &format!("(UID {})", items.join(" "))).await?;
            if let Some(g) = fetched.first() {
                for p in parts {
                    let data = g.section(&SectionPath::Part(p.path.clone(), None)).unwrap_or_default();
                    let decoded = parse::decode_part(&p.mime, p.charset.as_deref(), &p.encoding, data);
                    if p.mime == "text/html" {
                        html = decoded;
                    } else {
                        text = decoded.unwrap_or_default();
                    }
                }
            }
        }
        let attachments = f.bodystructure().map(|bs| with_inline(attachments_from_structure(bs), html.as_deref()));
        let bodies = Bodies { text: best_plain_text(&text, html.as_deref()), html, has_calendar: plan.has_calendar };
        let env = self.envelope(&x.key, &info, x.date, roles)?;
        let mut p = parse::to_parsed(&info, Some(bodies), &env);
        p.attachments = attachments;
        Ok(Some(p))
    }

    /// One copy of this message to read from, waiting out a move of ours
    async fn locate_one(&self, id: &str) -> GResult<Option<ImapCopy>> {
        let ids = [id.to_string()];
        if let Some(x) = self.locate(&ids)?.into_values().flatten().next() {
            return Ok(Some(x));
        }
        drop(self.map_lock.lock().await);
        Ok(self.locate(&ids)?.into_values().flatten().next())
    }

    async fn get_one(&self, id: &str, full: bool) -> GResult<Option<ParsedMessage>> {
        if let Some(p) = self.cache.lock().unwrap().remove(&(id.to_string(), full)) {
            return Ok(Some(p));
        }
        let ids = [id.to_string()];
        if let Some(p) = self.fetch_records(&ids, full).await?.remove(id) {
            return Ok(Some(p));
        }
        // A move of ours may have been under way: wait for it, then look again
        drop(self.map_lock.lock().await);
        Ok(self.fetch_records(&ids, full).await?.remove(id))
    }

    fn is_held(&self, key: &str) -> GResult<bool> {
        self.db.has_message(&self.account_id, &RemoteId::from(key)).map_err(db_err)
    }
}

#[async_trait]
impl GmailApi for ImapClient {
    async fn get_profile(&self) -> GResult<Profile> {
        let _g = self.map_lock.lock().await;
        let mut lease = self.lease().await?;
        self.ensure_anchored(&mut lease.conn).await?;
        self.pool.done(lease);
        Ok(Profile { email_address: self.cfg.email.clone(), history_id: Self::token() })
    }

    async fn search(&self, query: &SearchQuery, page_token: Option<&str>) -> GResult<IdPage> {
        let from = page_token.and_then(|t| t.parse::<usize>().ok()).unwrap_or(0);
        // Its pages come from one search: the server answers with every id
        let kept = self.found.lock().unwrap().as_ref().filter(|(q, _)| from > 0 && q == query).map(|(_, ids)| ids.clone());
        let all = match kept {
            Some(ids) => ids,
            None => {
                {
                    let _g = self.map_lock.lock().await;
                    if self.db.imap_mailboxes(&self.account_id).map_err(db_err)?.is_empty() {
                        let mut lease = self.lease().await?;
                        self.ensure_anchored(&mut lease.conn).await?;
                        self.pool.done(lease);
                    }
                }
                let ids = self.search_all(query).await?;
                *self.found.lock().unwrap() = Some((query.clone(), ids.clone()));
                ids
            }
        };
        let to = (from + DEFAULT_PAGE).min(all.len());
        Ok(IdPage {
            ids: all.get(from..to).unwrap_or_default().to_vec(),
            next_page_token: (to < all.len()).then(|| to.to_string()),
        })
    }

    async fn list_message_ids(&self, page_token: Option<&str>, opts: ListOpts) -> GResult<IdPage> {
        if let Some(labels) = opts.label_ids {
            return Ok(IdPage { ids: self.list_all_message_ids(Some(labels)).await?, next_page_token: None });
        }
        {
            let _g = self.map_lock.lock().await;
            if self.db.imap_mailboxes(&self.account_id).map_err(db_err)?.is_empty() {
                let mut lease = self.lease().await?;
                self.ensure_anchored(&mut lease.conn).await?;
                self.pool.done(lease);
            }
        }
        let after = page_token.and_then(|t| {
            let (d, k) = t.split_once(':')?;
            Some((d.parse::<i64>().ok()?, k.to_string()))
        });
        let limit = opts.max_results.map(|m| m as usize).unwrap_or(DEFAULT_PAGE).max(1);
        let page = self
            .db
            .imap_key_page(&self.account_id, after.as_ref().map(|(d, k)| (*d, k.as_str())), limit)
            .map_err(db_err)?;
        let next = (page.len() == limit).then(|| page.last().map(|(k, d)| format!("{d}:{k}"))).flatten();
        Ok(IdPage { ids: page.into_iter().map(|(k, _)| k).collect(), next_page_token: next })
    }

    async fn list_all_message_ids(&self, label_ids: Option<Vec<String>>) -> GResult<Vec<String>> {
        let copies = self.db.imap_all_copies(&self.account_id).map_err(db_err)?;
        let labels = delta::labels_by_key(&copies);
        let mut ids: Vec<String> = labels
            .into_iter()
            .filter(|(_, l)| label_ids.as_ref().is_none_or(|want| want.iter().all(|w| l.contains(w))))
            .map(|(k, _)| k)
            .collect();
        ids.sort();
        Ok(ids)
    }

    async fn find_by_message_id(&self, hdr: &str) -> GResult<Option<String>> {
        let key = parse::key_for_message_id(hdr);
        if !self.copies(&key)?.is_empty() {
            return Ok(Some(key));
        }
        let _g = self.map_lock.lock().await;
        let mut lease = self.lease().await?;
        let sent = self.mailbox_for(&mut lease.conn, Role::Sent).await?;
        let found = self.search_hdr(&mut lease.conn, &sent, hdr, &key).await?;
        self.pool.done(lease);
        Ok(found.then_some(key))
    }

    async fn get_message(&self, id: &str) -> GResult<Option<ParsedMessage>> {
        self.get_one(id, true).await
    }

    async fn get_message_metadata(&self, id: &str) -> GResult<Option<ParsedMessage>> {
        self.get_one(id, false).await
    }

    async fn prefetch(&self, ids: &[String], metadata: bool) {
        match self.fetch_records(ids, !metadata).await {
            Ok(records) => {
                let mut cache = self.cache.lock().unwrap();
                if cache.len() > CACHE_MAX {
                    cache.clear();
                }
                for (k, p) in records {
                    cache.insert((k, !metadata), p);
                }
            }
            Err(e) => log::warn!("[imap] prefetch of {} messages failed: {e}", ids.len()),
        }
    }

    async fn list_history(&self, _start: &str, _page_token: Option<&str>) -> GResult<HistoryPage> {
        let _g = self.map_lock.lock().await;
        let mut lease = self.lease().await?;
        if !self.ensure_anchored(&mut lease.conn).await? {
            self.scan_all(&mut lease.conn, false).await?;
        }
        self.pool.done(lease);
        let copies = self.db.imap_all_copies(&self.account_id).map_err(db_err)?;
        let stored = self.db.list_label_state(&self.account_id).map_err(db_err)?;
        let mut held = HashSet::new();
        for c in copies.iter().filter(|c| !c.announced) {
            if self.is_held(&c.key)? {
                held.insert(c.key.clone());
            }
        }
        let busy = self.db.ids_with_pending_actions(&self.account_id).map_err(db_err)?;
        let d = delta::compute(&copies, &stored, &held, &busy);
        self.db.mark_imap_announced(&self.account_id, &d.now_announced).map_err(db_err)?;
        let e = &d.entry;
        if !e.messages_added.is_empty() || !e.messages_deleted.is_empty() || !e.label_changes.is_empty() {
            log::info!(
                "[imap] delta: +{} -{} ~{}",
                e.messages_added.len(),
                e.messages_deleted.len(),
                e.label_changes.len()
            );
        }
        Ok(HistoryPage { history: vec![d.entry], history_id: Some(Self::token()), next_page_token: None })
    }

    async fn batch_modify(&self, ids: &[String], add: &[&str], remove: &[&str]) -> GResult<()> {
        if ids.is_empty() {
            return Ok(());
        }
        let _g = self.map_lock.lock().await;
        let roles = self.roles()?;
        let role_of = |x: &ImapCopy| roles.get(&x.mailbox).copied().unwrap_or(Role::Other);
        let mut all: Vec<ImapCopy> = Vec::new();
        for id in ids {
            all.extend(self.copies(id)?.into_iter().filter(|c| c.flags & flag::DELETED == 0));
        }
        if all.is_empty() {
            // Gone from the server: nothing to change, as Gmail's 404 handling concludes
            return Ok(());
        }
        let mut lease = self.lease().await?;
        let c = &mut lease.conn;
        let has = |list: &[&str], l: &str| list.contains(&l);
        if has(remove, "UNREAD") {
            self.store_flags(c, &all, true, flag::SEEN).await?;
        }
        if has(add, "UNREAD") {
            self.store_flags(c, &all, false, flag::SEEN).await?;
        }
        if has(add, "STARRED") {
            self.store_flags(c, &all, true, flag::FLAGGED).await?;
        }
        if has(remove, "STARRED") {
            self.store_flags(c, &all, false, flag::FLAGGED).await?;
        }
        // Mailbox changes act on the copies as they are now (flags stored above)
        let mut all: Vec<ImapCopy> = Vec::new();
        for id in ids {
            all.extend(self.copies(id)?.into_iter().filter(|c| c.flags & flag::DELETED == 0));
        }
        let own = |r: Role| matches!(r, Role::Sent | Role::Drafts);
        if has(add, "SPAM") {
            let movable: Vec<ImapCopy> = all.iter().filter(|x| !own(role_of(x)) && role_of(x) != Role::Junk).cloned().collect();
            self.move_copies(c, &movable, Role::Junk).await?;
        } else if has(add, "INBOX") {
            // Per message: one copy back into the inbox, unless one is there already
            let mut moves = Vec::new();
            let mut copies_in = Vec::new();
            for id in ids {
                let mine: Vec<&ImapCopy> = all.iter().filter(|x| &x.key == id).collect();
                if mine.iter().any(|x| role_of(x) == Role::Inbox) {
                    continue;
                }
                let pick = mine
                    .iter()
                    .filter(|x| !own(role_of(x)))
                    .min_by_key(|x| match role_of(x) {
                        Role::Archive | Role::Other => 0,
                        Role::Junk => 1,
                        _ => 2,
                    });
                match pick {
                    Some(x) => moves.push((*x).clone()),
                    None => copies_in.extend(mine.first().map(|x| (*x).clone())),
                }
            }
            self.move_copies(c, &moves, Role::Inbox).await?;
            self.copy_into(c, &copies_in, Role::Inbox).await?;
        } else {
            if has(remove, "INBOX") {
                let inbox: Vec<ImapCopy> = all.iter().filter(|x| role_of(x) == Role::Inbox).cloned().collect();
                self.move_copies(c, &inbox, Role::Archive).await?;
            }
            if has(remove, "SPAM") {
                let junk: Vec<ImapCopy> = all.iter().filter(|x| role_of(x) == Role::Junk).cloned().collect();
                self.move_copies(c, &junk, Role::Inbox).await?;
            }
        }
        self.pool.done(lease);
        Ok(())
    }

    async fn send(&self, raw: &[u8], thread_id: Option<&str>) -> GResult<SentRef> {
        let info = parse::parse_header_block(raw);
        let mut rcpts: Vec<String> = Vec::new();
        for m in info.to.iter().chain(&info.cc).chain(&info.bcc) {
            if !rcpts.contains(&m.address) {
                rcpts.push(m.address.clone());
            }
        }
        smtp::send(&self.cfg, &self.password, &rcpts, raw).await?;
        // It has left: from here on, trouble filing the copy must not fail
        // the send (a retry would send it twice)
        let key = info.key();
        let thread = thread_id.map(str::to_string).unwrap_or_else(|| self.thread_id(&info));
        if let Err(e) = self.file_sent(raw, &info, &key).await {
            log::warn!("[imap] sent, but filing the copy in Sent failed: {e}");
        }
        Ok(SentRef { id: key, thread_id: thread })
    }

    async fn create_draft(&self, raw: &[u8], thread_id: Option<&str>) -> GResult<DraftRef> {
        let info = parse::parse_header_block(raw);
        let key = info.key();
        let _g = self.map_lock.lock().await;
        let mut lease = self.lease().await?;
        self.append_to(&mut lease.conn, Role::Drafts, "(\\Draft \\Seen)", raw, &key).await?;
        self.pool.done(lease);
        let thread = thread_id.map(str::to_string).unwrap_or_else(|| self.thread_id(&info));
        Ok(DraftRef { draft_id: key.clone(), message_id: key, thread_id: thread })
    }

    async fn update_draft(&self, draft_id: &str, raw: &[u8], thread_id: Option<&str>) -> GResult<DraftRef> {
        let info = parse::parse_header_block(raw);
        let key = info.key();
        let _g = self.map_lock.lock().await;
        let roles = self.roles()?;
        let old: Vec<ImapCopy> =
            self.copies(draft_id)?.into_iter().filter(|x| roles.get(&x.mailbox) == Some(&Role::Drafts)).collect();
        let mut lease = self.lease().await?;
        self.append_to(&mut lease.conn, Role::Drafts, "(\\Draft \\Seen)", raw, &key).await?;
        self.expunge_copies(&mut lease.conn, &old).await?;
        self.pool.done(lease);
        let thread = thread_id.map(str::to_string).unwrap_or_else(|| self.thread_id(&info));
        Ok(DraftRef { draft_id: key.clone(), message_id: key, thread_id: thread })
    }

    async fn delete_draft(&self, draft_id: &str) -> GResult<()> {
        let _g = self.map_lock.lock().await;
        let roles = self.roles()?;
        let drafts: Vec<ImapCopy> =
            self.copies(draft_id)?.into_iter().filter(|x| roles.get(&x.mailbox) == Some(&Role::Drafts)).collect();
        if drafts.is_empty() {
            return Ok(());
        }
        let mut lease = self.lease().await?;
        self.expunge_copies(&mut lease.conn, &drafts).await?;
        self.pool.done(lease);
        Ok(())
    }

    async fn find_draft_id_for_message(&self, message_id: &str) -> GResult<Option<String>> {
        let roles = self.roles()?;
        let any = self.copies(message_id)?.iter().any(|x| roles.get(&x.mailbox) == Some(&Role::Drafts));
        Ok(any.then(|| message_id.to_string()))
    }

    async fn trash(&self, id: &str) -> GResult<()> {
        let _g = self.map_lock.lock().await;
        let roles = self.roles()?;
        let copies: Vec<ImapCopy> = self
            .copies(id)?
            .into_iter()
            .filter(|x| roles.get(&x.mailbox) != Some(&Role::Trash) && x.flags & flag::DELETED == 0)
            .collect();
        if copies.is_empty() {
            return Ok(());
        }
        let mut lease = self.lease().await?;
        self.move_copies(&mut lease.conn, &copies, Role::Trash).await?;
        self.pool.done(lease);
        Ok(())
    }

    async fn untrash(&self, id: &str) -> GResult<()> {
        let _g = self.map_lock.lock().await;
        let roles = self.roles()?;
        let copies: Vec<ImapCopy> =
            self.copies(id)?.into_iter().filter(|x| roles.get(&x.mailbox) == Some(&Role::Trash)).collect();
        if copies.is_empty() {
            return Ok(());
        }
        let mut lease = self.lease().await?;
        // Gmail restores the labels it had; IMAP keeps no record, so: the inbox
        self.move_copies(&mut lease.conn, &copies, Role::Inbox).await?;
        self.pool.done(lease);
        Ok(())
    }

    async fn list_attachments(&self, ids: &[String]) -> GResult<Vec<Option<Vec<Attachment>>>> {
        let located = self.locate(ids)?;
        let mut found: HashMap<String, Vec<Attachment>> = HashMap::new();
        if !located.is_empty() {
            let mut lease = self.lease().await?;
            let c = &mut lease.conn;
            for (mailbox, copies) in &located {
                c.select(mailbox).await?;
                let by_uid: HashMap<u32, &ImapCopy> = copies.iter().map(|x| (x.uid, x)).collect();
                for chunk in copies.chunks(META_CHUNK) {
                    let uids: Vec<u32> = chunk.iter().map(|x| x.uid).collect();
                    for f in c.uid_fetch(&uid_set(&uids), "(UID BODYSTRUCTURE)").await? {
                        let Some(x) = f.uid.and_then(|u| by_uid.get(&u)) else { continue };
                        if let Some(bs) = f.bodystructure() {
                            found.insert(x.key.clone(), attachments_from_structure(bs));
                        }
                    }
                }
            }
            self.pool.done(lease);
        }
        Ok(ids.iter().map(|id| found.remove(id)).collect())
    }

    async fn get_attachment(&self, id: &str, att: &Attachment) -> GResult<Vec<u8>> {
        let section: Vec<u32> = att
            .part_id
            .split('.')
            .map(|n| n.parse::<u32>())
            .collect::<Result<_, _>>()
            .map_err(|_| GmailError::new(400, format!("not an IMAP body section: {:?}", att.part_id)))?;
        let x = self.locate_one(id).await?.ok_or_else(|| GmailError::new(404, "This message is no longer on the server"))?;
        let mut lease = self.lease().await?;
        let c = &mut lease.conn;
        c.select(&x.mailbox).await?;
        let fetched = c.uid_fetch(&x.uid.to_string(), &format!("(UID BODY.PEEK[{}])", att.part_id)).await?;
        self.pool.done(lease);
        let f = fetched.first().ok_or_else(|| GmailError::new(404, "This message is no longer on the server"))?;
        let raw = f
            .section(&SectionPath::Part(section, None))
            .ok_or_else(|| GmailError::new(404, "The server returned no data for this attachment"))?;
        Ok(parse::decode_transfer(att.encoding.as_deref().unwrap_or("7bit"), raw))
    }
}

/// Attachments with the inline ones settled against the HTML, when there is HTML
fn with_inline(mut atts: Vec<Attachment>, html: Option<&str>) -> Vec<Attachment> {
    mark_inline(&mut atts, html);
    atts
}

impl ImapClient {
    /// The copy of a sent message in Sent: the server's own if it filed one
    /// (iCloud may), else ours; plus \Answered on the message replied to
    async fn file_sent(&self, raw: &[u8], info: &HeaderInfo, key: &str) -> GResult<()> {
        let _g = self.map_lock.lock().await;
        let mut lease = self.lease().await?;
        let c = &mut lease.conn;
        let sent = self.mailbox_for(c, Role::Sent).await?;
        let mut filed = false;
        if self.cfg.server_may_save_sent {
            if let Some(hdr) = &info.message_id {
                for _ in 0..3 {
                    tokio::time::sleep(self.sent_wait / 3).await;
                    if self.search_hdr(c, &sent, hdr, key).await? {
                        filed = true;
                        break;
                    }
                }
            }
        }
        // The draft this was sent from carries the same Message-ID: it's done
        let roles = self.roles()?;
        let drafts: Vec<ImapCopy> =
            self.copies(key)?.into_iter().filter(|x| roles.get(&x.mailbox) == Some(&Role::Drafts)).collect();
        self.expunge_copies(c, &drafts).await?;
        if !filed {
            self.append_to(c, Role::Sent, "(\\Seen)", raw, key).await?;
        }
        if let Some(parent) = &info.in_reply_to {
            let copies = self.copies(&parse::key_for_message_id(parent))?;
            self.store_flags(c, &copies, true, flag::ANSWERED).await?;
        }
        self.pool.done(lease);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uid_sets_compress_runs() {
        assert_eq!(uid_set(&[5, 1, 2, 3, 9, 7, 8, 3]), "1:3,5,7:9");
        assert_eq!(uid_set(&[42]), "42");
        assert_eq!(uid_set(&[]), "");
    }

    use async_imap::imap_proto::{AttributeValue, Response};

    /// Run `check` on the BODYSTRUCTURE of a canned FETCH response
    fn with_structure(bs: &str, check: impl FnOnce(&BodyStructure<'_>)) {
        let line = format!("* 1 FETCH (UID 7 BODYSTRUCTURE {bs})\r\n");
        let (_, resp) = Response::parse(line.as_bytes()).expect("canned BODYSTRUCTURE parses");
        let Response::Fetch(_, attrs) = resp else { panic!("not a FETCH") };
        let found = attrs.iter().find_map(|a| match a {
            AttributeValue::BodyStructure(b) => Some(b),
            _ => None,
        });
        check(found.expect("a BODYSTRUCTURE"));
    }

    const PLAIN: &str = r#"("TEXT" "PLAIN" ("CHARSET" "utf-8") NIL NIL "7BIT" 30 1 NIL NIL NIL NIL)"#;
    const HTML: &str = r#"("TEXT" "HTML" ("CHARSET" "utf-8") NIL NIL "BASE64" 60 1 NIL NIL NIL NIL)"#;
    const PNG: &str = r#"("IMAGE" "PNG" ("NAME" "logo.png") "<logo@x>" NIL "BASE64" 780 NIL ("INLINE" ("FILENAME" "logo.png")) NIL NIL)"#;
    const PDF: &str = r#"("APPLICATION" "PDF" ("NAME" "=?UTF-8?B?UsOpc3Vtw6kucGRm?=") NIL NIL "BASE64" 78000 NIL ("ATTACHMENT" ("FILENAME*" "utf-8''R%C3%A9sum%C3%A9.pdf")) NIL NIL)"#;
    const NOTES: &str = r#"("TEXT" "PLAIN" ("CHARSET" "us-ascii" "NAME" "notes.txt") NIL NIL "QUOTED-PRINTABLE" 20 2 NIL ("ATTACHMENT" ("FILENAME" "notes.txt")) NIL NIL)"#;
    const FWD: &str = r#"("MESSAGE" "RFC822" NIL NIL NIL "7BIT" 500 (NIL "Fwd" NIL NIL NIL NIL NIL NIL NIL "<in@x>") ("TEXT" "PLAIN" NIL NIL NIL "7BIT" 10 1 NIL NIL NIL NIL) 12 NIL NIL NIL NIL)"#;
    const CAL: &str = r#"("TEXT" "CALENDAR" ("METHOD" "REQUEST") NIL NIL "7BIT" 40 2 NIL NIL NIL NIL)"#;

    fn newsletter() -> String {
        let alt = format!(r#"({PLAIN}{HTML}{CAL} "ALTERNATIVE" ("BOUNDARY" "alt") NIL NIL NIL)"#);
        let related = format!(r#"({alt}{PNG} "RELATED" ("BOUNDARY" "rel") NIL NIL NIL)"#);
        format!(r#"({related}{PDF}{NOTES}{FWD} "MIXED" ("BOUNDARY" "mix") NIL NIL NIL)"#)
    }

    #[test]
    fn bodystructure_gives_every_attachment_and_its_section() {
        with_structure(&newsletter(), |bs| {
            let atts = attachments_from_structure(bs);
            type Row<'a> = (&'a str, &'a str, &'a str, u64, bool, Option<&'a str>);
            let summary: Vec<Row> = atts
                .iter()
                .map(|a| (a.part_id.as_str(), a.filename.as_str(), a.mime_type.as_str(), a.size, a.inline, a.encoding.as_deref()))
                .collect();
            assert_eq!(
                summary,
                vec![
                    ("1.2", "logo.png", "image/png", 570, true, Some("base64")),
                    ("2", "Résumé.pdf", "application/pdf", 57000, false, Some("base64")),
                    ("3", "notes.txt", "text/plain", 20, false, Some("quoted-printable")),
                    ("4", "", "message/rfc822", 500, false, Some("7bit")),
                ]
            );
            assert_eq!(atts[0].content_id.as_deref(), Some("logo@x"));
            assert_eq!(atts[0].disposition.as_deref(), Some("inline"));
            assert_eq!(atts[1].disposition.as_deref(), Some("attachment"));
            assert_eq!(atts[3].display_name(), "message.eml");
            assert_eq!(atts.iter().map(|a| a.idx).collect::<Vec<_>>(), vec![0, 1, 2, 3]);
            // ...and the bodies are still found, not the attached text file
            let plan = plan_parts(bs);
            assert_eq!(plan.text.map(|p| p.path), Some(vec![1, 1, 1]));
            assert_eq!(plan.html.map(|p| p.path), Some(vec![1, 1, 2]));
            assert!(plan.has_calendar);
        });
    }

    #[test]
    fn a_message_that_is_only_an_attachment_is_section_1() {
        let bs = r#"("APPLICATION" "PDF" ("NAME" "scan.pdf") NIL NIL "BASE64" 156 NIL ("ATTACHMENT" ("FILENAME" "scan.pdf")) NIL NIL)"#;
        with_structure(bs, |bs| {
            let atts = attachments_from_structure(bs);
            assert_eq!(atts.len(), 1);
            assert_eq!((atts[0].part_id.as_str(), atts[0].filename.as_str()), ("1", "scan.pdf"));
        });
        // Plain mail has none
        with_structure(PLAIN, |bs| assert!(attachments_from_structure(bs).is_empty()));
    }

    #[test]
    fn decodes_parts_fetched_alone() {
        assert_eq!(parse::decode_transfer("base64", b"AAEC/w==\r\n"), vec![0u8, 1, 2, 255]);
        assert_eq!(parse::decode_transfer("BASE64", b"aGVs\r\nbG8=\r\n"), b"hello");
        assert_eq!(parse::decode_transfer("quoted-printable", b"caf=C3=A9 =\r\nau lait"), "café au lait".as_bytes());
        assert_eq!(parse::decode_transfer("7bit", b"as is\r\n"), b"as is\r\n");
        assert_eq!(parse::decode_transfer("binary", &[0, 159, 146, 150]), vec![0, 159, 146, 150]);
    }

    #[test]
    fn file_names_decode_from_any_encoding() {
        let name = |ct: &[(&str, &str)], disp: Option<(&str, &[(&str, &str)])>| parse::decode_filename("application/pdf", ct, disp);
        assert_eq!(name(&[("NAME", "plain.pdf")], None), "plain.pdf");
        assert_eq!(name(&[("NAME", "=?UTF-8?B?UsOpc3Vtw6kucGRm?=")], None), "Résumé.pdf");
        assert_eq!(name(&[], Some(("ATTACHMENT", &[("FILENAME*", "utf-8''R%C3%A9sum%C3%A9.pdf")]))), "Résumé.pdf");
        assert_eq!(name(&[("NAME", "a \"quoted\" name.pdf")], None), "a \"quoted\" name.pdf");
        assert_eq!(name(&[], Some(("ATTACHMENT", &[]))), "");
    }

    #[test]
    fn quotes_imap_strings() {
        assert_eq!(quote("<a\"b\\c@x>"), "\"<a\\\"b\\\\c@x>\"");
    }
}
