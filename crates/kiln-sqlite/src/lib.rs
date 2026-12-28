//! Kiln's SQLite plumbing, shared by the apps. No GPUI, no async.
//!
//! - [`open`], [`configure`]: a connection with the pragmas an app names in
//!   [`Options`] (WAL, busy timeout, foreign keys, durability, caches).
//! - [`migrate`]: bring a schema up to date, marked by `PRAGMA user_version`
//!   or a `schema_migrations`-style table ([`Migrations`]).
//! - [`write_tx`]: a `BEGIN IMMEDIATE` transaction, which can't fail with
//!   `SQLITE_BUSY` half way when another connection writes.
//! - [`has_table`], [`column_names`], [`foreign_key_violations`]: what
//!   migrations ask of a schema.
//! - `testing::TempDb` (feature `testing`): a database in a folder that goes
//!   away.
//!
//! Every pragma is an explicit [`Options`] field. The defaults suit a new
//! app; an existing app spells out what it has always used, so moving onto
//! this crate changes nothing.

mod migrate;
mod open;
#[cfg(feature = "testing")]
pub mod testing;

pub use migrate::{migrate, oldest_upgradable, Marker, MigrateError, Migrated, Migrations, Step};
pub use open::{configure, open, open_in_memory, Configured, Options, Synchronous, Wal};
pub use rusqlite;

use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior};

/// Run `f` in a `BEGIN IMMEDIATE` transaction: the write lock is taken up
/// front (waiting up to the busy timeout), so a transaction that reads
/// before it writes can't fail when another connection commits in between.
/// Commits when `f` returns `Ok`, rolls back otherwise.
pub fn write_tx<T, E: From<rusqlite::Error>>(
    c: &Connection,
    f: impl FnOnce(&Transaction<'_>) -> Result<T, E>,
) -> Result<T, E> {
    let tx = Transaction::new_unchecked(c, TransactionBehavior::Immediate)?;
    let out = f(&tx)?;
    tx.commit()?;
    Ok(out)
}

/// Whether the schema has a table of this name
pub fn has_table(c: &Connection, name: &str) -> rusqlite::Result<bool> {
    Ok(c.query_row("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?", [name], |_| Ok(()))
        .optional()?
        .is_some())
}

/// A table's column names, generated (hidden) ones included
pub fn column_names(c: &Connection, table: &str) -> rusqlite::Result<Vec<String>> {
    let mut stmt = c.prepare(&format!("PRAGMA table_xinfo({table})"))?;
    let names = stmt.query_map([], |r| r.get::<_, String>("name"))?.collect::<rusqlite::Result<_>>()?;
    Ok(names)
}

/// Rows whose foreign key points at nothing
pub fn foreign_key_violations(c: &Connection) -> rusqlite::Result<i64> {
    let mut stmt = c.prepare("PRAGMA foreign_key_check")?;
    let mut rows = stmt.query([])?;
    let mut n = 0;
    while rows.next()?.is_some() {
        n += 1;
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_questions() {
        let c = Connection::open_in_memory().unwrap();
        // (rusqlite's bundled SQLite turns foreign keys on by default)
        c.execute_batch(
            "PRAGMA foreign_keys = OFF;
             CREATE TABLE p(id INTEGER PRIMARY KEY);
             CREATE TABLE k(id INTEGER PRIMARY KEY, p INTEGER REFERENCES p(id), g INTEGER GENERATED ALWAYS AS (id * 2));
             INSERT INTO k(id, p) VALUES (1, 7), (2, 8);",
        )
        .unwrap();
        assert!(has_table(&c, "k").unwrap());
        assert!(!has_table(&c, "nope").unwrap());
        assert_eq!(column_names(&c, "k").unwrap(), ["id", "p", "g"]);
        assert_eq!(foreign_key_violations(&c).unwrap(), 2);
    }

    #[test]
    fn write_tx_commits_or_rolls_back() {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch("CREATE TABLE t(x)").unwrap();
        write_tx(&c, |tx| tx.execute("INSERT INTO t VALUES (1)", []).map(|_| ())).unwrap();
        let failed: rusqlite::Result<()> = write_tx(&c, |tx| {
            tx.execute("INSERT INTO t VALUES (2)", [])?;
            Err(rusqlite::Error::QueryReturnedNoRows)
        });
        assert!(failed.is_err());
        let n: i64 = c.query_row("SELECT COUNT(*) FROM t", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 1);
    }

    /// Two connections: an IMMEDIATE transaction that reads first can't be
    /// overtaken by the other's commit, unlike a deferred one
    #[test]
    fn immediate_tx_reads_then_writes_safely() {
        let db = testing::TempDb::new("w.sqlite3");
        let opts = Options::default();
        let (a, _) = open(&db.path, &opts).unwrap();
        let (b, _) = open(&db.path, &opts).unwrap();
        a.execute_batch("CREATE TABLE t(x)").unwrap();
        // Deferred: read on a, commit on b, then a's write fails at once
        let tx = a.unchecked_transaction().unwrap();
        let _: i64 = tx.query_row("SELECT COUNT(*) FROM t", [], |r| r.get(0)).unwrap();
        b.execute("INSERT INTO t VALUES (1)", []).unwrap();
        assert!(tx.execute("INSERT INTO t VALUES (2)", []).is_err());
        drop(tx);
        // Immediate: b waits for a instead
        write_tx(&a, |tx| {
            let _: i64 = tx.query_row("SELECT COUNT(*) FROM t", [], |r| r.get(0))?;
            tx.execute("INSERT INTO t VALUES (3)", []).map(|_| ())
        })
        .unwrap();
    }
}
