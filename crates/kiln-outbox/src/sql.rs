//! The ops table and the statements the queue runs on it.
//!
//! The table belongs to the app: it embeds [`Table::ddl`] in its own schema
//! (and migrations), so there is no second schema marker in its database.
//! Every statement here takes the app's connection or transaction, so the
//! app keeps its own writer, readers and locking.

use kiln_sqlite::rusqlite::types::{FromSql, FromSqlResult, ToSql, ToSqlOutput, ValueRef};
use kiln_sqlite::rusqlite::{self, params, Connection, OptionalExtension, Params, Transaction};

/// Where an app keeps its ops: the table, and the column that scopes each op
/// (an account, say), optionally a foreign key to the scope's own table
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Table {
    pub name: &'static str,
    /// The scope column (TEXT NOT NULL)
    pub scope: &'static str,
    /// `REFERENCES` target for the scope column, with its actions, e.g.
    /// `accounts(id) ON DELETE CASCADE`
    pub scope_references: Option<&'static str>,
}

/// An op's lifecycle state (`<table>.state`)
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum State {
    /// Waiting for `next_attempt_at` (deferred ops too)
    Pending,
    /// Being executed now (or the process died while it was)
    Running,
    /// Parked after a permanent failure until retried or discarded
    Failed,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            State::Pending => "pending",
            State::Running => "running",
            State::Failed => "failed",
        }
    }

    pub fn parse(s: &str) -> Option<State> {
        match s {
            "pending" => Some(State::Pending),
            "running" => Some(State::Running),
            "failed" => Some(State::Failed),
            _ => None,
        }
    }
}

impl ToSql for State {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        Ok(ToSqlOutput::from(self.as_str()))
    }
}

/// Unknown text reads as `Pending` (a newer build's state is retried, not lost)
impl FromSql for State {
    fn column_result(v: ValueRef<'_>) -> FromSqlResult<Self> {
        Ok(State::parse(v.as_str()?).unwrap_or(State::Pending))
    }
}

/// One stored op, as the table holds it (the kind and payload as text)
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Op {
    pub id: i64,
    pub scope: String,
    pub kind: String,
    pub payload: String,
    pub state: State,
    pub attempts: u32,
    pub next_attempt_at: i64,
    pub last_error: Option<String>,
    pub created_at: i64,
}

/// Column positions in [`Table::select`] rows
pub mod col {
    pub const ID: usize = 0;
    pub const SCOPE: usize = 1;
    pub const KIND: usize = 2;
    pub const PAYLOAD: usize = 3;
    pub const STATE: usize = 4;
    pub const ATTEMPTS: usize = 5;
    pub const NEXT_ATTEMPT_AT: usize = 6;
    pub const LAST_ERROR: usize = 7;
    pub const CREATED_AT: usize = 8;
}

impl Op {
    /// An op from a [`Table::select`] row
    pub fn from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Op> {
        Ok(Op {
            id: r.get(col::ID)?,
            scope: r.get(col::SCOPE)?,
            kind: r.get(col::KIND)?,
            payload: r.get(col::PAYLOAD)?,
            state: r.get(col::STATE)?,
            attempts: r.get(col::ATTEMPTS)?,
            next_attempt_at: r.get(col::NEXT_ATTEMPT_AT)?,
            last_error: r.get(col::LAST_ERROR)?,
            created_at: r.get(col::CREATED_AT)?,
        })
    }
}

