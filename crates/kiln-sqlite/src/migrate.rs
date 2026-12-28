//! Bringing a schema up to date.

use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior};
use std::fmt;

/// Where the schema version lives
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Marker {
    /// `PRAGMA user_version`. Never lowered: a newer build's store must not
    /// look old.
    UserVersion,
    /// A table `<name>(version INTEGER PRIMARY KEY, applied_at INTEGER NOT
    /// NULL)` with one row per applied version; the version is the largest.
    Table(&'static str),
}

/// One migration
pub enum Step<E> {
    /// A batch of SQL
    Sql(&'static str),
    /// Code; returns whether it rewrote rows (worth a VACUUM after)
    Rust(fn(&Transaction<'_>) -> Result<bool, E>),
}

/// The oldest version that `steps` can bring up to date: the one before the
/// first of them
pub fn oldest_upgradable<E>(steps: &[(i64, Step<E>)]) -> i64 {
    steps.first().map_or(0, |(version, _)| version - 1)
}

/// An app's schema history and how to apply it. Start from
/// [`Migrations::new`] and set what differs.
pub struct Migrations<'a, E> {
    pub marker: Marker,
    /// The version this build writes
    pub latest: i64,
    /// `(version, step)`, ascending. Steps above the stored version run, in
    /// order, in one transaction.
    pub steps: &'a [(i64, Step<E>)],
    /// The transaction's mode. Default `Immediate`: the version is re-read
    /// under the write lock, so of several connections migrating one file
    /// exactly one does the work.
    pub behavior: TransactionBehavior,
    /// Idempotent DDL (`CREATE ... IF NOT EXISTS`) run in the transaction
    /// after the steps. Default none.
    pub ensure: Option<&'a str>,
    /// Run the transaction (and `ensure`) on every open, even when up to
    /// date. Default false: an up-to-date database is only read, so opening
    /// one never waits on another connection's write.
    pub ensure_every_open: bool,
    /// For an upgrade: foreign keys off around the transaction (a step that
    /// rebuilds a table drops the old one, which would cascade), and refuse
    /// to commit if rows lost their parent. Default false.
    pub fk_off_with_orphan_check: bool,
    /// Whether the file already holds an app store, for an old one that
    /// predates the marker. Default: the stored version is above 0.
    pub is_existing: Option<fn(&Connection) -> rusqlite::Result<bool>>,
    /// `applied_at` for [`Marker::Table`], in ms since the epoch
    pub now_ms: fn() -> i64,
    /// Called after each step, inside the transaction (logging)
    pub on_applied: Option<&'a dyn Fn(i64)>,
}

impl<'a, E> Migrations<'a, E> {
    pub fn new(marker: Marker, latest: i64, steps: &'a [(i64, Step<E>)]) -> Self {
        Migrations {
            marker,
            latest,
            steps,
            behavior: TransactionBehavior::Immediate,
            ensure: None,
            ensure_every_open: false,
            fk_off_with_orphan_check: false,
            is_existing: None,
            now_ms: kiln_core::time::now_ms,
            on_applied: None,
        }
    }
}

/// What [`migrate`] did
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Migrated {
    /// The version found (under the lock, when the transaction ran)
    pub from: i64,
    pub to: i64,
    /// An existing store was upgraded (see [`Migrations::is_existing`])
    pub upgraded: bool,
    /// A step said it rewrote rows
    pub rewrote: bool,
}

/// Why [`migrate`] stopped. Nothing was committed.
#[derive(Debug)]
pub enum MigrateError<E> {
    /// The store was written by a newer build
    TooNew { found: i64, supported: i64 },
    /// The upgrade from `from` left rows without their parent
    Orphans { from: i64, before: i64, after: i64 },
    Sql(rusqlite::Error),
    /// A [`Step::Rust`] failed
    Step(E),
}

impl<E> From<rusqlite::Error> for MigrateError<E> {
    fn from(e: rusqlite::Error) -> Self {
        MigrateError::Sql(e)
    }
}

impl<E: fmt::Display> fmt::Display for MigrateError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MigrateError::TooNew { found, supported } => {
                write!(f, "schema version {found} is newer than this build's {supported}")
            }
            MigrateError::Orphans { from, before, after } => {
                write!(f, "migration from v{from} left {after} rows without their parent ({before} before)")
            }
            MigrateError::Sql(e) => fmt::Display::fmt(e, f),
            MigrateError::Step(e) => fmt::Display::fmt(e, f),
        }
    }
}

