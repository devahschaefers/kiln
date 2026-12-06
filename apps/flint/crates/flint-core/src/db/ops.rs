//! The persisted outbox queue. Payloads are JSON with stable keys (`gmailIds`,
//! `action`, `value`, `messageIdHdr`, `gmailDraftId`, `gmailId`), since
//! operations already queued in the database must still drain.

use super::Db;
use crate::types::{AccountId, DraftId, MailAction, MsgIdHeader, OpId, OpKind, OpState, RemoteId, WireOp};
use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

/// What an op is to do. Each kind has its own JSON payload in `ops.payload`,
/// with keys and key order exactly as the TS app wrote them (see the serde
/// shapes below), so ops queued by any build still drain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpPayload {
    /// `{"gmailIds":[..],"action":"archive","value":null}`
    Action { gmail_ids: Vec<RemoteId>, action: MailAction, value: Option<bool> },
    /// `{"messageIdHdr":".."}`
    Send { message_id_hdr: MsgIdHeader },
    /// `{"messageIdHdr":".."}`
    DraftPut { message_id_hdr: MsgIdHeader },
    /// `{"messageIdHdr":"..","gmailDraftId":..,"gmailId":..}`, the first key
    /// left out when absent (a send cleaning up the draft it grew out of)
    DraftDelete { message_id_hdr: Option<MsgIdHeader>, gmail_draft_id: Option<DraftId>, gmail_id: Option<RemoteId> },
}

#[derive(Serialize, Deserialize)]
struct ActionJson {
    #[serde(rename = "gmailIds", default)]
    gmail_ids: Vec<RemoteId>,
    action: MailAction,
    #[serde(default)]
    value: Option<bool>,
}

#[derive(Serialize, Deserialize)]
struct HdrJson {
    #[serde(rename = "messageIdHdr")]
    message_id_hdr: MsgIdHeader,
}

#[derive(Serialize, Deserialize)]
struct DraftDeleteJson {
    #[serde(rename = "messageIdHdr", default, skip_serializing_if = "Option::is_none")]
    message_id_hdr: Option<MsgIdHeader>,
    #[serde(rename = "gmailDraftId", default)]
    gmail_draft_id: Option<DraftId>,
    #[serde(rename = "gmailId", default)]
    gmail_id: Option<RemoteId>,
}

impl OpPayload {
    pub fn kind(&self) -> OpKind {
        match self {
            OpPayload::Action { .. } => OpKind::Action,
            OpPayload::Send { .. } => OpKind::Send,
            OpPayload::DraftPut { .. } => OpKind::DraftPut,
            OpPayload::DraftDelete { .. } => OpKind::DraftDelete,
        }
    }

    /// The message a send or draft op is about
    pub fn message_id_hdr(&self) -> Option<&MsgIdHeader> {
        match self {
            OpPayload::Send { message_id_hdr } | OpPayload::DraftPut { message_id_hdr } => Some(message_id_hdr),
            OpPayload::DraftDelete { message_id_hdr, .. } => message_id_hdr.as_ref(),
            OpPayload::Action { .. } => None,
        }
    }

    /// The stored JSON
    pub fn to_json(&self) -> String {
        let json = match self {
            OpPayload::Action { gmail_ids, action, value } => {
                serde_json::to_string(&ActionJson { gmail_ids: gmail_ids.clone(), action: *action, value: *value })
            }
            OpPayload::Send { message_id_hdr } | OpPayload::DraftPut { message_id_hdr } => {
                serde_json::to_string(&HdrJson { message_id_hdr: message_id_hdr.clone() })
            }
            OpPayload::DraftDelete { message_id_hdr, gmail_draft_id, gmail_id } => serde_json::to_string(&DraftDeleteJson {
                message_id_hdr: message_id_hdr.clone(),
                gmail_draft_id: gmail_draft_id.clone(),
                gmail_id: gmail_id.clone(),
            }),
        };
        json.expect("serializable")
    }

