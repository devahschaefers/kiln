# Todo

## 1. Sending UI (recipients, cc/bcc, contacts)
- ~~Recipient fields as editable token chips: typing + comma/enter/blur commits a chip,
  backspace edits/removes, invalid input flagged.~~ Done (2026-12-22, `util/chips.rs`,
  `views/recipients.rs`).
- ~~Contact autocomplete dropdown while typing (seed + collected contacts, ranked), keyboard
  navigable.~~ Done (2026-12-10): everyone written to or heard from plus the macOS address
  book, ranked by mail sent, received and recency (`util/suggest.rs`, `views/recipients.rs`).
  Follow-ups: check the Contacts prompt and import on the Mac (written and type-checked for
  aarch64-apple-darwin on Linux, never run: `flint-contacts`); refresh the address book when
  Contacts changes (CNContactStoreDidChangeNotification) instead of once per launch.
- ~~Cc and Bcc rows (collapsed behind "Cc Bcc" affordances like real clients); Bcc kept as
  client-side metadata — never rendered as a visible header on the message.~~ Done
  (2026-12-22): Gmail gets a Bcc header and drops it, SMTP gets the message without it; the
  thread view names blind copies on the user's own messages only.
- ~~Reply composer shows/edit its recipients too (currently invisible until sent).~~ Done
  (2026-12-22), with Reply all, Forward and the quoted original (`util/replying.rs`,
  `views/reply.rs`, `views/quote.rs`). Next:
  - Fold quoted text behind "•••" in the thread view too: replies now carry what they answer,
    so a long conversation repeats itself when read.
  - Keep a reply as a real draft (it lives in memory until sent) and attach files to it.
  - Drag a chip between To, Cc and Bcc; forward as an attachment (`message/rfc822`).

## Search and find
- ~~Search operators, a full results list and the mail servers' own search.~~ Done
  (2026-12-22): `from:`, `to:`, `cc:`, `bcc:`, `subject:`, `is:`, `has:attachment`, `filename:`,
  `in:`, `before:`/`after:`/`older_than:`/`newer_than:`, "quoted phrases" and `-` to leave out
  (`flint-core/src/search/`, `views/results.rs`). Next: `OR` and brackets, `larger:`,
  complete an operator and its value while typing, saved searches, select several results.
- ~~Find in the open conversation (⌘F, Ctrl+F on Linux).~~ Done (2026-12-22, `views/find.rs`).
  Next: open a conversation from a search with its words already lit up.

## 2. HTML support
Interpretation to confirm: full HTML *email rendering* — incoming mail with real HTML bodies
(newsletters, GitHub notifications with styled markup, tables, buttons, images) rendered
sanitized and dark-mode-friendly in the thread view, with mock data upgraded to include
genuine HTML messages. (Compose already produces a text/html part from its Markdown.)
- Composer, now that it formats as you write: ⌘B/⌘I/⌘K on the selection, a small menu over a
  selection, pasting rich text as Markdown, ⌘-click to open a link, checklists and tables.

## 3. Real-mail follow-ups (post Gmail sync)
Gmail read sync + action writeback landed (SQLite, PKCE OAuth, backfill + history
delta). Still open, roughly in order:
- Send-later was removed on purpose: reliable scheduling needs a server to hold and send
  the message; a local timer only fires while the app is running.
- Body compression: per-message zstd is in (codec column per row, `storage/bodies.rs`,
  background compactor for pre-v3 rows). Still later: a trained zstd dictionary shared across
  messages measured another ~30% off on real mail (256 KB dict: 10.7% of raw vs 14.5%);
  needs a training step and a `zstd-dict:<id>` codec, which the codec/compactor shape
  already leaves room for.
- HTML rendering: remote images load by default (no "Load images" click), from a disk
  cache filled ahead for mail likely to be opened (`src/images.rs`, `src/prefetch.rs`). Tracking
  pixels are dropped in flint-html (never fetched, counted in `Painted::trackers`;
  `src/trackers.rs`): on the render corpus sample, 3,167 pixels in 2,186 of 3,039 messages.
  Later, maybe: a "block remote images" setting with a per-sender override, and showing the
  tracker count.
- Mail images, soon: make the disk cache smaller. Store images at the size they are shown
  (2× for Retina) in a modern format instead of as sent (senders often send them far larger
  than shown; roughly half the bytes), and share one copy of identical images across URLs
  (content hash). A month of image-heavy mail is ~1 GB as sent; with these and the
  likely-to-open policy, estimated 200–400 MB.
- Mail images: pause background prefetch on metered or Low Data Mode connections
  (`NWPathMonitor` isExpensive/isConstrained); tune the open-chance thresholds against real
  open rates (`src/prefetch.rs`); lay out ahead on keyboard selection once the list has
  j/k navigation, and the next/previous conversation while one is open.
