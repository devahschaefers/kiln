//! Tables behind IMAP accounts (see `crate::imap`): each account's server
//! settings, its mailboxes, and the location map from a message's stable key
//! (the `gmail_id` the rest of the store uses) to the (mailbox, UID) copies
//! that hold it on the server. UIDs change when a message moves; keys don't.

use super::Db;
use crate::imap::mailboxes::Role;
use crate::types::{AccountId, MsgIdHeader, Provider, ThreadKey};
use anyhow::Result;
use std::collections::HashMap;
use rusqlite::{params, Connection, OptionalExtension};

pub(crate) const IMAP_DDL: &str = "
CREATE TABLE IF NOT EXISTS imap_accounts (
  account_id TEXT PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
  config TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS imap_mailboxes (
  account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  name TEXT NOT NULL,
  role TEXT NOT NULL,
  uidvalidity INTEGER NOT NULL DEFAULT 0,
  uidnext INTEGER NOT NULL DEFAULT 0,
  modseq INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (account_id, name)
);
CREATE TABLE IF NOT EXISTS imap_uids (
  account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  mailbox TEXT NOT NULL,
  uid INTEGER NOT NULL,
  msg_key TEXT NOT NULL,
  flags INTEGER NOT NULL DEFAULT 0,
  date INTEGER NOT NULL DEFAULT 0,
  size INTEGER NOT NULL DEFAULT 0,
  announced INTEGER NOT NULL DEFAULT 1,
  PRIMARY KEY (account_id, mailbox, uid)
);
CREATE INDEX IF NOT EXISTS idx_imap_uids_key ON imap_uids(account_id, msg_key);
";

/// One mailbox as last seen on the server
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImapMailboxRow {
    pub name: String,
    pub role: Role,
    pub uidvalidity: u32,
    pub uidnext: u32,
    pub modseq: u64,
}

/// One server copy of a message
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImapCopy {
    pub mailbox: String,
    pub uid: u32,
    pub key: String,
    /// `crate::imap::mailboxes::flag` bits
    pub flags: u8,
    pub date: i64,
    pub size: u32,
    /// false: first seen by a delta scan and not yet in `messages`, so the
    /// next delta reports it as added (true: backfill's job, or already known)
    pub announced: bool,
}

/// A copy plus its mailbox's role
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImapCopyRole {
    pub key: String,
    pub role: Role,
    pub flags: u8,
    pub announced: bool,
}

fn copy_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<ImapCopy> {
    Ok(ImapCopy {
        mailbox: r.get(0)?,
        uid: r.get::<_, i64>(1)? as u32,
        key: r.get(2)?,
        flags: r.get::<_, i64>(3)? as u8,
        date: r.get(4)?,
        size: r.get::<_, i64>(5)? as u32,
        announced: r.get::<_, i64>(6)? != 0,
    })
}

const COPY_COLS: &str = "mailbox, uid, msg_key, flags, date, size, announced";

fn insert_copy(c: &Connection, account_id: &AccountId, x: &ImapCopy) -> rusqlite::Result<()> {
    c.prepare_cached(
        "INSERT INTO imap_uids (account_id, mailbox, uid, msg_key, flags, date, size, announced)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT(account_id, mailbox, uid) DO UPDATE SET
           msg_key = excluded.msg_key, flags = excluded.flags, date = excluded.date, size = excluded.size",
    )?
    .execute(params![account_id, x.mailbox, x.uid as i64, x.key, x.flags as i64, x.date, x.size as i64, x.announced as i64])?;
    Ok(())
}

/// What one mailbox scan changed, applied in one transaction
#[derive(Debug, Default)]
pub struct ImapScanResult {
    pub removed: Vec<u32>,
    pub flags: Vec<(u32, u8)>,
    pub added: Vec<ImapCopy>,
    /// Forget every copy in the mailbox first (UIDVALIDITY changed)
    pub reset: bool,
}

impl Db {
    pub fn set_account_provider(&self, account_id: &AccountId, provider: Provider) -> Result<()> {
        self.write(|c| {
            c.execute("UPDATE accounts SET provider = ? WHERE id = ?", params![provider, account_id])?;
            Ok(())
        })
    }

    pub fn account_provider(&self, account_id: &AccountId) -> Result<Option<Provider>> {
        self.read(|c| {
            Ok(c.query_row("SELECT provider FROM accounts WHERE id = ?", [account_id], |r| r.get(0)).optional()?)
        })
    }

    /// The account's server settings (JSON, see `crate::imap::ImapConfig`)
    pub fn set_imap_config(&self, account_id: &AccountId, json: &str) -> Result<()> {
        self.write(|c| {
            c.execute(
                "INSERT INTO imap_accounts (account_id, config) VALUES (?, ?)
                 ON CONFLICT(account_id) DO UPDATE SET config = excluded.config",
                params![account_id, json],
            )?;
            Ok(())
        })
    }

    pub fn imap_config(&self, account_id: &AccountId) -> Result<Option<String>> {
        self.read(|c| {
            Ok(c.query_row("SELECT config FROM imap_accounts WHERE account_id = ?", [account_id], |r| r.get(0))
                .optional()?)
        })
    }

    pub fn imap_mailboxes(&self, account_id: &AccountId) -> Result<Vec<ImapMailboxRow>> {
        self.read(|c| {
            let mut stmt = c.prepare_cached(
                "SELECT name, role, uidvalidity, uidnext, modseq FROM imap_mailboxes WHERE account_id = ? ORDER BY name",
            )?;
            let rows = stmt
                .query_map([account_id], |r| {
                    Ok(ImapMailboxRow {
                        name: r.get(0)?,
                        role: r.get(1)?,
                        uidvalidity: r.get::<_, i64>(2)? as u32,
                        uidnext: r.get::<_, i64>(3)? as u32,
                        modseq: r.get::<_, i64>(4)? as u64,
                    })
                })?
                .collect::<rusqlite::Result<_>>()?;
            Ok(rows)
        })
    }

    /// Insert or update a mailbox row (role and sync state)
    pub fn put_imap_mailbox(&self, account_id: &AccountId, m: &ImapMailboxRow) -> Result<()> {
        self.write(|c| {
            c.execute(
                "INSERT INTO imap_mailboxes (account_id, name, role, uidvalidity, uidnext, modseq) VALUES (?, ?, ?, ?, ?, ?)
                 ON CONFLICT(account_id, name) DO UPDATE SET role = excluded.role, uidvalidity = excluded.uidvalidity,
                   uidnext = excluded.uidnext, modseq = excluded.modseq",
                params![account_id, m.name, m.role, m.uidvalidity as i64, m.uidnext as i64, m.modseq as i64],
            )?;
            Ok(())
        })
    }

    /// Forget a mailbox that no longer exists, with every copy in it
    pub fn drop_imap_mailbox(&self, account_id: &AccountId, name: &str) -> Result<()> {
        self.write_tx(|tx| {
            tx.execute("DELETE FROM imap_uids WHERE account_id = ? AND mailbox = ?", params![account_id, name])?;
            tx.execute("DELETE FROM imap_mailboxes WHERE account_id = ? AND name = ?", params![account_id, name])?;
            Ok(())
        })
    }

    /// uid → (key, flags) for one mailbox
    pub fn imap_uids_in(&self, account_id: &AccountId, mailbox: &str) -> Result<Vec<(u32, String, u8)>> {
        self.read(|c| {
            let mut stmt =
                c.prepare_cached("SELECT uid, msg_key, flags FROM imap_uids WHERE account_id = ? AND mailbox = ?")?;
            let rows = stmt
                .query_map(params![account_id, mailbox], |r| {
                    Ok((r.get::<_, i64>(0)? as u32, r.get(1)?, r.get::<_, i64>(2)? as u8))
                })?
                .collect::<rusqlite::Result<_>>()?;
            Ok(rows)
        })
    }

    /// Every UID known in a mailbox → its message's key and date
    pub fn imap_keys_in(&self, account_id: &AccountId, mailbox: &str) -> Result<HashMap<u32, (String, i64)>> {
        self.read(|c| {
            let mut stmt = c.prepare_cached("SELECT uid, msg_key, date FROM imap_uids WHERE account_id = ? AND mailbox = ?")?;
            let rows = stmt
                .query_map(params![account_id, mailbox], |r| Ok((r.get::<_, i64>(0)? as u32, (r.get(1)?, r.get(2)?))))?
                .collect::<rusqlite::Result<_>>()?;
            Ok(rows)
        })
    }

    /// Apply one mailbox scan and record the mailbox's new sync state
    pub fn apply_imap_scan(&self, account_id: &AccountId, mailbox: &ImapMailboxRow, scan: &ImapScanResult) -> Result<()> {
        self.write_tx(|tx| {
            if scan.reset {
                tx.execute("DELETE FROM imap_uids WHERE account_id = ? AND mailbox = ?", params![account_id, mailbox.name])?;
            }
            {
                let mut del = tx.prepare_cached("DELETE FROM imap_uids WHERE account_id = ? AND mailbox = ? AND uid = ?")?;
                for uid in &scan.removed {
                    del.execute(params![account_id, mailbox.name, *uid as i64])?;
                }
                let mut upd =
                    tx.prepare_cached("UPDATE imap_uids SET flags = ? WHERE account_id = ? AND mailbox = ? AND uid = ?")?;
                for (uid, flags) in &scan.flags {
                    upd.execute(params![*flags as i64, account_id, mailbox.name, *uid as i64])?;
                }
            }
            for x in &scan.added {
                insert_copy(tx, account_id, x)?;
            }
            tx.execute(
                "INSERT INTO imap_mailboxes (account_id, name, role, uidvalidity, uidnext, modseq) VALUES (?, ?, ?, ?, ?, ?)
                 ON CONFLICT(account_id, name) DO UPDATE SET role = excluded.role, uidvalidity = excluded.uidvalidity,
                   uidnext = excluded.uidnext, modseq = excluded.modseq",
                params![
                    account_id,
                    mailbox.name,
                    mailbox.role,
                    mailbox.uidvalidity as i64,
                    mailbox.uidnext as i64,
                    mailbox.modseq as i64
                ],
            )?;
            Ok(())
        })
    }

    pub fn insert_imap_copies(&self, account_id: &AccountId, copies: &[ImapCopy]) -> Result<()> {
        self.write_tx(|tx| {
            for x in copies {
                insert_copy(tx, account_id, x)?;
            }
            Ok(())
        })
    }

    pub fn remove_imap_copies(&self, account_id: &AccountId, mailbox: &str, uids: &[u32]) -> Result<()> {
        self.write_tx(|tx| {
            let mut del = tx.prepare_cached("DELETE FROM imap_uids WHERE account_id = ? AND mailbox = ? AND uid = ?")?;
            for uid in uids {
                del.execute(params![account_id, mailbox, *uid as i64])?;
            }
            Ok(())
        })
    }

    pub fn set_imap_flags(&self, account_id: &AccountId, mailbox: &str, uids: &[(u32, u8)]) -> Result<()> {
        self.write_tx(|tx| {
            let mut upd =
                tx.prepare_cached("UPDATE imap_uids SET flags = ? WHERE account_id = ? AND mailbox = ? AND uid = ?")?;
            for (uid, flags) in uids {
                upd.execute(params![*flags as i64, account_id, mailbox, *uid as i64])?;
            }
            Ok(())
        })
    }

    /// Every server copy of one message
    pub fn imap_copies(&self, account_id: &AccountId, key: &str) -> Result<Vec<ImapCopy>> {
        self.read(|c| {
            let mut stmt = c.prepare_cached(&format!(
                "SELECT {COPY_COLS} FROM imap_uids WHERE account_id = ? AND msg_key = ? ORDER BY mailbox, uid"
            ))?;
            let rows = stmt.query_map(params![account_id, key], copy_row)?.collect::<rusqlite::Result<_>>()?;
            Ok(rows)
        })
    }

    /// Every copy with its mailbox's role (delta and label input)
    pub fn imap_all_copies(&self, account_id: &AccountId) -> Result<Vec<ImapCopyRole>> {
        self.read(|c| {
            let mut stmt = c.prepare_cached(
                "SELECT u.msg_key, m.role, u.flags, u.announced FROM imap_uids u
                 JOIN imap_mailboxes m ON m.account_id = u.account_id AND m.name = u.mailbox
                 WHERE u.account_id = ?",
            )?;
            let rows = stmt
                .query_map([account_id], |r| {
                    Ok(ImapCopyRole {
                        key: r.get(0)?,
                        role: r.get(1)?,
                        flags: r.get::<_, i64>(2)? as u8,
                        announced: r.get::<_, i64>(3)? != 0,
                    })
                })?
                .collect::<rusqlite::Result<_>>()?;
            Ok(rows)
        })
    }

    /// Message keys newest first, keyset-paged on (newest copy date, key)
    pub fn imap_key_page(&self, account_id: &AccountId, after: Option<(i64, &str)>, limit: usize) -> Result<Vec<(String, i64)>> {
        let (d, k) = after.unwrap_or((i64::MAX, ""));
        self.read(|c| {
            let mut stmt = c.prepare_cached(
                "SELECT msg_key, MAX(date) AS d FROM imap_uids WHERE account_id = ?1 GROUP BY msg_key
                 HAVING d < ?2 OR (d = ?2 AND msg_key > ?3)
                 ORDER BY d DESC, msg_key LIMIT ?4",
            )?;
            let rows = stmt
                .query_map(params![account_id, d, k, limit as i64], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            Ok(rows)
        })
    }

    pub fn mark_imap_announced(&self, account_id: &AccountId, keys: &[String]) -> Result<()> {
        self.write_tx(|tx| {
            let mut upd = tx.prepare_cached("UPDATE imap_uids SET announced = 1 WHERE account_id = ? AND msg_key = ?")?;
            for k in keys {
                upd.execute(params![account_id, k])?;
            }
            Ok(())
        })
    }

    /// The conversation a message (by Message-ID header) belongs to, if we hold it
    pub fn thread_of_hdr(&self, account_id: &AccountId, hdr: &MsgIdHeader) -> Result<Option<ThreadKey>> {
        self.read(|c| {
            Ok(c.prepare_cached("SELECT thread_id FROM messages WHERE account_id = ? AND message_id_hdr = ?")?
                .query_row(params![account_id, hdr], |r| r.get::<_, Option<ThreadKey>>(0))
                .optional()?
                .flatten())
        })
    }

    /// Gmail ids (message keys) with an outbox action still owed to the server
    pub fn ids_with_pending_actions(&self, account_id: &AccountId) -> Result<std::collections::HashSet<String>> {
        let mut out = std::collections::HashSet::new();
        for op in self.list_ops()? {
            if let (true, super::OpPayload::Action { gmail_ids, .. }) = (op.account_id == *account_id, op.payload) {
                out.extend(gmail_ids.into_iter().map(String::from));
            }
        }
        Ok(out)
    }
}
