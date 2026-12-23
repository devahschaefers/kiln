//! Read queries the UI's lists are built from.
//! Everything is computed in SQL over the messages table, grouped by
//! `thread_key`. No body column is read, so nothing is decompressed for a list.

use crate::db::Db;
use crate::search::{sql, SearchQuery};
use crate::types::*;
use anyhow::Result;
use rusqlite::types::Value;
use rusqlite::Connection;
use std::collections::{HashMap, HashSet};

const PAGE_MAX: usize = 200;
/// Messages ranked per search before they are folded into conversations
const SEARCH_MESSAGE_CAP: i64 = 2000;

/// Lowercased addresses that belong to the user's accounts
const OWN_ADDRESSES: &str = "(SELECT LOWER(email) FROM accounts)";

/// Per-conversation aggregates plus the newest message's display fields
/// `inner_filter` narrows the aggregated messages.
fn threads_sql(inner_filter: &str) -> String {
    format!(
        "
WITH agg AS (
  SELECT account_id, thread_key,
    MAX(date) AS latest_date, COUNT(*) AS n, SUM(seen = 0) AS unread,
    MAX(flagged) AS flagged, MAX(important) AS important,
    MAX(folder = 'inbox') AS f_inbox, MAX(folder = 'archive') AS f_archive,
    MAX(folder = 'sent') AS f_sent, MAX(folder = 'drafts') AS f_drafts,
    MAX(folder = 'trash') AS f_trash, MAX(folder = 'spam') AS f_spam,
    MAX(COALESCE(att_count, 0) > 0) AS has_att,
    (SELECT x.id FROM messages x
       WHERE x.account_id = m.account_id AND x.thread_key = m.thread_key
       ORDER BY x.date DESC, x.id DESC LIMIT 1) AS latest_id
  FROM messages m
  WHERE (@accountId IS NULL OR account_id = @accountId) AND thread_key IS NOT NULL {inner_filter}
  GROUP BY account_id, thread_key
)
SELECT agg.account_id, agg.thread_key, agg.latest_date, agg.n, agg.unread, agg.flagged, agg.has_att,
  agg.f_inbox, agg.f_archive, agg.f_sent, agg.f_drafts, agg.f_trash, agg.f_spam,
  l.subject, l.category, l.from_name, l.from_addr, l.to_json,
  l.folder AS latest_folder, l.state,
  (SELECT c.from_addr FROM messages c
     WHERE c.account_id = agg.account_id AND c.thread_key = agg.thread_key
       AND LOWER(c.from_addr) NOT IN {OWN_ADDRESSES}
     ORDER BY c.date DESC LIMIT 1) AS cp_addr,
  (SELECT c.from_name FROM messages c
     WHERE c.account_id = agg.account_id AND c.thread_key = agg.thread_key
       AND LOWER(c.from_addr) NOT IN {OWN_ADDRESSES}
     ORDER BY c.date DESC LIMIT 1) AS cp_name
FROM agg
JOIN messages l ON l.id = agg.latest_id
"
    )
}

/// The aggregate's per-folder columns (1 when some message is in it)
const FOLDER_COLUMNS: [(&str, Folder); 6] = [
    ("f_inbox", Folder::Inbox),
    ("f_archive", Folder::Archive),
    ("f_sent", Folder::Sent),
    ("f_drafts", Folder::Drafts),
    ("f_trash", Folder::Trash),
    ("f_spam", Folder::Spam),
];

fn thread_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<WireThread> {
    let to_json: String = r.get("to_json")?;
    let cp_addr: Option<String> = r.get("cp_addr")?;
    let cp_name: Option<String> = r.get("cp_name")?;
    Ok(WireThread {
        account_id: r.get("account_id")?,
        thread_key: r.get("thread_key")?,
        subject: r.get("subject")?,
        latest_date_ms: r.get("latest_date")?,
        count: r.get("n")?,
        unread: r.get("unread")?,
        flagged: r.get("flagged")?,
        category: r.get("category")?,
        folders: {
            let mut set = FolderSet::EMPTY;
            for (col, f) in FOLDER_COLUMNS {
                if r.get(col)? {
                    set.insert(f);
                }
            }
            set
        },
        latest: ThreadLatest {
            from: Mailbox { name: r.get("from_name")?, address: r.get("from_addr")? },
            to: serde_json::from_str(&to_json).unwrap_or_default(),
            folder: r.get("latest_folder")?,
            state: r.get("state")?,
        },
        counterpart: cp_addr.filter(|a| !a.is_empty()).map(|address| Mailbox { name: cp_name, address }),
        has_attachments: r.get("has_att")?,
    })
}

