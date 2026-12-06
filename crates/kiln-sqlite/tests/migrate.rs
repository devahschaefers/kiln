//! The migration runner, with both marker styles

use kiln_sqlite::rusqlite::{Connection, Transaction, TransactionBehavior};
use kiln_sqlite::testing::TempDb;
use kiln_sqlite::{migrate, open, Marker, MigrateError, Migrations, Options, Step};
use std::cell::RefCell;
use std::sync::{Arc, Barrier};

const T1: &str = "CREATE TABLE a(id INTEGER PRIMARY KEY, x TEXT);";
const T2: &str = "ALTER TABLE a ADD COLUMN y TEXT;";
const TABLE_STEPS: &[(i64, Step<std::convert::Infallible>)] = &[(1, Step::Sql(T1)), (2, Step::Sql(T2))];

fn table(latest: i64) -> Migrations<'static, std::convert::Infallible> {
    Migrations { now_ms: || 1234, ..Migrations::new(Marker::Table("schema_migrations"), latest, &TABLE_STEPS[..latest as usize]) }
}

fn versions(c: &Connection) -> Vec<(i64, i64)> {
    let mut s = c.prepare("SELECT version, applied_at FROM schema_migrations ORDER BY version").unwrap();
    s.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(Result::unwrap).collect()
}

#[test]
fn table_marker_applies_each_step_once() {
    let db = TempDb::new("t.sqlite3");
    let (mut c, _) = open(&db.path, &Options::default()).unwrap();
    let applied = RefCell::new(Vec::new());
    let log = |v: i64| applied.borrow_mut().push(v);
    let m = Migrations { on_applied: Some(&log), ..table(1) };
    let done = migrate(&mut c, &m).unwrap();
    assert_eq!((done.from, done.to, done.upgraded), (0, 1, false));
    let m = Migrations { on_applied: Some(&log), ..table(2) };
    let done = migrate(&mut c, &m).unwrap();
    assert_eq!((done.from, done.to, done.upgraded), (1, 2, true));
    assert_eq!(*applied.borrow(), [1, 2]);
    assert_eq!(versions(&c), [(1, 1234), (2, 1234)]);
    // Up to date: nothing runs
    let done = migrate(&mut c, &m).unwrap();
    assert_eq!((done.from, done.to), (2, 2));
    assert_eq!(applied.borrow().len(), 2);
    // A newer store is refused, before and under the lock alike
    let e = migrate(&mut c, &table(1)).unwrap_err();
    assert!(matches!(e, MigrateError::TooNew { found: 2, supported: 1 }), "{e}");
}

/// An up-to-date database is only read: opening it doesn't wait on a
/// writer holding the lock
#[test]
fn up_to_date_never_takes_the_write_lock() {
    let db = TempDb::new("t.sqlite3");
    let (mut c, _) = open(&db.path, &Options::default()).unwrap();
    migrate(&mut c, &table(2)).unwrap();
    let (mut w, _) = open(&db.path, &Options::default()).unwrap();
    let tx = w.transaction_with_behavior(TransactionBehavior::Immediate).unwrap();
    tx.execute("INSERT INTO a(x) VALUES ('held')", []).unwrap();
    let o = Options { busy_timeout: std::time::Duration::from_millis(50), ..Options::default() };
    let (mut c2, _) = open(&db.path, &o).unwrap();
    migrate(&mut c2, &table(2)).unwrap();
    tx.commit().unwrap();
}

/// Many threads opening one new file at once: exactly one migrates
#[test]
fn threads_opening_a_new_file_at_once() {
    for round in 0..10 {
        // NVMe target dir, not $TMPDIR (which can be a slow disk): see verify-net-sqlite finding 1
        let db = TempDb::new_in(env!("CARGO_TARGET_TMPDIR"), &format!("c{round}.sqlite3"));
        let barrier = Arc::new(Barrier::new(8));
        let handles: Vec<_> = (0..8)
            .map(|_| {
                let path = db.path.clone();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    barrier.wait();
                    let (mut c, done) = open(&path, &Options::default()).unwrap();
                    assert!(done.is_wal());
                    migrate(&mut c, &table(2)).unwrap();
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        let (c, _) = open(&db.path, &Options::default()).unwrap();
        assert_eq!(versions(&c).len(), 2);
    }
}

// ---- user_version, Rust steps, ensure, orphan check ----

#[derive(Debug, PartialEq)]
struct Oops;
impl std::fmt::Display for Oops {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("oops")
    }
}

fn add_b(tx: &Transaction<'_>) -> Result<bool, Oops> {
    tx.execute_batch("CREATE TABLE IF NOT EXISTS b(id INTEGER PRIMARY KEY)").map_err(|_| Oops)?;
    Ok(false)
}
fn rewrite(tx: &Transaction<'_>) -> Result<bool, Oops> {
    // A new file: ensure hasn't made the table yet
    if !kiln_sqlite::has_table(tx, "c").map_err(|_| Oops)? {
        return Ok(false);
    }
    let n = tx.execute("UPDATE c SET v = v + 1", []).map_err(|_| Oops)?;
    Ok(n > 0)
}
fn fail(_: &Transaction<'_>) -> Result<bool, Oops> {
    Err(Oops)
}
/// Drops the parent table: with foreign keys on, its children would go too
fn rebuild_parent(tx: &Transaction<'_>) -> Result<bool, Oops> {
    tx.execute_batch(
        "CREATE TABLE p2(id INTEGER PRIMARY KEY); INSERT INTO p2 SELECT id FROM p;
         DROP TABLE p; ALTER TABLE p2 RENAME TO p;",
    )
    .map_err(|_| Oops)?;
    Ok(true)
}
fn lose_parent(tx: &Transaction<'_>) -> Result<bool, Oops> {
    tx.execute_batch("DELETE FROM p").map_err(|_| Oops)?;
    Ok(true)
}

const ENSURE: &str = "CREATE TABLE IF NOT EXISTS c(v INTEGER); CREATE TABLE IF NOT EXISTS p(id INTEGER PRIMARY KEY);
CREATE TABLE IF NOT EXISTS k(id INTEGER PRIMARY KEY, p INTEGER REFERENCES p(id) ON DELETE CASCADE);";

fn uv<'a>(latest: i64, steps: &'a [(i64, Step<Oops>)]) -> Migrations<'a, Oops> {
    Migrations {
        behavior: TransactionBehavior::Deferred,
        ensure: Some(ENSURE),
        ensure_every_open: true,
        fk_off_with_orphan_check: true,
        is_existing: Some(|c| kiln_sqlite::has_table(c, "c")),
        ..Migrations::new(Marker::UserVersion, latest, steps)
    }
}

