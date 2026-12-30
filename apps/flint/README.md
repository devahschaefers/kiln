# Flint

A native desktop email client for Gmail and iCloud Mail, written in Rust with
[GPUI](https://www.gpui.rs/). Your mail lives in a local SQLite database at
`~/Library/Application Support/flint/mail.db`. Attachments are downloaded only when you
open one (or a message shows one inline), into `~/Library/Caches/flint/attachments`.

- `crates/flint-core`: the mail store, Gmail and IMAP (iCloud) sync, and the outbox
- `crates/flint`: the UI
- `crates/flint-html`: renders HTML mail with Blitz

Only one copy runs at a time, since two outbox workers on one database could send twice.

## The Mac app

```bash
cargo app           # git pull, then build, install /Applications/Flint.app and (re)launch it
script/app          # the same without the pull (for your own changes)
script/app --fast   # quicker rebuilds while iterating; mail still renders at full speed
```

Run it again after each change: the running Flint quits only once the new build is ready.
If it stays open, because it can't save what is being written, nothing is installed.
Settings shows the commit a build came from. A bundled Flint logs to
`~/Library/Logs/Flint/flint.log` (the run before is `flint.previous.log`).

macOS ties keychain access to the app's signature. With an "Apple Development" certificate
in your keychain (free: sign in with an Apple ID in Xcode > Settings > Accounts, then
Manage Certificates > +), `script/app` signs with it and "Always Allow" sticks across
rebuilds; without one, every rebuild asks for Flint's keychain item again.

### Updates

An installed Flint finds newer builds itself and shows "Update ready" at the top right; a click
restarts into the new one (Kiln's `docs/updates.md`, and `crates/flint/src/updates.rs`). As with
every quit, what is being written becomes a draft first, and Flint stays open if that can't be saved
(`crates/flint/src/quitting.rs`; `script/check-quit` tries it on Linux). If the new build doesn't come up, the old one is put back with:

- the mail store: mail, drafts, the outbox, settings, and the accounts' sign-ins, which are sealed
  inside it and can't be left out;
- the attached files that wait to be sent, which the outbox refers to.

Not with the image and attachment caches, the lock or the log. A new build syncs and sends nothing
until it is up, so a message can't be sent by it and then again by the old one.

## Development

```bash
cargo run -p flint --release                     # the app, on your real mailbox (debug builds render mail slowly)
cargo test -p flint-core -p flint-html -p flint  # tests never touch the real mailbox

# Look at the UI on made-up mail instead of yours
python3 crates/flint/dev/seed_demo.py /tmp/flint-demo.db
FLINT_DB=/tmp/flint-demo.db cargo run -p flint

# The same with 5,000 more conversations, for paging and Mark all done at scale.
# A demo store has its own lock, so it can run beside the installed app:
python3 crates/flint/dev/seed_demo.py /tmp/flint-big.db --threads 5000
FLINT_DB=/tmp/flint-big.db /Applications/Flint.app/Contents/MacOS/flint

# Debug builds: open a screen at start, and save a frame without screen-recording permission
FLINT_DB=/tmp/flint-demo.db FLINT_OPEN=thread:0 FLINT_SHOT=/tmp/shot.png \
  cargo run -p flint --features screenshots
```

No Xcode needed: Metal shaders compile at runtime.

### IMAP / iCloud without Apple

A local GreenMail server stands in for iCloud (synthetic mail only, any password works):

```bash
docker run -d --rm --name flint-greenmail \
  -e GREENMAIL_OPTS='-Dgreenmail.setup.test.smtp -Dgreenmail.setup.test.imap -Dgreenmail.hostname=0.0.0.0 -Dgreenmail.auth.disabled -Dgreenmail.users.login=email' \
  -p 127.0.0.1:3025:3025 -p 127.0.0.1:3143:3143 greenmail/standalone:2.1.3

# End-to-end test: add account, backfill, flag/archive/trash, drafts, send, reply, deltas
FLINT_IMAP_TEST=127.0.0.1:3143:3025 cargo test -p flint-core imap_live

# Debug builds: "Add iCloud account" talks to the local server instead of Apple
FLINT_DB=/tmp/flint-demo.db FLINT_IMAP_OVERRIDE=127.0.0.1:3143:3025 cargo run -p flint
```
