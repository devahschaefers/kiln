# Context (read fully)

Two native Rust + GPUI desktop apps by the same owner will be unified into one Cargo workspace, with common behaviour pulled into shared library crates that future apps will also use. You are doing a READ-ONLY audit to find what is really common.

- **Flint**, a mail client: `/Users/devahschaefers/Dev/Flint` (main branch checkout). Crates: `crates/flint-core` (SQLite store, Gmail/IMAP sync, outbox), `crates/flint-html` (Blitz HTML mail rendering), `crates/flint` (GPUI UI), `xtask`. Also `script/app`, `packaging/macos`.
- **Markify**, a Spotify client: `/Users/devahschaefers/Dev/Markify` (main branch checkout). Crates: `crates/hearth` (theme, widgets, zoom, art, links, caret — Flint's look copied into Markify), `crates/markify-core`, `crates/markify-library`, `crates/markify-lyrics`, `crates/markify`, `crates/markify-cli`, `crates/markify-macos`. Scripts in `script/` (app, shot, shot-remote, frame-bench-remote, linux-render/, local-code-signing, app_icon), docs in `docs/` (performance.md, rendering.md, macos-signing.md, macos-integration.md).
- Both depend on `gpui-kit` 0.9.0. Its source is in `~/.cargo/registry/src/*/gpui-kit-0.9.0` (and gpui-* sibling crates) if you need to know what the toolkit already provides — don't propose re-implementing what it gives for free.

## Hard rules
- READ ONLY. Do not edit, create, or delete any file anywhere. Do not run `cargo build/run/test`, do not launch either app, do not run any script in `script/`. Do not run git commands that change state (no checkout, commit, stash, fetch). `git log`, `git show`, `grep`, `rg`, `cat`, `sed -n`, `find`, `wc` are fine.
- Never print or read credential files (`~/Library/Application Support/markify`, `~/Library/Application Support/flint`, keychains, `.env`).
- Report as plain text in your final message. Do not write a report file.

## What "shared" means
The owner's words: "figure out all common patterns that both have and make a shared library both can use to abstract that behavior. same for ui stuff... the ui layer should not be fully shared it should be primitives with good defaults that both apps can override once when importing the library (and also even further downstream for specific components)... later we will make sure each app has its own design and look and feel." More apps are coming. Only extract what is really shared or clearly reusable for a future GPUI desktop app; call out what only looks alike but differs.

## Output format (strict)
For every pattern you find, one entry:

```
### <short name>
Verdict: SHARED | SIMILAR-BUT-DIFFERENT | APP-SPECIFIC | FUTURE-REUSABLE (only one app has it, but a future app clearly would want it)
Flint: <path>:<line>[-<line>] — what it does (1–2 lines)   (repeat per location; "none" if absent)
Markify: <path>:<line>[-<line>] — what it does              (repeat per location)
Differences: concrete divergences (API shape, data types, threading, error handling, policy constants) — be specific
Extraction: proposed crate + module, what the shared API would look like (a few Rust signatures), what each app keeps locally, and what blocks it (coupling to app types, global state, colours baked in)
Risk/effort: S/M/L and why
```

Use real line numbers you verified by reading the file. Do not guess paths. Distinguish code that was literally copied (hearth from Flint) from code that converged independently — diffing the two copies is valuable: say whether the copies have drifted and how.

End with:
1. A ranked list: which extractions are smallest/safest first, which are highest value.
2. Things that look alike but should NOT be shared, and why.
3. Anything surprising (bugs fixed in one copy but not the other, dead code, duplicated constants).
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