/// Named parameters built up alongside the SQL
#[derive(Default)]
pub(crate) struct Params(Vec<(String, Value)>);

impl Params {
    pub(crate) fn set(&mut self, name: &str, v: impl Into<Value>) {
        self.0.push((format!("@{name}"), v.into()));
    }

    fn opt(&mut self, name: &str, v: Option<&str>) {
        self.set(name, v.map(|s| Value::Text(s.to_string())).unwrap_or(Value::Null));
    }

    pub(crate) fn as_refs(&self) -> Vec<(&str, &dyn rusqlite::ToSql)> {
        self.0.iter().map(|(k, v)| (k.as_str(), v as &dyn rusqlite::ToSql)).collect()
    }
}

fn folder_column(f: Folder) -> &'static str {
    match f {
        Folder::Inbox => "agg.f_inbox",
        Folder::Archive => "agg.f_archive",
        Folder::Sent => "agg.f_sent",
        Folder::Drafts => "agg.f_drafts",
        Folder::Trash => "agg.f_trash",
        Folder::Spam => "agg.f_spam",
    }
}

/// WHERE fragment (without the keyword) selecting the conversations a view shows
fn view_filter(view: &ThreadListView, p: &mut Params) -> String {
    match view {
        ThreadListView::Inbox { include_archived, category, important_only } => {
            p.set("includeArchived", *include_archived as i64);
            let mut parts = vec!["(agg.f_inbox > 0 OR (@includeArchived = 1 AND agg.f_archive > 0))".to_string()];
            if let Some(cat) = category {
                p.set("category", cat.as_str().to_string());
                parts.push("l.category = @category".into());
                parts.push("agg.important = 0".into());
            }
            if *important_only {
                parts.push("agg.important = 1".into());
            }
            parts.join(" AND ")
        }
        ThreadListView::Folder(f) => format!("{} > 0", folder_column(*f)),
        ThreadListView::Pins => "agg.flagged = 1 AND agg.f_trash = 0 AND agg.f_spam = 0".into(),
        // Has its own query (`Db::search_page`)
        ThreadListView::Search(_) => "0".into(),
    }
}

/// The conversations after `cur` in [`ORDER`]
fn after_cursor(cur: &ThreadCursor, p: &mut Params) -> String {
    p.set("cd", cur.latest_date_ms);
    p.set("ca", cur.account_id.clone());
    p.set("ck", cur.thread_key.clone());
    "(agg.latest_date < @cd OR (agg.latest_date = @cd AND
        (agg.account_id > @ca OR (agg.account_id = @ca AND agg.thread_key > @ck))))"
        .into()
}

/// A page from one row more than it holds, which only says there are more
fn page_of(mut rows: Vec<WireThread>, limit: usize) -> ThreadPage {
    let more = rows.len() > limit;
    rows.truncate(limit);
    let next_cursor = rows.last().filter(|_| more).map(WireThread::cursor);
    ThreadPage { threads: rows, next_cursor }
}

const ORDER: &str = "ORDER BY agg.latest_date DESC, agg.account_id, agg.thread_key";

