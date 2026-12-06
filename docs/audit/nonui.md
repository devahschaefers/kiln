# Your scope: NON-UI behaviour (and tooling)

Audit these candidate areas across both apps (not a fixed list — add whatever else you find):
- optimistic updates and prefetched fetching, with caches (Flint: `crates/flint/src/prefetch.rs`, `images.rs`, `http.rs`, `attachments.rs`, list paging in `views/list.rs`/`app.rs`, TODO.md section 4 "cache_policy"; Markify: `crates/markify-core/src/artwork.rs`, `api/`, `crates/markify/src/session.rs`, `mirror/`, `recents.rs`, "cached for a day" TTL caches, lyrics cache prune in `markify-lyrics/src/source.rs`)
- art and image loading/decoding/disk caches (Flint `images.rs`; Markify `hearth/src/art.rs`, `markify/src/art.rs`, `markify-core/src/artwork.rs`)
- background task orchestration (threads vs gpui executors, channels, cancellation, debouncing/"wait 0.6 s before asking", sync loops every N minutes)
- settings and persistence with atomic saves (temp file + rename), app data/cache/log directories, single-instance locks (Flint `single.rs`)
- logging (Flint `applog.rs`, Markify equivalent), log rotation (`flint.previous.log`)
- dev and screenshot hooks: `FLINT_OPEN`/`FLINT_SHOT` (`crates/flint/src/dev.rs`) vs `MARKIFY_OPEN`/`MARKIFY_SHOT`/scripted steps (`crates/markify/src/dev.rs`), `frame_stats.rs`, fixtures
- SQLite usage patterns (rusqlite setup, migrations, WAL, schema versioning) in flint-core and markify-library
- HTTP clients, retry/backoff, rate-limit (429/Retry-After) handling
- secrets/keychain (Flint `flint-core/src/secrets.rs`; Markify credentials handling)
- macOS integration (menus `flint/src/menus.rs`, `markify-macos`, Now Playing/media keys) and packaging scripts: `script/app` in both, `packaging/macos/Info.plist`, `script/local-code-signing`, signing docs, app icon, `xtask` in Flint. Note Flint's unmerged `signing` branch (`git log main..signing`, `git show signing`) which "shares local macOS signing with Markify".
- Linux render tooling: Markify `script/shot-remote`, `script/linux-render/`, `script/frame-bench-remote`, `docs/rendering.md`; anything equivalent in Flint (`crates/flint-html/examples/corpus.rs` runs on Linux)
- Cargo profiles (`[profile.fast]` in both root Cargo.toml), workspace deps
- fixtures/demo data patterns, test helpers

Ignore pure UI widgets/theme (another auditor covers that) except where non-UI logic is tangled into them.