impl Table {
    /// `CREATE TABLE IF NOT EXISTS` for the table and its due index
    /// (`idx_<name>_due`), for the app's schema. Its text is fixed: the
    /// schema an existing database holds must not change.
    pub fn ddl(&self) -> String {
        let scope_ref = match self.scope_references {
            Some(r) => format!(" REFERENCES {r}"),
            None => String::new(),
        };
        format!(
            "
CREATE TABLE IF NOT EXISTS {name} (
  id INTEGER PRIMARY KEY,
  {scope} TEXT NOT NULL{scope_ref},
  kind TEXT NOT NULL,
  payload TEXT NOT NULL,
  state TEXT NOT NULL DEFAULT 'pending',
  attempts INTEGER NOT NULL DEFAULT 0,
  next_attempt_at INTEGER NOT NULL,
  last_error TEXT,
  created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_{name}_due ON {name}(state, next_attempt_at);
",
            name = self.name,
            scope = self.scope,
        )
    }

    /// The columns [`Table::select`] reads, in [`col`] order
    pub fn columns(&self) -> String {
        format!("id, {}, kind, payload, state, attempts, next_attempt_at, last_error, created_at", self.scope)
    }

    /// Queue an op, due at `run_at`; its id
    pub fn enqueue(
        &self,
        c: &Connection,
        scope: &dyn ToSql,
        kind: &dyn ToSql,
        payload: &str,
        run_at: i64,
        now: i64,
    ) -> rusqlite::Result<i64> {
        c.execute(
            &format!(
                "INSERT INTO {} ({}, kind, payload, next_attempt_at, created_at) VALUES (?, ?, ?, ?, ?)",
                self.name, self.scope
            ),
            params![scope, kind, payload, run_at, now],
        )?;
        Ok(c.last_insert_rowid())
    }

    /// `SELECT <columns> FROM <table> <tail>`, each row through `f` (rows
    /// in [`col`] order; [`Op::from_row`] reads one whole). The statement is
    /// cached on the connection.
    pub fn select<T>(
        &self,
        c: &Connection,
        tail: &str,
        p: impl Params,
        f: impl FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
    ) -> rusqlite::Result<Vec<T>> {
        let mut stmt = c.prepare_cached(&format!("SELECT {} FROM {} {tail}", self.columns(), self.name))?;
        let rows = stmt.query_map(p, f)?.collect();
        rows
    }

    /// Every op, oldest first
    pub fn list(&self, c: &Connection) -> rusqlite::Result<Vec<Op>> {
        self.select(c, "ORDER BY id", [], Op::from_row)
    }

    /// Done or dropped: the op goes
    pub fn delete(&self, c: &Connection, id: i64) -> rusqlite::Result<()> {
        c.execute(&format!("DELETE FROM {} WHERE id = ?", self.name), [id])?;
        Ok(())
    }

    pub fn delete_many(&self, tx: &Transaction<'_>, ids: impl IntoIterator<Item = i64>) -> rusqlite::Result<()> {
        let mut stmt = tx.prepare(&format!("DELETE FROM {} WHERE id = ?", self.name))?;
        for id in ids {
            stmt.execute([id])?;
        }
        Ok(())
    }

    pub fn mark_running(&self, c: &Connection, id: i64) -> rusqlite::Result<()> {
        c.execute(&format!("UPDATE {} SET state = 'running' WHERE id = ?", self.name), [id])?;
        Ok(())
    }

    /// A transient failure: pending again, one more attempt, due at `next_attempt_at`
    pub fn defer(&self, c: &Connection, id: i64, error: &str, next_attempt_at: i64) -> rusqlite::Result<()> {
        c.execute(
            &format!(
                "UPDATE {} SET state = 'pending', attempts = attempts + 1, last_error = ?, next_attempt_at = ? WHERE id = ?",
                self.name
            ),
            params![error, next_attempt_at, id],
        )?;
        Ok(())
    }

    /// A permanent failure: parked until retried or discarded
    pub fn fail(&self, c: &Connection, id: i64, error: &str) -> rusqlite::Result<()> {
        c.execute(
            &format!("UPDATE {} SET state = 'failed', attempts = attempts + 1, last_error = ? WHERE id = ?", self.name),
            params![error, id],
        )?;
        Ok(())
    }

    /// Put these parked or deferred ops back on the front of the line (a
    /// running op is left alone)
    pub fn retry(&self, tx: &Transaction<'_>, ids: impl IntoIterator<Item = i64>, now: i64) -> rusqlite::Result<()> {
        let mut stmt = tx.prepare(&format!(
            "UPDATE {} SET state = 'pending', next_attempt_at = ?, last_error = NULL WHERE id = ? AND state != 'running'",
            self.name
        ))?;
        for id in ids {
            stmt.execute(params![now, id])?;
        }
        Ok(())
    }

    /// [`Table::retry`] for every op that isn't running
    pub fn retry_all(&self, c: &Connection, now: i64) -> rusqlite::Result<()> {
        c.execute(
            &format!(
                "UPDATE {} SET state = 'pending', next_attempt_at = ?, last_error = NULL WHERE state != 'running'",
                self.name
            ),
            [now],
        )?;
        Ok(())
    }

    /// Ops that were mid-flight when the process died, read through `f` and
    /// then pending again (at startup, before the first drain)
    pub fn reset_running<T>(
        &self,
        tx: &Transaction<'_>,
        f: impl FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
    ) -> rusqlite::Result<Vec<T>> {
        let rows = self.select(tx, "WHERE state = 'running'", [], f)?;
        tx.execute(&format!("UPDATE {} SET state = 'pending' WHERE state = 'running'", self.name), [])?;
        Ok(rows)
    }

    /// Does this op still exist?
    pub fn exists(&self, c: &Connection, id: i64) -> rusqlite::Result<bool> {
        Ok(c.query_row(&format!("SELECT 1 FROM {} WHERE id = ?", self.name), [id], |_| Ok(()))
            .optional()?
            .is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OPS: Table = Table { name: "ops", scope: "account_id", scope_references: None };

    fn db() -> Connection {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch(&OPS.ddl()).unwrap();
        c
    }

    #[test]
    fn the_queue_statements_move_an_op_through_its_states() {
        let mut c = db();
        let a = OPS.enqueue(&c, &"acct", &"send", "{}", 100, 50).unwrap();
        let b = OPS.enqueue(&c, &"acct", &"action", "{\"x\":1}", 50, 50).unwrap();
        let ops = OPS.list(&c).unwrap();
        assert_eq!(ops.iter().map(|o| o.id).collect::<Vec<_>>(), [a, b]);
        assert_eq!(
            ops[0],
            Op {
                id: a,
                scope: "acct".into(),
                kind: "send".into(),
                payload: "{}".into(),
                state: State::Pending,
                attempts: 0,
                next_attempt_at: 100,
                last_error: None,
                created_at: 50,
            }
        );

        OPS.mark_running(&c, a).unwrap();
        OPS.defer(&c, a, "503", 200).unwrap();
        let op = &OPS.list(&c).unwrap()[0];
        assert_eq!((op.state, op.attempts, op.next_attempt_at, op.last_error.as_deref()), (State::Pending, 1, 200, Some("503")));

        OPS.fail(&c, a, "400").unwrap();
        let op = &OPS.list(&c).unwrap()[0];
        assert_eq!((op.state, op.attempts, op.next_attempt_at, op.last_error.as_deref()), (State::Failed, 2, 200, Some("400")));

        // Retry leaves a running op alone
        OPS.mark_running(&c, b).unwrap();
        let tx = c.transaction().unwrap();
        OPS.retry(&tx, [a, b], 300).unwrap();
        tx.commit().unwrap();
        let ops = OPS.list(&c).unwrap();
        assert_eq!((ops[0].state, ops[0].next_attempt_at, ops[0].last_error.as_deref()), (State::Pending, 300, None));
        assert_eq!(ops[1].state, State::Running);

        // Startup: running ops come back pending
        let tx = c.transaction().unwrap();
        let was = OPS.reset_running(&tx, Op::from_row).unwrap();
        tx.commit().unwrap();
        assert_eq!(was.iter().map(|o| (o.id, o.state)).collect::<Vec<_>>(), [(b, State::Running)]);
        assert!(OPS.list(&c).unwrap().iter().all(|o| o.state == State::Pending));

        OPS.fail(&c, b, "x").unwrap();
        OPS.retry_all(&c, 400).unwrap();
        assert!(OPS.list(&c).unwrap().iter().all(|o| o.state == State::Pending && o.next_attempt_at == 400));

        assert!(OPS.exists(&c, a).unwrap());
        OPS.delete(&c, a).unwrap();
        assert!(!OPS.exists(&c, a).unwrap());
        let tx = c.transaction().unwrap();
        OPS.delete_many(&tx, [b]).unwrap();
        tx.commit().unwrap();
        assert!(OPS.list(&c).unwrap().is_empty());
    }

    #[test]
    fn an_unknown_state_reads_as_pending() {
        let c = db();
        let id = OPS.enqueue(&c, &"acct", &"send", "{}", 0, 0).unwrap();
        c.execute("UPDATE ops SET state = 'sleeping' WHERE id = ?", [id]).unwrap();
        assert_eq!(OPS.list(&c).unwrap()[0].state, State::Pending);
        for s in [State::Pending, State::Running, State::Failed] {
            assert_eq!(State::parse(s.as_str()), Some(s));
        }
    }

    #[test]
    fn the_ddl_names_the_scope_and_its_reference() {
        let t = Table { name: "writes", scope: "user_id", scope_references: Some("users(id)") };
        let ddl = t.ddl();
        assert!(ddl.contains("CREATE TABLE IF NOT EXISTS writes ("));
        assert!(ddl.contains("\n  user_id TEXT NOT NULL REFERENCES users(id),\n"));
        assert!(ddl.contains("CREATE INDEX IF NOT EXISTS idx_writes_due ON writes(state, next_attempt_at);"));
        assert!(OPS.ddl().contains("\n  account_id TEXT NOT NULL,\n"));
        assert_eq!(
            t.columns(),
            "id, user_id, kind, payload, state, attempts, next_attempt_at, last_error, created_at"
        );
    }
}
