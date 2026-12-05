//! Many threads opening the same brand-new database file at once: exactly
//! one migrates, the rest wait for it, nobody fails.

use markify_library::*;
use std::sync::{Arc, Barrier};

#[test]
fn threads_opening_a_new_file_at_once() {
    const THREADS: usize = 8;
    const ROUNDS: usize = 15;
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let mut errors = Vec::new();
    for round in 0..ROUNDS {
        let path = dir.path().join(format!("round{round}.sqlite3"));
        let barrier = Arc::new(Barrier::new(THREADS));
        let handles: Vec<_> = (0..THREADS)
            .map(|_| {
                let (path, barrier) = (path.clone(), barrier.clone());
                std::thread::spawn(move || -> std::result::Result<i64, String> {
                    barrier.wait();
                    let lib = Library::open(&path).map_err(|e| e.to_string())?;
                    lib.schema_version().map_err(|e| e.to_string())
                })
            })
            .collect();
        for h in handles {
            match h.join().unwrap() {
                Ok(v) => assert_eq!(v, SCHEMA_VERSION),
                Err(e) => errors.push(format!("round {round}: {e}")),
            }
        }
        // Migrated once, not once per thread
        let raw = rusqlite::Connection::open(&path).unwrap();
        let rows: i64 = raw
            .query_row("SELECT COUNT(*) FROM schema_migrations", [], |r| r.get(0))
            .unwrap();
        assert_eq!(rows, SCHEMA_VERSION, "round {round}");
        let mode: String = raw
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))
            .unwrap();
        assert_eq!(mode, "wal");
    }
    assert!(
        errors.is_empty(),
        "{} of {} opens failed: {errors:#?}",
        errors.len(),
        THREADS * ROUNDS
    );
}

/// Opening an up-to-date database doesn't wait for another connection's
/// write transaction (the UI opening while sync writes)
#[test]
fn opening_never_waits_on_a_writer() {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let path = dir.path().join("library.sqlite3");
    drop(Library::open(&path).unwrap());
    let writer = rusqlite::Connection::open(&path).unwrap();
    writer
        .execute_batch("BEGIN IMMEDIATE; INSERT INTO meta(key, value) VALUES ('x', 'y');")
        .unwrap();
    let t = std::time::Instant::now();
    let lib = Library::open(&path).unwrap();
    assert!(
        t.elapsed() < std::time::Duration::from_secs(1),
        "{:?}",
        t.elapsed()
    );
    assert_eq!(lib.schema_version().unwrap(), SCHEMA_VERSION);
    writer.execute_batch("COMMIT").unwrap();
}