- Attachments, received: landed (part metadata per message, background fill for older mail,
  chips with on-demand download, Save to Downloads, Show in Finder, inline `cid:` images, list
  paperclip). Next:
  - ~~Sending attachments: a paperclip in the composer and drag-and-drop, files kept with the
    draft (local copy + Gmail draft / IMAP APPEND), multipart/mixed from mail-builder, size
    check against the account's limit~~ Done (2026-12-10, `outgoing.rs`, `views/compose_files.rs`).
    ~~Forwarding keeps the original's files~~ (done 2026-12-22). Still open: attaching
    from the reply box; a live send of a file over 4 MB (Gmail's upload endpoint is only
    tested against a mock server); images pasted from the clipboard.
    From the verifier (not confirmed): the HTTP client's 120 s total timeout can fail an
    18 MB upload on an uplink under ~2.4 Mbit/s every time, and a draft push re-uploads all
    its files on every close; a Flint draft whose files were later changed in Gmail on the
    web keeps Flint's list (Flint wrote it last); a Gmail-web draft's own inline
    images become attachments when Flint saves it; Contacts enumeration has no autoreleasepool.
  - Trim the download cache (cap + least recently used, as the image cache does).
  - Quick Look on space over a chip; drag a chip out to Finder.
  - ~~Search by attachment name and type (`has:attachment`, `filename:pdf`).~~ Done with the
    other operators (2026-12-22, `flint-core/src/search/`).
  - Show inline images that failed to load as a placeholder with their alt text.
- \Answered flag: Gmail doesn't expose it via labels; derive from own replies in-thread.
- iCloud account support: landed. IMAP/SMTP behind the same `GmailApi` interface
  (`crates/flint-core/src/imap/`), app-specific password sealed like a refresh token,
  "Add iCloud account" in Settings. Follow-ups:
  - Confirm against a real iCloud account (nothing here has talked to Apple): which LOGIN
    name works (name part vs full address; both are tried), SPECIAL-USE/CONDSTORE/MOVE
    support, whether smtp.mail.me.com files sent mail in "Sent Messages" by itself (we look
    for 4 s, then APPEND), how "Server Unavailable" NOs behave under load, and how many
    connections iCloud allows (pool of 3).
  - IDLE on INBOX for near-instant new mail (60 s poll now).
  - Without CONDSTORE every delta re-fetches UID+FLAGS of every mailbox; use
    CHANGEDSINCE/QRESYNC where offered, and UID ranges otherwise, for big mailboxes.
  - \Answered from the server into `messages.answered` (we set it on the parent when
    replying, but don't read it back); same for `$Junk`/`$NotJunk` keywords.
  - Other IMAP providers: the config is generic (host/port/security per account); add
    presets (Fastmail, Outlook.com with OAuth, …) and a manual-settings form.
  - Off macOS there is no keychain, so secrets (Gmail refresh tokens, and now app-specific
    passwords) are stored `plain:` in the database; use the Secret Service on Linux.

## 4. Revisit: what stays in memory, and a virtualized list
Decided for now (Dec 2026) so the blank-list fix could land; to be revisited in detail:
- Metadata: every list visited this session keeps its first 1000 conversations in memory,
  and nothing evicts a list. Decide which lists to keep (current + last few? by memory
  budget?), whether 1000 is the right depth, and when a kept list is refreshed or dropped.
- Bodies: decoded message data (not rendered HTML) for the top 50 conversations of the
  current page, read from disk only (never fetched from the server in the background).
  Revisit the 50, whether hovered/next conversations count, what happens on scroll, and
  whether rendered documents should be kept too.
- All of this policy lives in one file (`crates/flint/src/cache_policy.rs`, planned) so it
  can change without touching the loaders.
- Virtualized list: the list view lays out and paints every loaded row on every redraw,
  on screen or not. Moving to GPUI's `uniform_list`/`list` (only visible rows built) is
  the likely fix once lists hold up to 1000 rows; decide together with the policy above.

## 5. Public release (later; no paid Apple account for now)
Installing for other people without per-update keychain prompts needs a stable Team ID:
the keychain's partition list falls back to the build's cdhash for ad-hoc and self-signed
builds, so those ask again after every update. Homebrew casks must also pass Gatekeeper now
(Developer ID + notarization; `--no-quarantine` is gone). The paid route: a tag-triggered
GitHub Actions release (sign, notarize, staple, upload) and a `devahschaefers/homebrew-flint`
tap, with `script/app` signing under the same Team ID. Free routes trade away security
(key in a 0600 file or an any-app keychain item) and still need "Open Anyway" once. Separate
blocker: Gmail's restricted scopes cap an unverified OAuth app at 100 hand-added test users.
For now, the owner's own Mac uses a free "Apple Development" certificate, which `script/app`
picks up on its own.