fn query_threads(c: &Connection, sql: &str, p: &Params) -> Result<Vec<WireThread>> {
    let mut stmt = c.prepare_cached(sql)?;
    let rows = stmt.query_map(p.as_refs().as_slice(), thread_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

fn thread_summaries(c: &Connection, refs: &[ThreadRef]) -> Result<Vec<WireThread>> {
    if refs.is_empty() {
        return Ok(Vec::new());
    }
    let mut p = Params::default();
    p.opt("accountId", None);
    let clauses: Vec<String> = refs
        .iter()
        .enumerate()
        .map(|(i, r)| {
            p.set(&format!("a{i}"), r.account_id.clone());
            p.set(&format!("k{i}"), r.thread_key.clone());
            format!("(m.account_id = @a{i} AND m.thread_key = @k{i})")
        })
        .collect();
    // Filter inside the aggregate so only these conversations' messages are read
    let sql = threads_sql(&format!("AND ({})", clauses.join(" OR ")));
    // Not cached: the statement text depends on the number of refs
    let mut stmt = c.prepare(&sql)?;
    let rows = stmt.query_map(p.as_refs().as_slice(), thread_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
    let mut by_ref: HashMap<(AccountId, ThreadKey), WireThread> =
        rows.into_iter().map(|t| ((t.account_id.clone(), t.thread_key.clone()), t)).collect();
    Ok(refs
        .iter()
        .filter_map(|r| by_ref.remove(&(r.account_id.clone(), r.thread_key.clone())))
        .collect())
}

const CHIPS_PER_GROUP: usize = 6;

const CONTACTS_CAP: usize = 1000;
/// (address, name) rows read for [`Db::correspondents`]
const CORRESPONDENT_ROWS_CAP: usize = 200_000;

/// (address, name, sent, received, newest date) rows → one entry per address,
/// named by its newest non-empty name, most written-to (then newest) first
fn fold_correspondents(rows: Vec<(String, String, i64, i64, i64)>) -> Vec<Correspondent> {
    let mut by_address: HashMap<String, (Correspondent, i64)> = HashMap::new();
    for (address, name, sent, received, last) in rows {
        let (entry, name_date) = by_address
            .entry(address.clone())
            .or_insert_with(|| (Correspondent { address, ..Default::default() }, i64::MIN));
        entry.sent += sent.max(0) as u32;
        entry.received += received.max(0) as u32;
        entry.last_ms = entry.last_ms.max(last);
        let name = name.trim();
        if !name.is_empty() && last > *name_date {
            entry.name = name.to_string();
            *name_date = last;
        }
    }
    let mut out: Vec<Correspondent> = by_address.into_values().map(|(c, _)| c).collect();
    out.sort_by(|a, b| b.sent.cmp(&a.sent).then(b.last_ms.cmp(&a.last_ms)).then(a.address.cmp(&b.address)));
    out
}

/// Label actions a thread-level intent resolves to
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedAction {
    pub action: MailAction,
    pub value: Option<bool>,
    pub gmail_ids: Vec<RemoteId>,
}

impl Db {
    /// One page of conversations for a view, newest first, keyset-paged
    pub fn list_threads(&self, q: &ThreadQuery) -> Result<ThreadPage> {
        let limit = q.limit.clamp(1, PAGE_MAX);
        if let ThreadListView::Search(search) = &q.view {
            return self.search_page(search, q.account_id.as_ref(), q.cursor.as_ref(), limit);
        }
        let mut p = Params::default();
        p.opt("accountId", q.account_id.as_deref());
        p.set("limit", (limit + 1) as i64);
        let mut wheres = vec![view_filter(&q.view, &mut p)];
        if let Some(cur) = &q.cursor {
            wheres.push(after_cursor(cur, &mut p));
        }
        let sql = format!("{} WHERE {} {ORDER} LIMIT @limit", threads_sql(""), wheres.join(" AND "));
        Ok(page_of(self.read(|c| query_threads(c, &sql, &p))?, limit))
    }

    /// Summaries for specific conversations, in the order given
    pub fn get_thread_summaries(&self, refs: &[ThreadRef]) -> Result<Vec<WireThread>> {
        self.read(|c| thread_summaries(c, refs))
    }

    /// The smart inbox's group rows: non-important inbox conversations
    /// bucketed by the newest message's category, with up to six people chips
    pub fn inbox_overview(&self, account_id: Option<&AccountId>, include_archived: bool) -> Result<InboxOverview> {
        let mut p = Params::default();
        p.opt("accountId", account_id.map(AccountId::as_str));
        let view = ThreadListView::Inbox { include_archived, category: None, important_only: false };
        let filter = view_filter(&view, &mut p);
        let sql = format!("{} WHERE {filter} AND agg.important = 0 {ORDER}", threads_sql(""));
        let rows = self.read(|c| query_threads(c, &sql, &p))?;

        struct Group {
            g: InboxGroup,
            chip_index: HashMap<String, usize>,
        }
        let mut order: Vec<Category> = Vec::new();
        let mut groups: HashMap<Category, Group> = HashMap::new();
        for t in rows {
            let g = groups.entry(t.category).or_insert_with(|| {
                order.push(t.category);
                Group {
                    g: InboxGroup { category: t.category, count: 0, unread: 0, chips: Vec::new() },
                    chip_index: HashMap::new(),
                }
            });
            g.g.count += 1;
            if t.unread > 0 {
                g.g.unread += 1;
            }
            let mailbox = t.counterpart.clone().or_else(|| t.latest.to.first().cloned());
            let Some(mailbox) = mailbox else { continue };
            let key = mailbox.address.to_lowercase();
            if let Some(&idx) = g.chip_index.get(&key) {
                let chip = &mut g.g.chips[idx];
                chip.count += 1;
                chip.unread = chip.unread || t.unread > 0;
            } else if g.g.chips.len() < CHIPS_PER_GROUP {
                g.chip_index.insert(key, g.g.chips.len());
                g.g.chips.push(InboxChip { mailbox, count: 1, unread: t.unread > 0 });
            }
        }
        let mut ordered: Vec<InboxGroup> = order.into_iter().filter_map(|k| groups.remove(&k)).map(|g| g.g).collect();
        ordered.sort_by_key(|g| g.category.overview_rank());
        Ok(InboxOverview { groups: ordered })
    }

    /// One page of a search's conversations, newest first. The matching
    /// conversations are found and ordered first, so only the page's own are
    /// read in full.
    fn search_page(&self, s: &SearchView, account_id: Option<&AccountId>, cursor: Option<&ThreadCursor>, limit: usize) -> Result<ThreadPage> {
        let query = SearchQuery::parse(&s.query, self.now());
        if query.is_empty() {
            return Ok(ThreadPage { threads: Vec::new(), next_cursor: None });
        }
        let mut p = Params::default();
        p.opt("accountId", account_id.map(AccountId::as_str));
        p.set("limit", (limit + 1) as i64);
        let matches = sql::filter(&query, &s.server_hits, &mut p);
        let after = cursor.map_or("1".into(), |cur| after_cursor(cur, &mut p));
        let sql = format!(
            "WITH hit AS (
               SELECT DISTINCT m.account_id, m.thread_key FROM messages m
               WHERE (@accountId IS NULL OR m.account_id = @accountId) AND m.thread_key IS NOT NULL AND {matches}
             ), agg AS (
               SELECT hit.account_id, hit.thread_key,
                 (SELECT MAX(x.date) FROM messages x
                    WHERE x.account_id = hit.account_id AND x.thread_key = hit.thread_key) AS latest_date
               FROM hit
             )
             SELECT agg.account_id, agg.thread_key FROM agg WHERE {after} {ORDER} LIMIT @limit"
        );
        self.read(|c| {
            // Not cached: the text depends on the search
            let mut stmt = c.prepare(&sql)?;
            let refs = stmt
                .query_map(p.as_refs().as_slice(), |r| Ok(ThreadRef { account_id: r.get(0)?, thread_key: r.get(1)? }))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(page_of(thread_summaries(c, &refs)?, limit))
        })
    }

    /// Search returning conversations, best match first, each with its
    /// best-matching message: mail from someone the words name, then by how
    /// well the text matches, then newest first
    pub fn search_threads(&self, query: &str, account_id: Option<&AccountId>, limit: usize) -> Result<Vec<SearchResult>> {
        let q = SearchQuery::parse(query, self.now());
        if q.is_empty() {
            return Ok(Vec::new());
        }
        let cap = limit.clamp(1, PAGE_MAX);
        self.read(|c| {
            // bm25() only works in a plain query over the FTS table, so rank
            // messages first and group them in code
            let mut p = Params::default();
            p.opt("accountId", account_id.map(AccountId::as_str));
            p.set("limit", SEARCH_MESSAGE_CAP);
            let matches = sql::filter(&q, &[], &mut p);
            let named = sql::sender_named(&q, &mut p);
            let mut found: HashMap<i64, (bool, f64, i64)> = HashMap::new();
            let mut take = |sql: &str, p: &Params| -> Result<()> {
                let mut stmt = c.prepare(sql)?;
                let mut rows = stmt.query(p.as_refs().as_slice())?;
                while let Some(r) = rows.next()? {
                    found.insert(r.get(0)?, (r.get(1)?, r.get(3)?, r.get(2)?));
                }
                Ok(())
            };
            let scope = "(@accountId IS NULL OR m.account_id = @accountId)";
            take(
                &format!(
                    "SELECT m.id, {named} AS named, m.date, 0.0 FROM messages m
                     WHERE {scope} AND {matches} ORDER BY named DESC, m.date DESC LIMIT @limit"
                ),
                &p,
            )?;
            if let Some(text) = sql::text_match(&q) {
                p.set("text", text);
                // `+rowid`: a bare one has SQLite run the MATCH again for every
                // candidate, which on a big mailbox takes minutes
                take(
                    &format!(
                        "SELECT m.id, {named}, m.date, f.rank FROM (
                           SELECT rowid AS id, bm25(messages_fts, 5.0, 1.0) AS rank
                           FROM messages_fts WHERE messages_fts MATCH @text
                             AND +rowid IN (SELECT m.id FROM messages m WHERE {scope} AND {matches})
                           ORDER BY rank LIMIT @limit
                         ) f JOIN messages m ON m.id = f.id"
                    ),
                    &p,
                )?;
            }
            let mut ranked: Vec<(i64, (bool, f64, i64))> = found.into_iter().collect();
            ranked.sort_by(|(a, (an, ar, ad)), (b, (bn, br, bd))| {
                bn.cmp(an).then(ar.total_cmp(br)).then(bd.cmp(ad)).then(b.cmp(a))
            });
            let ranked: Vec<(i64, f64)> = ranked.into_iter().map(|(id, (_, rank, _))| (id, rank)).collect();
            if ranked.is_empty() {
                return Ok(Vec::new());
            }
            let ids = serde_json::to_string(&ranked.iter().map(|r| r.0).collect::<Vec<_>>())?;
            struct Hit {
                account_id: AccountId,
                thread_key: ThreadKey,
                message_id_hdr: Option<MsgIdHeader>,
                subject: String,
                snippet: String,
            }
            let mut stmt = c.prepare_cached(
                "SELECT m.id, m.account_id, m.thread_key, m.message_id_hdr, m.subject, m.snippet
                 FROM messages m
                 WHERE m.id IN (SELECT value FROM json_each(@ids))
                   AND (@accountId IS NULL OR m.account_id = @accountId)
                   AND m.thread_key IS NOT NULL",
            )?;
            let mut by_id: HashMap<i64, Hit> = stmt
                .query_map(rusqlite::named_params! {"@ids": ids, "@accountId": account_id}, |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        Hit {
                            account_id: r.get(1)?,
                            thread_key: r.get(2)?,
                            message_id_hdr: r.get(3)?,
                            subject: r.get(4)?,
                            snippet: r.get(5)?,
                        },
                    ))
                })?
                .collect::<rusqlite::Result<_>>()?;
            // Best-ranked message per conversation, in rank order, up to the cap
            let mut hits: Vec<(Hit, f64)> = Vec::new();
            let mut seen = HashSet::new();
            for (rowid, rank) in ranked {
                let Some(row) = by_id.remove(&rowid) else { continue };
                if !seen.insert((row.account_id.clone(), row.thread_key.clone())) {
                    continue;
                }
                hits.push((row, rank));
                if hits.len() >= cap {
                    break;
                }
            }
            let refs: Vec<ThreadRef> = hits
                .iter()
                .map(|(h, _)| ThreadRef { account_id: h.account_id.clone(), thread_key: h.thread_key.clone() })
                .collect();
            let mut by_ref: HashMap<(AccountId, ThreadKey), WireThread> = thread_summaries(c, &refs)?
                .into_iter()
                .map(|t| ((t.account_id.clone(), t.thread_key.clone()), t))
                .collect();
            Ok(hits
                .into_iter()
                .filter_map(|(h, rank)| {
                    let thread = by_ref.remove(&(h.account_id.clone(), h.thread_key.clone()))?;
                    Some(SearchResult {
                        thread,
                        matched: SearchMatch {
                            message_id_hdr: h.message_id_hdr,
                            subject: h.subject,
                            snippet: h.snippet,
                            rank,
                        },
                    })
                })
                .collect())
        })
    }

    /// Address book derived from correspondence: named senders, then named
    /// recipients, newest first, one entry per address; own addresses excluded
    pub fn list_contacts(&self, account_id: Option<&AccountId>) -> Result<Vec<WireContact>> {
        self.read(|c| {
            let cap = CONTACTS_CAP as i64;
            let mut senders = c.prepare_cached(&format!(
                "SELECT LOWER(from_addr) AS address, from_name AS name, MAX(date) AS last
                 FROM messages
                 WHERE (@accountId IS NULL OR account_id = @accountId)
                   AND from_name IS NOT NULL AND from_name != ''
                   AND LOWER(from_addr) NOT IN {OWN_ADDRESSES}
                 GROUP BY address ORDER BY last DESC LIMIT @cap"
            ))?;
            let s: Vec<(Option<String>, Option<String>)> = senders
                .query_map(rusqlite::named_params! {"@accountId": account_id, "@cap": cap}, |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            let mut recipients = c.prepare_cached(&format!(
                "SELECT LOWER(json_extract(j.value, '$.address')) AS address,
                        json_extract(j.value, '$.name') AS name, MAX(m.date) AS last
                 FROM messages m, json_each(m.to_json) j
                 WHERE (@accountId IS NULL OR m.account_id = @accountId)
                   AND json_extract(j.value, '$.name') IS NOT NULL AND json_extract(j.value, '$.name') != ''
                   AND LOWER(json_extract(j.value, '$.address')) NOT IN {OWN_ADDRESSES}
                 GROUP BY address ORDER BY last DESC LIMIT @cap"
            ))?;
            let r: Vec<(Option<String>, Option<String>)> = recipients
                .query_map(rusqlite::named_params! {"@accountId": account_id, "@cap": cap}, |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            let mut out: Vec<WireContact> = Vec::new();
            let mut seen = HashSet::new();
            for (address, name) in s.into_iter().chain(r) {
                let Some(address) = address.filter(|a| !a.is_empty()) else { continue };
                if seen.contains(&address) || out.len() >= CONTACTS_CAP {
                    continue;
                }
                seen.insert(address.clone());
                out.push(WireContact { address, name: name.unwrap_or_default() });
            }
            Ok(out)
        })
    }

    /// Every address the user has sent to or received from, with counts and
    /// the newest date, most written-to first; own addresses left out. Drafts
    /// count for nothing, and neither does spam.
    pub fn correspondents(&self) -> Result<Vec<Correspondent>> {
        self.read(|c| {
            // One row per (address, name): the name to show is the newest non-empty one
            let mut stmt = c.prepare_cached(&format!(
                "WITH own AS (SELECT LOWER(email) AS e FROM accounts),
                 out_msgs AS (
                   SELECT to_json, cc_json, date,
                          (SELECT bcc_json FROM message_bcc b WHERE b.message_id = messages.id) AS bcc_json
                     FROM messages
                    WHERE LOWER(from_addr) IN (SELECT e FROM own)
                      AND folder != 'drafts' AND state != 'draft'
                 ),
                 ev AS (
                   SELECT LOWER(from_addr) AS address, COALESCE(from_name, '') AS name, date, 0 AS sent
                     FROM messages
                    WHERE LOWER(from_addr) NOT IN (SELECT e FROM own) AND folder != 'spam'
                   UNION ALL
                   SELECT LOWER(json_extract(j.value, '$.address')), COALESCE(json_extract(j.value, '$.name'), ''), m.date, 1
                     FROM out_msgs m, json_each(m.to_json) j
                   UNION ALL
                   SELECT LOWER(json_extract(j.value, '$.address')), COALESCE(json_extract(j.value, '$.name'), ''), m.date, 1
                     FROM out_msgs m, json_each(m.cc_json) j
                   UNION ALL
                   SELECT LOWER(json_extract(j.value, '$.address')), COALESCE(json_extract(j.value, '$.name'), ''), m.date, 1
                     FROM out_msgs m, json_each(m.bcc_json) j
                    WHERE m.bcc_json IS NOT NULL
                 )
                 SELECT address, name, SUM(sent), SUM(1 - sent), MAX(date)
                   FROM ev
                  WHERE address IS NOT NULL AND address != '' AND address NOT IN (SELECT e FROM own)
                  GROUP BY address, name
                  LIMIT {CORRESPONDENT_ROWS_CAP}"
            ))?;
            let rows = stmt
                .query_map([], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?, r.get::<_, i64>(4)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(fold_correspondents(rows))
        })
    }

    pub fn unread_counts(&self) -> Result<Vec<UnreadCount>> {
        self.read(|c| {
            let mut stmt = c.prepare_cached(
                "SELECT account_id AS accountId, COUNT(*) AS inboxUnread
                   FROM messages WHERE folder = 'inbox' AND seen = 0 GROUP BY account_id",
            )?;
            let rows = stmt
                .query_map([], |r| Ok(UnreadCount { account_id: r.get(0)?, inbox_unread: r.get(1)? }))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
    }

    /// Turn a thread-level intent into the label actions it means for the
    /// messages Gmail knows about
    pub fn resolve_thread_action(&self, r: &ThreadRef, action: ThreadAction) -> Result<Vec<ResolvedAction>> {
        struct Row {
            gmail_id: RemoteId,
            folder: Folder,
            seen: bool,
            flagged: bool,
        }
        let rows: Vec<Row> = self.read(|c| {
            let mut stmt = c.prepare_cached(
                "SELECT gmail_id, folder, seen, flagged FROM messages
                 WHERE account_id = ? AND thread_key = ? AND gmail_id IS NOT NULL",
            )?;
            let rows = stmt
                .query_map((&r.account_id, &r.thread_key), |row| {
                    Ok(Row {
                        gmail_id: row.get(0)?,
                        folder: row.get(1)?,
                        seen: row.get(2)?,
                        flagged: row.get(3)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })?;
        if rows.is_empty() {
            return Ok(Vec::new());
        }
        let ids = |pick: &dyn Fn(&Row) -> bool| -> Vec<RemoteId> {
            rows.iter().filter(|r| pick(r)).map(|r| r.gmail_id.clone()).collect()
        };
        let non_empty = |action: MailAction, value: Option<bool>, gmail_ids: Vec<RemoteId>| {
            if gmail_ids.is_empty() {
                Vec::new()
            } else {
                vec![ResolvedAction { action, value, gmail_ids }]
            }
        };
        Ok(match action {
            ThreadAction::ToggleArchive => {
                if rows.iter().any(|r| r.folder == Folder::Inbox) {
                    non_empty(MailAction::Archive, None, ids(&|r| r.folder == Folder::Inbox))
                } else {
                    non_empty(MailAction::Unarchive, None, ids(&|r| r.folder == Folder::Archive))
                }
            }
            ThreadAction::Archive => non_empty(MailAction::Archive, None, ids(&|r| r.folder == Folder::Inbox)),
            ThreadAction::ToggleFlagged => {
                let any_flagged = rows.iter().any(|r| r.flagged);
                non_empty(MailAction::Flagged, Some(!any_flagged), ids(&|_| true))
            }
            ThreadAction::ToggleSeen => {
                let any_unseen = rows.iter().any(|r| !r.seen);
                non_empty(MailAction::Seen, Some(any_unseen), ids(&|_| true))
            }
            ThreadAction::MarkSeen => non_empty(MailAction::Seen, Some(true), ids(&|r| !r.seen)),
            ThreadAction::Trash | ThreadAction::Spam | ThreadAction::Inbox => {
                let a = match action {
                    ThreadAction::Trash => MailAction::Trash,
                    ThreadAction::Spam => MailAction::Spam,
                    _ => MailAction::Inbox,
                };
                non_empty(a, None, ids(&|r| !matches!(r.folder, Folder::Sent | Folder::Drafts)))
            }
        })
    }
}