impl<E: fmt::Debug + fmt::Display> std::error::Error for MigrateError<E> {}

/// Bring the schema up to date.
///
/// 1. Read the version without a write lock; newer than `latest` is
///    [`MigrateError::TooNew`]; equal returns at once (unless
///    `ensure_every_open`).
/// 2. For an upgrade with `fk_off_with_orphan_check`: foreign keys off,
///    count orphans.
/// 3. In one transaction (`behavior`): re-read the version, run the steps
///    above it, run `ensure`, check orphans didn't grow, write the marker.
/// 4. Foreign keys back on.
pub fn migrate<E>(c: &mut Connection, m: &Migrations<'_, E>) -> Result<Migrated, MigrateError<E>> {
    let seen = read_version(c, m.marker)?;
    if seen > m.latest {
        return Err(MigrateError::TooNew { found: seen, supported: m.latest });
    }
    if seen == m.latest && !m.ensure_every_open {
        return Ok(Migrated { from: seen, to: seen, upgraded: false, rewrote: false });
    }
    let upgrading = seen < m.latest
        && match m.is_existing {
            Some(f) => f(c)?,
            None => seen > 0,
        };
    let fk_guard = upgrading && m.fk_off_with_orphan_check;
    let orphans_before = if fk_guard {
        c.execute_batch("PRAGMA foreign_keys = OFF")?;
        crate::foreign_key_violations(c)?
    } else {
        0
    };
    let result = run(c, m, upgrading, fk_guard, orphans_before);
    if fk_guard {
        // Back on whether or not it worked (a failed open drops the
        // connection anyway)
        let on = c.execute_batch("PRAGMA foreign_keys = ON");
        if result.is_ok() {
            on?;
        }
    }
    result
}

fn run<E>(
    c: &mut Connection,
    m: &Migrations<'_, E>,
    upgrading: bool,
    fk_guard: bool,
    orphans_before: i64,
) -> Result<Migrated, MigrateError<E>> {
    let tx = c.transaction_with_behavior(m.behavior)?;
    if let Marker::Table(name) = m.marker {
        tx.execute_batch(&format!(
            "CREATE TABLE IF NOT EXISTS {name}(version INTEGER PRIMARY KEY, applied_at INTEGER NOT NULL)"
        ))?;
    }
    // Again under the lock: another connection may have migrated meanwhile
    let current = read_version(&tx, m.marker)?;
    if current > m.latest {
        return Err(MigrateError::TooNew { found: current, supported: m.latest });
    }
    let mut rewrote = false;
    for (version, step) in m.steps.iter().filter(|(v, _)| *v > current) {
        match step {
            Step::Sql(sql) => tx.execute_batch(sql)?,
            Step::Rust(f) => rewrote |= f(&tx).map_err(MigrateError::Step)?,
        }
        if let Marker::Table(name) = m.marker {
            tx.execute(&format!("INSERT INTO {name}(version, applied_at) VALUES (?1, ?2)"), (version, (m.now_ms)()))?;
        }
        if let Some(f) = m.on_applied {
            f(*version);
        }
    }
    if let Some(ddl) = m.ensure {
        tx.execute_batch(ddl)?;
    }
    if fk_guard {
        let after = crate::foreign_key_violations(&tx)?;
        if after > orphans_before {
            return Err(MigrateError::Orphans { from: current, before: orphans_before, after });
        }
    }
    if m.marker == Marker::UserVersion && current < m.latest {
        tx.execute_batch(&format!("PRAGMA user_version = {}", m.latest))?;
    }
    tx.commit()?;
    Ok(Migrated { from: current, to: current.max(m.latest), upgraded: upgrading, rewrote })
}

/// The stored version, without taking a write lock (0 for a new file)
fn read_version(c: &Connection, marker: Marker) -> rusqlite::Result<i64> {
    match marker {
        Marker::UserVersion => c.query_row("PRAGMA user_version", [], |r| r.get(0)),
        Marker::Table(name) => {
            let exists = c
                .query_row("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1", [name], |_| Ok(()))
                .optional()?
                .is_some();
            if !exists {
                return Ok(0);
            }
            c.query_row(&format!("SELECT COALESCE(MAX(version), 0) FROM {name}"), [], |r| r.get(0))
        }
    }
}
