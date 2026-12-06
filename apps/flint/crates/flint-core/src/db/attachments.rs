//! Attachment metadata: one `attachments` row per part, keyed to its message
//! row, and `messages.att_count` (NULL until the parts are known, then how
//! many are offered as files) for lists and the background fill.

use super::messages::{decode_html_of, strings};
use super::Db;
use crate::attachments::mark_inline;
use crate::types::{AccountId, Attachment, RemoteId, ThreadKey};
use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::HashMap;

/// Replace a message's attachments. Which parts are inline is settled
/// against its stored HTML when it has one (exact), else the parser's guess
/// stands until the body arrives.
pub(crate) fn write_attachments(c: &Connection, message_id: i64, list: &[Attachment]) -> Result<()> {
    let mut list = list.to_vec();
    if list.iter().any(|a| a.content_id.is_some()) {
        if let Some(html) = decode_html_of(c, message_id)? {
            mark_inline(&mut list, Some(&html));
        }
    }
    c.prepare_cached("DELETE FROM attachments WHERE message_id = ?")?.execute([message_id])?;
    let mut insert = c.prepare_cached(
        "INSERT INTO attachments (message_id, idx, part_id, filename, mime_type, size, content_id, disposition, inline, fetch_id, encoding)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )?;
    for (i, a) in list.iter().enumerate() {
        insert.execute(params![
            message_id,
            i as i64,
            a.part_id,
            a.filename,
            a.mime_type,
            i64::try_from(a.size).unwrap_or(i64::MAX),
            a.content_id,
            a.disposition,
            a.inline as i64,
            a.fetch_id,
            a.encoding
        ])?;
    }
    let files = list.iter().filter(|a| !a.inline).count() as i64;
    c.prepare_cached("UPDATE messages SET att_count = ? WHERE id = ?")?.execute(params![files, message_id])?;
    Ok(())
}

fn attachment_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<(i64, Attachment)> {
    Ok((
        r.get(0)?,
        Attachment {
            idx: r.get(1)?,
            part_id: r.get(2)?,
            filename: r.get(3)?,
            mime_type: r.get(4)?,
            size: r.get::<_, i64>(5)?.max(0) as u64,
            content_id: r.get(6)?,
            disposition: r.get(7)?,
            inline: r.get::<_, i64>(8)? != 0,
            fetch_id: r.get(9)?,
            encoding: r.get(10)?,
        },
    ))
}

const ATT_COLS: &str = "message_id, idx, part_id, filename, mime_type, size, content_id, disposition, inline, fetch_id, encoding";

/// Attachments of these message rows, in order, by row id
pub(crate) fn attachments_of(c: &Connection, ids: &[i64]) -> Result<HashMap<i64, Vec<Attachment>>> {
    let mut out: HashMap<i64, Vec<Attachment>> = HashMap::new();
    let mut stmt = c.prepare_cached(&format!("SELECT {ATT_COLS} FROM attachments WHERE message_id = ? ORDER BY idx"))?;
    for id in ids {
        let rows = stmt.query_map([id], attachment_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
        if !rows.is_empty() {
            out.insert(*id, rows.into_iter().map(|(_, a)| a).collect());
        }
    }
    Ok(out)
}

fn row_id(c: &Connection, account_id: &AccountId, gmail_id: &RemoteId) -> Result<Option<i64>> {
    Ok(c.prepare_cached("SELECT id FROM messages WHERE account_id = ? AND gmail_id = ?")?
        .query_row((account_id, gmail_id), |r| r.get(0))
        .optional()?)
}

impl Db {
    /// Record a message's attachments (the background fill, or ids refreshed
    /// for a download). False when no such message is stored.
    pub fn set_attachments(&self, account_id: &AccountId, gmail_id: &RemoteId, list: &[Attachment]) -> Result<bool> {
        self.write_tx(|tx| {
            let Some(id) = row_id(tx, account_id, gmail_id)? else { return Ok(false) };
            write_attachments(tx, id, list)?;
            Ok(true)
        })
    }

    /// The server had nothing to say about a message's parts (gone, or not
    /// locatable): count it as having none rather than asking forever
    pub fn mark_attachments_none(&self, account_id: &AccountId, gmail_id: &RemoteId) -> Result<()> {
        self.write(|c| {
            c.prepare_cached("UPDATE messages SET att_count = 0 WHERE account_id = ? AND gmail_id = ? AND att_count IS NULL")?
                .execute((account_id, gmail_id))?;
            Ok(())
        })
    }

    /// One message's attachments, in order
    pub fn message_attachments(&self, account_id: &AccountId, gmail_id: &RemoteId) -> Result<Vec<Attachment>> {
        self.read(|c| {
            let Some(id) = row_id(c, account_id, gmail_id)? else { return Ok(Vec::new()) };
            Ok(attachments_of(c, &[id])?.remove(&id).unwrap_or_default())
        })
    }

    /// Synced messages with a body whose attachments are not known yet
    /// (mail without a body gets them with it, from the body fill)
    pub fn count_unknown_attachments(&self, account_id: &AccountId) -> Result<i64> {
        self.read(|c| {
            Ok(c.prepare_cached(
                "SELECT COUNT(*) FROM messages
                 WHERE account_id = ? AND att_count IS NULL AND gmail_id IS NOT NULL AND body_state = 'full'",
            )?
            .query_row([account_id], |r| r.get(0))?)
        })
    }

    /// Gmail ids of those, newest first
    pub fn list_unknown_attachment_ids(&self, account_id: &AccountId, limit: usize) -> Result<Vec<String>> {
        self.read(|c| {
            strings(
                c,
                "SELECT gmail_id FROM messages
                 WHERE account_id = ? AND att_count IS NULL AND gmail_id IS NOT NULL AND body_state = 'full'
                 ORDER BY date DESC LIMIT ?",
                params![account_id, limit as i64],
            )
        })
    }

    /// Gmail ids in one conversation whose attachments are not known yet
    pub fn list_unknown_attachment_ids_in_thread(&self, account_id: &AccountId, thread_key: &ThreadKey) -> Result<Vec<String>> {
        self.read(|c| {
            strings(
                c,
                "SELECT gmail_id FROM messages
                 WHERE account_id = ? AND thread_key = ? AND att_count IS NULL AND gmail_id IS NOT NULL",
                (account_id, thread_key),
            )
        })
    }
}