fn user_version(c: &Connection) -> i64 {
    c.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap()
}

#[test]
fn user_version_marker() {
    let db = TempDb::new("u.sqlite3");
    let (mut c, _) = open(&db.path, &Options::default()).unwrap();
    let steps = [(2, Step::Rust(add_b as fn(&Transaction<'_>) -> Result<bool, Oops>)), (3, Step::Rust(rewrite))];
    // A new file: every step, then ensure; not an upgrade
    let done = migrate(&mut c, &uv(3, &steps)).unwrap();
    assert_eq!((done.from, done.to, done.upgraded, done.rewrote), (0, 3, false, false));
    assert_eq!(user_version(&c), 3);
    // ensure runs on every open: a dropped table comes back
    c.execute_batch("DROP TABLE k").unwrap();
    migrate(&mut c, &uv(3, &steps)).unwrap();
    assert!(kiln_sqlite::has_table(&c, "k").unwrap());
    // An existing store below the marker: an upgrade, and the rewrite shows
    c.execute_batch("INSERT INTO c VALUES (1); PRAGMA user_version = 2").unwrap();
    let done = migrate(&mut c, &uv(3, &steps)).unwrap();
    assert_eq!((done.from, done.to, done.upgraded, done.rewrote), (2, 3, true, true));
    // Foreign keys are back on
    let fk: i64 = c.query_row("PRAGMA foreign_keys", [], |r| r.get(0)).unwrap();
    assert_eq!(fk, 1);
    // Newer: refused, marker untouched
    let e = migrate(&mut c, &uv(2, &steps[..1])).unwrap_err();
    assert!(matches!(e, MigrateError::TooNew { found: 3, supported: 2 }));
    assert_eq!(user_version(&c), 3);
}

#[test]
fn a_failed_step_commits_nothing() {
    let db = TempDb::new("u.sqlite3");
    let (mut c, _) = open(&db.path, &Options::default()).unwrap();
    let steps = [(2, Step::Rust(add_b as fn(&Transaction<'_>) -> Result<bool, Oops>)), (3, Step::Rust(fail))];
    let e = migrate(&mut c, &uv(3, &steps)).unwrap_err();
    assert!(matches!(e, MigrateError::Step(Oops)));
    assert_eq!(e.to_string(), "oops");
    assert_eq!(user_version(&c), 0);
    assert!(!kiln_sqlite::has_table(&c, "b").unwrap());
}

#[test]
fn rebuilding_a_parent_keeps_children_but_orphans_are_refused() {
    let db = TempDb::new("u.sqlite3");
    let (mut c, _) = open(&db.path, &Options::default()).unwrap();
    migrate(&mut c, &uv(1, &[])).unwrap();
    c.execute_batch("INSERT INTO c VALUES (1); INSERT INTO p VALUES (1); INSERT INTO k VALUES (1, 1);").unwrap();
    // With foreign keys off around it, the rebuild doesn't cascade
    let steps = [(2, Step::Rust(rebuild_parent as fn(&Transaction<'_>) -> Result<bool, Oops>))];
    migrate(&mut c, &uv(2, &steps)).unwrap();
    let kids: i64 = c.query_row("SELECT COUNT(*) FROM k", [], |r| r.get(0)).unwrap();
    assert_eq!(kids, 1);
    // A step that orphans a row is not applied
    let steps = [(2, Step::Rust(rebuild_parent as fn(&Transaction<'_>) -> Result<bool, Oops>)), (3, Step::Rust(lose_parent))];
    let e = migrate(&mut c, &uv(3, &steps)).unwrap_err();
    assert!(matches!(e, MigrateError::Orphans { from: 2, before: 0, after: 1 }), "{e}");
    assert_eq!(user_version(&c), 2);
    let parents: i64 = c.query_row("SELECT COUNT(*) FROM p", [], |r| r.get(0)).unwrap();
    assert_eq!(parents, 1);
}