    /// Read a stored payload of this kind
    pub fn from_json(kind: OpKind, json: &str) -> serde_json::Result<OpPayload> {
        Ok(match kind {
            OpKind::Action => {
                let a: ActionJson = serde_json::from_str(json)?;
                OpPayload::Action { gmail_ids: a.gmail_ids, action: a.action, value: a.value }
            }
            OpKind::Send => OpPayload::Send { message_id_hdr: serde_json::from_str::<HdrJson>(json)?.message_id_hdr },
            OpKind::DraftPut => OpPayload::DraftPut { message_id_hdr: serde_json::from_str::<HdrJson>(json)?.message_id_hdr },
            OpKind::DraftDelete => {
                let d: DraftDeleteJson = serde_json::from_str(json)?;
                OpPayload::DraftDelete { message_id_hdr: d.message_id_hdr, gmail_draft_id: d.gmail_draft_id, gmail_id: d.gmail_id }
            }
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct OpRow {
    pub id: OpId,
    pub account_id: AccountId,
    pub payload: OpPayload,
    pub state: OpState,
    pub attempts: u32,
    pub next_attempt_at: i64,
    pub last_error: Option<String>,
    pub created_at: i64,
}

impl OpRow {
    pub fn kind(&self) -> OpKind {
        self.payload.kind()
    }

    pub fn to_wire(&self) -> WireOp {
        WireOp {
            id: self.id,
            account_id: self.account_id.clone(),
            kind: self.kind(),
            state: self.state,
            last_error: self.last_error.clone(),
        }
    }
}

const OP_COLS: &str = "id, account_id, kind, payload, state, attempts, next_attempt_at, last_error, created_at";

/// Read op rows, skipping ones this build cannot read (an unknown kind, or
/// a payload not of its kind's shape)
fn query_ops(c: &Connection, tail: &str, p: impl rusqlite::Params) -> Result<Vec<OpRow>> {
    let mut stmt = c.prepare_cached(&format!("SELECT {OP_COLS} FROM ops {tail}"))?;
    let rows = stmt
        .query_map(p, |r| {
            Ok((
                r.get::<_, OpId>(0)?,
                r.get::<_, AccountId>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, OpState>(4)?,
                r.get::<_, u32>(5)?,
                r.get::<_, i64>(6)?,
                r.get::<_, Option<String>>(7)?,
                r.get::<_, i64>(8)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows
        .into_iter()
        .filter_map(|(id, account_id, kind, payload, state, attempts, next_attempt_at, last_error, created_at)| {
            let Some(kind) = OpKind::parse(&kind) else {
                log::warn!("[db] op #{id} has unknown kind {kind:?}; ignored");
                return None;
            };
            let payload = match OpPayload::from_json(kind, &payload) {
                Ok(p) => p,
                Err(e) => {
                    log::warn!("[db] op #{id} ({kind}) has an unreadable payload ({e}); ignored");
                    return None;
                }
            };
            Some(OpRow { id, account_id, payload, state, attempts, next_attempt_at, last_error, created_at })
        })
        .collect())
}

impl Db {
    pub fn enqueue_op(&self, account_id: &AccountId, payload: &OpPayload, run_at: Option<i64>) -> Result<OpId> {
        let now = self.now();
        let json = payload.to_json();
        self.write(|c| {
            c.execute(
                "INSERT INTO ops (account_id, kind, payload, next_attempt_at, created_at) VALUES (?, ?, ?, ?, ?)",
                params![account_id, payload.kind(), json, run_at.unwrap_or(now), now],
            )?;
            Ok(OpId::new(c.last_insert_rowid()))
        })
    }

    pub fn list_ops(&self) -> Result<Vec<OpRow>> {
        self.read(|c| query_ops(c, "ORDER BY id", []))
    }

    pub fn get_op(&self, id: OpId) -> Result<Option<OpRow>> {
        self.read(|c| Ok(query_ops(c, "WHERE id = ?", [id])?.into_iter().next()))
    }

    /// Ops for one message (send/draft ops carry messageIdHdr in their payload)
    pub fn find_ops_for_message(&self, account_id: &AccountId, hdr: &MsgIdHeader) -> Result<Vec<OpRow>> {
        self.read(|c| {
            query_ops(
                c,
                "WHERE account_id = ? AND json_extract(payload, '$.messageIdHdr') = ? ORDER BY id",
                (account_id, hdr),
            )
        })
    }

    pub fn delete_op(&self, id: OpId) -> Result<()> {
        self.write(|c| {
            c.execute("DELETE FROM ops WHERE id = ?", [id])?;
            Ok(())
        })
    }

    pub fn delete_ops(&self, ids: &[OpId]) -> Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        self.write_tx(|tx| {
            let mut stmt = tx.prepare("DELETE FROM ops WHERE id = ?")?;
            for id in ids {
                stmt.execute([id])?;
            }
            Ok(())
        })
    }

    pub fn mark_op_running(&self, id: OpId) -> Result<()> {
        self.write(|c| {
            c.execute("UPDATE ops SET state = 'running' WHERE id = ?", [id])?;
            Ok(())
        })
    }

    /// A transient failure: stay pending, back off
    pub fn defer_op(&self, id: OpId, error: &str, next_attempt_at: i64) -> Result<()> {
        self.write(|c| {
            c.execute(
                "UPDATE ops SET state = 'pending', attempts = attempts + 1, last_error = ?, next_attempt_at = ? WHERE id = ?",
                params![error, next_attempt_at, id],
            )?;
            Ok(())
        })
    }

    /// A permanent failure: park until the user retries or discards
    pub fn fail_op(&self, id: OpId, error: &str) -> Result<()> {
        self.write(|c| {
            c.execute(
                "UPDATE ops SET state = 'failed', attempts = attempts + 1, last_error = ? WHERE id = ?",
                params![error, id],
            )?;
            Ok(())
        })
    }

    /// Put parked/deferred ops back on the front of the line (all when `ids` is None)
    pub fn retry_ops(&self, ids: Option<&[OpId]>) -> Result<()> {
        let now = self.now();
        match ids {
            Some(ids) => self.write_tx(|tx| {
                let mut stmt = tx.prepare(
                    "UPDATE ops SET state = 'pending', next_attempt_at = ?, last_error = NULL WHERE id = ? AND state != 'running'",
                )?;
                for id in ids {
                    stmt.execute(params![now, id])?;
                }
                Ok(())
            }),
            None => self.write(|c| {
                c.execute(
                    "UPDATE ops SET state = 'pending', next_attempt_at = ?, last_error = NULL WHERE state != 'running'",
                    [now],
                )?;
                Ok(())
            }),
        }
    }

    /// Ops that were mid-flight when the process died, now pending again
    pub fn reset_running_ops(&self) -> Result<Vec<OpRow>> {
        self.write_tx(|tx| {
            let rows = query_ops(tx, "WHERE state = 'running'", [])?;
            tx.execute("UPDATE ops SET state = 'pending' WHERE state = 'running'", [])?;
            Ok(rows)
        })
    }

    /// Does this op still exist? (test aid)
    pub fn has_op(&self, id: OpId) -> Result<bool> {
        self.read(|c| Ok(c.query_row("SELECT 1 FROM ops WHERE id = ?", [id], |_| Ok(())).optional()?.is_some()))
    }
}
