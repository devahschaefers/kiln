# Verify: core-basics (2026-12-06)

Verdict: **MERGE**. No behaviour change found beyond the two the builder listed.

## Checks (verify-cb = core-basics; main already merged in, no conflicts)
| Check | Builder | Verifier |
|---|---|---|
| kiln-core tests | 27 + 2 doc | 24 default / 27 `--all-features`, + 2 doc-tests |
| kiln-ui tests | 15 | 15 (+2 ignored doc-tests) |
| crates clippy -D warnings, default / all features | clean | clean / clean |
| kiln-core deps by default | none | none (`cargo tree`) |
| Flint build / test / clippy | 0 / 329 / 0 | 0 / 329 / 0 |
| Markify build / test / clippy | 1 / 423+3 ign / 0 | 1 (`SearchScope::route`, on main) / 423+3 ign / 0 |
| baseline.sh | 16/16 | 16/16 identical |
| kiln-core on aarch64-apple-darwin (check + clippy -D warnings, all features, all targets) | - | clean |
| kiln-ui on aarch64-apple-darwin | - | not checkable: gpui-pre-apple Metal shaders need the SDK |
| flint-core, markify-library, markify-lyrics on aarch64-apple-darwin | - | not checkable: ring / libsqlite3-sys need a macOS C toolchain |

## Probes (scratch crates, temp HOME/XDG, no app launched)
- Paths: old code vs new for Store path, Flint attachments/images caches, Flint log path, Downloads,
  Markify support/cache/lyrics/log, across HOME unset/""/set x XDG_CONFIG_HOME, XDG_CACHE_HOME
  unset/""/set x FLINT_DB unset/""/"0"/path/no-ext: 1257 comparisons, 0 differences (Linux branch).
  macOS branch compared by reading (same joins); kiln-core's macos_folders test covers it.
- Env: flag/value/non_empty/path vs the old expressions for unset, "", "0", " 1", "1", "false",
  "true", "00", " 0", "0 ", non-UTF-8: identical. FLINT_DB/FLINT_IMAP_OVERRIDE/MARKIFY_RECENTS_FILE
  still treat "0" as a value and "" as unset.
- Logging: old Flint (dup2, append) vs Setup(Stdio, append) and old Markify (Pipe, truncate) vs
  Setup(Records, append=false), 3 runs each with a panic on the third: same file names, rotation to
  `.previous.log`, contents (records, stdout/stderr, panic in Flint's file / on Markify's stderr),
  filters and RUST_LOG override. Init order relative to the lock unchanged.
- Lock: second copy -> "Flint is already running."; missing folder -> "cannot create <path>: <err>".
  Same as before; OS lock, so no stale-lock case either way.

## Reading notes
- write_atomic: no fsync before or after (as before), temp beside target, std::fs::write perms
  (as before), temp removed on failed rename, left on failed write (as before in recents and Flint;
  covers ignored errors either way). Flint keeps `.partial-<uuid>` and quarantines before rename.
- Covers: a create_dir_all failure now skips the write instead of trying it; the write would fail anyway.
- Assets: own list first, exact match, then gpui_kit::assets::Assets; list order unchanged. Both apps
  keep their own OWN list.
- No app id/name in non-test shared code (app names only in tests and doc comments).
- Ledger: 24 lines = every touched source file (13 Flint, 11 Markify).
- Cargo.lock: root adds env_logger 0.11.12 + env_filter; app locks only add kiln-core edges, Flint
  drops its direct libc edge. No version changes.

## Nits (not blocking)
- AtomicWrite::temp/before_rename and Setup::is_app take `fn` pointers, so a third app can't pass a
  capturing closure.
- Data dir on Linux is $XDG_CONFIG_HOME, not $XDG_DATA_HOME (matches both apps; documented).
- kiln-ui/src/lib.rs puts `pub mod assets;` after the tests module.

## Left for a Mac
No `#[cfg(target_os = "macos")]` code is touched; the macOS paths are `cfg!()` branches compiled on Linux.
Uncompiled for macOS here: kiln-ui (Layered), Flint's flint/flint-core crates and Markify's crates.
On a Mac: build both apps; launch Flint's bundle from Finder and check
~/Library/Logs/Flint/flint.log (+ .previous.log, panic captured); same for the installed Markify
(markify.log fresh each run); second Flint copy is refused; icons render.
