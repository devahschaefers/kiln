# Task: design kiln-net and kiln-sqlite (analysis only, read-only)

Two GPUI desktop apps are being unified into one monorepo ("Kiln") with shared library crates:
- Flint (mail client): ~/Dev/Flint. Crates are flint-core, flint-html, flint and xtask. It talks to Gmail over HTTP and IMAP and stores mail in SQLite, with an outbox.
- Markify (Spotify client): ~/Dev/Markify. Crates are hearth, markify-core, markify-library, markify-lyrics, markify, markify-cli and markify-macos. It uses the Spotify Web API, a lyrics source, an art cache and a local library, possibly in SQLite.

More apps are coming. Shared code must be generic, with good defaults the apps override.

These shared modules already exist:
- `kiln-core`: env, dirs, `fs::write_atomic`, time, log, single, color, selection.
- `kiln-ui`: zoom, theme, Button, `assets::Layered`.

The existing audits are in /private/tmp/claude-501/-Users-devahschaefers-Dev/b2a79f3f-056d-4c00-8f17-4088b4d45c00/scratchpad/audit/. Read nonui.md first. It already identified HTTP and SQLite as "later" candidates, plus a planned `kiln-core::secrets` (a SecretStore trait plus Sealed AES-GCM values) and `kiln-core::outbox` (a durable SQLite intent queue lifted from flint-core's outbox.rs) with `kiln-ui::optimistic`.

## Do
1. Inventory every networking concern in both apps, with file:line:
   - HTTP client construction (which crate: reqwest, ureq, hyper?), timeouts, user agent;
   - auth: OAuth, token refresh, storing tokens;
   - retry and backoff, 429 handling, Retry-After (Flint ignores it: known bug flint#3);
   - pagination;
   - JSON decoding and error types;
   - caching, ETags, offline detection, fixtures and fakes for tests;
   - rate limiting, cancellation, and how calls are run from the GPUI executor.
2. Do the same for persistence:
   - SQLite crate (rusqlite? sqlx?), connection setup, pragmas (WAL, busy_timeout, foreign_keys);
   - migrations and schema versions, threading (connection per thread, pool, actor);
   - transactions, FTS, backup, corruption handling, tests with temp databases.
3. For each concern, say whether it is the SAME in both apps, SIMILAR (can be shared with a parameter or default) or APP-SPECIFIC. Judge from code, not names. Quote the lines that matter.
4. Propose the API for `kiln-net` and `kiln-sqlite`: types and functions with signatures, defaults, and how an app overrides them. Also say how secrets and outbox fit on top: outbox needs kiln-sqlite; token storage needs secrets.
   - Keep it minimal: only what both apps (or the outbox) would use now.
   - Say what must stay in the apps.
5. Give a migration order, each step behaviour-identical, and the risks of each step: subtle behaviour changes such as timeouts, error mapping, retry counts and pragma differences.
6. List any bugs you find, each with file:line and a concrete failure scenario. Mark which ones you verified by reading the code closely.

## Rules
- Read-only. Don't edit, build, run or test anything in ~/Dev/Flint or ~/Dev/Markify; other agents work there.
- Never open or print credentials, token files or anything under ~/Library/Application Support/markify or Flint's real database.
- Write your whole result to the output file named in your task line, as markdown. Your final message is a 10-line summary.
