# Issues

Known defects and gaps, most severe first. Strike an item through when it is fixed and
note the commit; don't delete it. Features and ideas live in TODO.md, not here.

## Open

- **High** — HTML mail nested about 650 elements deep overflows the renderer thread's stack, which
  aborts the whole app (600 levels are fine). Needs a depth limit before layout, or a larger stack
  with one. `HtmlWorker`, `crates/flint-html/src/lib.rs`.
- **Low** — A draft whose stored source is gone (made elsewhere, or reopened on another machine)
  is converted back from what was sent, and there `!` right before a link comes back as an image.
- ~~**Low** — A reply left unsent in a conversation is kept only while the app runs: quitting
  forgets it, and an open composer that wasn't closed first. (Before this branch too.) Only the
  restart into an update saves both as drafts (`updates.rs`): ⌘Q could do the same.~~ `be7f7c3`
  Every quit does now (`quitting.rs`).
- **Low** — A force quit still loses them, and on Linux SIGTERM or a session that ends: GPUI has no
  hook for either.
- **Low** — A message that couldn't be saved or sent isn't put back when another composer was opened
  in the meantime (`close_composer_until_stored`): its text is gone. Not while quitting, when none
  opens.
- **Low** — A reply that fails to send just as its account is removed, before the account list has
  loaded again, comes back among the unsent ones, and then no quit goes through. Only seen with both
  in one step. `init` could drop replies whose account isn't in the list.
- **Low** — Undo of a sent reply overwrites a newer one started in the same conversation meanwhile
  (`reply_put_back`, `views/thread.rs`). Read in the code, not run.
- **Low** — A message that is stored but can't be queued, and whose text is then cleared, stays
  behind marked as queued and never goes out (`Outbox::queue_send`). Read in the code, not run.
- **Low** — The composer opened with ⌘N over a list redraws all the time (about 80% of a core
  on the Linux render machine; not when it's opened at launch). Before this branch too.
- **Low** — Dragging a docked reply's top edge up over the message above also selects that
  message's text.

- **Low** — Composer, a draft made in Gmail on the web with files: while its files download
  (one after another, each up to the HTTP client's 120 s), closing waits with a toast and
  there's no Cancel; ~~quitting meanwhile loses the edits~~ `be7f7c3` (quitting waits the
  same way). A file too large to fetch in 120 s
  on a slow link always fails, and the draft then can't be sent from Flint with it. ~~Emptying
  such a draft after a failed download saves it blank (without its files) instead of
  deleting it.~~ `7602009` (changed in any way it stays open until the files are here or left
  out). From the verifier of 5d333cc, 2026-12-10.
- **Low** — Discard in the outbox, then quitting before the messages are fetched again (or
  while offline): they stay as the discarded change left them, e.g. archived here and not in
  Gmail, until something about them changes in Gmail (`Outbox::fetch_again`).
- **Low** — `open_draft` doesn't check for an open composer, and `load_draft_files` doesn't
  guard against two downloads for one draft: two opens landing before the store read returns
  replace the first composer unsaved and splice the files in twice. The window is
  milliseconds (the composer covers the list once open). Same verifier.

- **Medium** — GPUI app: lists are blank for a moment at launch and on every switch between
  lists (Inbox ⇄ a group is worst going back to Inbox). Every list query (`threads_sql` in
  `queries.rs`) aggregates the whole `messages` table before filtering and limiting, and
  `folder`, `seen`, `flagged`, `important`, `category` and `att_count` sit after the inline
  `body_text`/`body_html` columns, so SQLite walks each body's overflow pages to reach them:
  a list read touches nearly every byte of the store. Measured on a 32k-message seeded store
  (20 KB bodies, 660 MB): 60 ms → 240 ms warm, 0.7 s → 17 s from a cold cache (HDD). Inbox
  runs two such scans (`inbox_overview` + `list_threads`), a group one. On top of that, only
  one list is kept across navigation (`saved_list`, and only when leaving for a thread or
  Settings), so going Inbox → group → Inbox starts from an empty `ListPage` each time, and
  launch does two round trips (`init`, then `reload_page`) before the first query starts.

- **Medium** — HTML mail, layout differences from browsers still seen in the render
  corpus (`crates/flint-html/examples/corpus.rs`, Chromium reference `dev/reference.mjs`).
  On the 3,039-message sample, 72 heights differ from Chromium's by more than 10% and 13 by
  more than half, with images stood in by sized placeholders. Blitz fixes live on the
  `flint` branch of github.com/devahschaefers/blitz (one commit each, FLINT_PATCHES.md),
  pinned in the workspace `Cargo.toml`. A final side-by-side review
  of 80 random messages rated 51 good, 25 minor, 4 bad. Known causes, by corpus id:
  - Real anonymous table boxes are missing. Consecutive non-cell boxes in a row are
    approximated (blocks stack, inline-level ones stay side by side), so `td { display:
    inline-block }` card grids don't wrap (6410931e15fcd80b, fe6920e0f862d850), and table
    rows outside a table (`table { display: block }`) sit side by side (7c9f94405d3a3fbd,
    f6e0330ea675ab54).
    `blitz-dom src/layout/table.rs`, `construct.rs`.
  - A first-row `colspan` cell in a fixed-layout table gives its width to one column, and
    a column only colspan cells cover keeps a share of the width (Chromium merges it)
    (1e5f3e67c4fd2ecb; 1e189a41f75faa68, 66aebb2463ca8bee, 92370b32215115e0).
    `blitz-dom src/layout/table.rs`.
  - A percentage-width image inside an inline-block or float makes the box as wide as the
    line (shrink-to-fit doesn't treat it as compressible) (f91b6347807ecb9b).
    `blitz-dom src/layout/inline/layout.rs`.
  - The legacy `background` attribute (a background image on `table`/`td`/`body`) isn't
    mapped, so listing and hero photos set that way are missing (66d13d2d9c5a6eee,
    8778cb96543d13f1, f799c7be29eb29c5, dcadc218a1ede8a3, cdc9f214ea30d26f).
    `blitz-dom src/stylo/presentational_hints.rs`.
  - `border-radius` doesn't clip images (round avatars come out square: 819a699139a3b33e,
    990f7874600a02a0); SVG backgrounds don't repeat. blitz-paint.
  - Colour emoji render as monochrome glyphs on Linux (a font-fallback order question;
    unchecked on the Mac) (990f7874600a02a0, 4437d06b2e4bf7f4).
  - Some templates come out with about twice the side padding and narrower two-column
    bands than in Chromium (one template: 017/035 of the final review; also 013), and a
    `margin: 0 auto` card holding a `min-width` `<center>` sits off-centre
    (cba384e877676f1f). Not yet diagnosed.
  - Long inline text with padding and a background (a highlighted run that wraps) still has
    no horizontal padding; only short ones (buttons, pills) are drawn as boxes
    (`crates/flint-html/src/boxes.rs`). Short padded spans inside text can push their line
    a few px taller (6a3cf749caf36574).
  - Collapsed borders: two neighbouring cells that both set a border on their shared edge
    show it twice (no conflict resolution).
  - A percentage `height` on an image inside a cell resolves against the cell (browsers
    treat it as auto, ca5f48ca1c59e9c3). `blitz-dom src/layout/replaced.rs`.
  - Long URLs break right after `https://`; browsers move the URL to the next line (Parley).
  - An image that fails to load shows nothing in place of its alt text.
- **Low** — HTML mail: Linux-only stand-ins. Off the Mac, missing mail fonts (Arial,
  Times New Roman...) are registered from their metric-compatible Liberation stand-ins and
  the generic serif/sans-serif put first (`crates/flint-html/src/fonts.rs`), so the corpus
  and tests match browsers; on the Mac the real fonts are used and nothing is added. Not
  yet checked on a Mac.
- **Low** — HTML mail: mail shown on paper is laid out twice (the dark look first, to check
  it), so the tallest mails (43,000 and 72,000 px; 4 of the full corpus) take just over 1 s.
  `crates/flint-html/src/lib.rs`.
- **Low** — HTML mail: images designed for a light page (a dark logo on a transparent
  background) can sit on the dark ground in mail that otherwise reads fine in the dark
  look; the contrast check only sees text. Needs an image check once images load.
- **Low** — HTML mail: in the dark look, the app stylesheet's heading sizes also apply to mail
  that styles itself dark, so an unstyled `<h1>` in a sender's dark design is body-sized
  (bf433d3dbf9159ed). `crates/flint-html/src/lib.rs` `APP_STYLESHEET`.
- **Low** — HTML mail: the render corpus's Chromium reference shows a broken-image box for
  `cid:` images (inline attachments) where Flint shows nothing (k2 group in review 3), and
  shrinks `width:100%` images in shrink-to-fit boxes to the 2x2 placeholder
  (a9fda75881b22fd6); an image chosen from `srcset` gets the default square placeholder
  instead of its sized one (5c7bebb9b0f05fa6). All are reference artifacts, not Flint
  defects.
- **Low** — Composer: the live-formatted body was tried with keys, pointer and GPUI's input
  handler on Linux only; a real input method (Japanese, dead keys, the emoji panel) and
  VoiceOver on a Mac are untried. `crates/flint/src/markdown/`.
- ~~**Medium** — GPUI app: HTML bodies are painted images (Blitz → pixels), so their text
  can't be selected or copied, links show no pointer cursor or hover state.~~ `5b92908`
  (plain-text bodies weren't selectable either; they are now).
- ~~**High** — GPUI app: plain-text mail lost its layout. Single line breaks were shown as
  spaces, so lists, signatures and footers ran together; and mail with `\r\n` line ends
  (Gmail hands many over that way) lost its paragraphs too, since only `\n\n` counted as a
  blank line.~~ `a25f8f5`: line breaks are shown as sent, as Gmail does.
  `crates/flint/src/util/plaintext.rs`
- ~~**Low** — Plain mail wrapped by the sender's program at about 72 characters (`format=flowed`
  or not) shows those breaks as line breaks, so prose stops short of the window's width.~~
  `8dc525b`: wrapped prose is rejoined. It goes by the text, not the `format=flowed` parameter
  (the parsers don't keep it), and leaves a break it isn't sure of: lists without markers, code,
  commands, addresses. So some wrapped mail, such as prose next to code, still stops short.
  `crates/flint/src/util/plaintext.rs`; test mail in `crates/flint/tests/plain_mail/`.
- **Low** — Plain mail, unwrapping still joins a few breaks it shouldn't: a comment of about 70
  characters (`# …`) with the code under it, a full line ending in `?` or `.` with a lowercase
  answer or sign-off (`yes`, `regards,`), and `pre-` / `and post-` loses its space. Keeping the
  break after a line that starts with `#` or `//`, or ends a sentence before a lowercase word,
  would cover most. `judge` also rereads the paragraph's first line for every line (slow only
  when that line is 100 KB or more). `crates/flint/src/util/plaintext.rs`. From the verifier of
  3a1f2fa, 2026-12-22.
- ~~**Low** — GPUI app: copying several paragraphs of plain mail lost the blank lines between
  them.~~ `8dc525b`: a body is one run of text. `crates/flint/src/views/thread.rs`.
- ~~**Low** — HTML mail: an inline button came out up to 2 px off its height with some fonts
  (Helvetica and Times on the Mac), and two `flint-html` tests failed there.~~ `8dc525b` (the other
  test's limit left no room for the body margin). `crates/flint-html/src/boxes.rs`.
- ~~**Medium** — GPUI app: there is no find-in-message (⌘F) for any body, HTML or plain.~~
  `bfc7085`: `crates/flint/src/views/find.rs`, `crates/flint-html/src/find.rs`.
- **Low** — Find in conversation looks through the messages only: not the reply being written
  nor the original folded under it, and a word split over two blocks (`<div>Fr</div><div>iday</div>`)
  isn't one match. `crates/flint/src/views/find.rs`.
- **Low** — HTML mail selection: a drag after a double or triple click extends by
  character, not by word or paragraph as in a browser (the window selection only knows
  word units for text it lays out itself). A caret inside an inline block (a button) counts
  as at the block's place in its line when the selection runs past it, so the whole button
  text is taken. The highlight is a translucent layer over the painted text, not behind it.
  `crates/flint/src/views/mailview.rs`, `crates/flint-html/src/select.rs`.
- **Low** — HTML mail selection: in 3 of 398 sample messages a few words of copied text come
  out in a different place than in Chromium's `innerText`, likely table-cell order in
  layout tables (9ca7de2ff56d83b6, 4aa2dcb5fd4da286, 4c0f334bddcbc4e4). Hidden preheader
  text (`font-size:0; max-height:0`) is left out on purpose, where `innerText` keeps it.
- **Low** — GPUI app: ~~unsent reply text is kept per conversation only while the app runs;
  quitting loses it (saving it as a Gmail draft would fix that).~~ `be7f7c3` Sideways scrolling in wide
  mail is checked with an injected wheel event, since computer use can't send horizontal
  scrolls; a real trackpad hasn't exercised it. `crates/flint/src/views/thread.rs`.
- **Low** — GPUI app: Blitz is slow in debug builds (100–300 ms per message, first one
  includes system font loading); `cargo run -p flint --release` is the fast path.
- **Low** — GPUI app: lists render every loaded row (a scrolling div, 50 rows per page
  fetched as you near the bottom) rather than a virtualized list; long scroll sessions grow
  the frame cost. `crates/flint/src/views/list.rs`.
- **Low** — GPUI app: an unsigned dev build changes code signature on every rebuild, so
  macOS asks again for access to the "flint Safe Storage" keychain item after each build.
- **Low** — GPUI app: the CSS spinner, enter/fade transitions and the drag-region cursor are
  not reproduced (a static ring marks in-flight sends). `crates/flint/src/views/widgets.rs`.
- **Medium** — Schema migrations run synchronously in `Store::open` before any window is shown:
  the v1→v2 table rebuild was ~15 s on a 1 GB database, and v2→v3 adds the FTS build
  (~1.5 s) plus a one-off `VACUUM` of the whole file. A splash/progress window, or running
  migrations off the main thread, would hide it. `crates/flint-core/src/db/mod.rs`.
- ~~**Medium** — Attachments are skipped entirely; a message with only an attachment looks
  empty. Needs part metadata + on-demand download. `crates/flint-core/src/google/gmail.rs`.~~
  Part metadata is stored per message (schema v5, filled in the background for older mail),
  files show as chips and download on demand, inline `cid:` images render. `731a665`, `da714c7`
- **Low** — Attachments: the download cache (`~/Library/Caches/flint/attachments`) is never
  trimmed; every file opened, and every inline image shown, stays until the folder is cleared
  by hand. Needs a cap and eviction like the image cache. `crates/flint-core/src/attachments.rs`.
- **Low** — Attachments: a download is one request under the shared 120 s timeout (Gmail's
  HTTP client, IMAP's per-command deadline), so a 25 MB file on a slow link fails; there is no
  percentage, no cancel, and the whole file is held in memory before it is written.
  `crates/flint-core/src/lib.rs` (`download_attachment`).
- **Low** — Attachments: checked only against fakes and GreenMail. Unverified on real Gmail:
  that the `fields` mask returns nested parts as expected, which status a stale attachment id
  gets (400/404/410 all trigger the refresh), and whether attached messages (message/rfc822)
  always carry an attachmentId (without one and without inline data the download fails).
  `crates/flint-core/src/google/gmail.rs`, `sync.rs` (`fetch_attachment`).
- **Low** — Attachments: which parts a body shows inline is guessed from the structure (a
  Content-ID in multipart/related, or marked inline) until the HTML is stored, so an IMAP
  message seen before its body is fetched can briefly miss a paperclip, or show one, until the
  body fill settles it. A text/html or text/plain part that carries a file name (and isn't
  marked inline) now counts as a file, not a body, on both Gmail and IMAP.
- **Low** — Attachments: the executable check is by extension and type
  (`attachments::is_executable`); on Linux nothing is quarantined, and Open / Show in Folder
  go through the desktop portal, which was not exercised (Xvfb has none).
- **Medium** — List queries scale with the mailbox, not the page. Every thread-list page and
  the smart-inbox overview aggregate all messages in scope (GROUP BY, then filter/sort/limit):
  50–100 ms per page on 21k conversations, re-run on every mail change and every scroll page.
  `list_contacts` walks every row (40 ms) on each change too. Linear in messages, so ~6 more
  accounts of similar size means 0.4–0.7 s per page and a sluggish "All accounts" view. Fix:
  a maintained `threads` table (and a `contacts` table) updated on message writes, so a page
  is an index range read regardless of size. `crates/flint-core/src/queries.rs`.
- **Low** — Full resync after history expiry fetches at most 2,000 newest missing messages
  (`RESYNC_NEW_CAP`); a longer gap leaves holes until the next pass. It also still fetches
  them with `format=full` rather than metadata-first like backfill. `crates/flint-core/src/sync.rs`.
- **Low** — `WireMessage` carries no body state, so the UI cannot tell an empty body from
  one not fetched yet. Threads fetch on open, so the gap only shows while a fresh account's
  phase-2 backfill is still running. `crates/flint-core/src/types.rs`.
- **Low** — Delta sync polls every 60 s regardless of window focus. Shorten when focused,
  back off when not. `crates/flint-core/src/sync.rs`.
- **Low** — A message that failed to send, edited and sent again from its open conversation,
  still shows its old text there until the conversation is opened again; what is stored and
  sent is the new text. `ThreadState::html` keeps a body's rendering by message id.
  `crates/flint/src/views/thread.rs`, `crates/flint/src/views/mailview.rs`.
- **Low** — A draft made in another mail app loses what the composer has no way to write
  (colours, tables, fonts) when it is edited here, and a link's address isn't in the plain
  part. `crates/flint/src/util/from_html.rs`, `crates/flint/src/util/mailhtml.rs`.
- **Low** — IMAP accounts: a search with an excluded word (`-word`) leaves the word out of the
  server's query and filters here, so mail the server finds whose body isn't downloaded yet
  shows until its body is here. `crates/flint-core/src/search/imap.rs`.
- **Low** — `has_own_reply` counts draft replies as answering the parent, while
  `cancel_send(as_draft)` un-answers it. Pick one. `crates/flint-core/src/db/`,
  `crates/flint-core/src/outbox.rs`.
- **Low** — A draft Flint knows and that is then changed elsewhere under the same Message-ID
  (another mail app; Gmail gives a new one) isn't refreshed: `upsert_messages` keeps the
  stored recipients and body, now Bcc too. Drafts from Gmail on the web synced before Bcc was
  stored don't show theirs. `crates/flint-core/src/db/messages.rs`.
- **Low** — Quoted mail loses its `<style>` block (inline styles stay), so an original laid out
  by classes is quoted plainer than it looked, and a reply names the original's in-body images
  ("[image: …]") instead of carrying them; a forward carries them.
  `crates/flint/src/util/replying.rs`.
- **Low** — IMAP accounts: where the server files sent mail by itself, its copy has no Bcc (it
  never sees one), so other mail apps don't show whom a message was blind-copied to. Flint's
  own list does. `crates/flint-core/src/imap/mod.rs` (`file_sent`).
- **Low** — Text in To, Cc or Bcc that isn't an address (shown red) holds Send back, but saving
  the draft drops it. `crates/flint/src/util/chips.rs`.
- **Low** — Composer: the word count takes Markdown markers standing alone (`#`, `-`, `>`) for
  words. `crates/flint/src/views/editor.rs` (`word_count`).
- **Low** — Drafts list: a draft with people only in Cc or Bcc says "(no recipient)".
  `crates/flint/src/views/list.rs`.
- **Low** — Replying offline to a message whose body was never downloaded leaves the original
  out of the reply (a forward is refused with a toast instead).
  `crates/flint/src/views/reply.rs` (`original`).
- **Low** — IMAP accounts: a message another client moves while a delta is scanning (after
  its new mailbox was scanned, before its old one) looks deleted for one delta and comes
  back with the next, bodies re-downloaded. Harmless but wasteful.
  `crates/flint-core/src/imap/delta.rs`.
- **Low** — IMAP accounts: if the app dies after SMTP accepted a message but before its copy
  reached Sent, crash recovery finds no copy and sends it again (Gmail's send-and-file is
  one call). `crates/flint-core/src/imap/mod.rs` (`send`, `file_sent`).
- **Low** — IMAP accounts: un-trashing puts mail back in the inbox; Gmail restores the labels
  it had, but IMAP keeps no record of where a message was before Trash.
  `crates/flint-core/src/imap/mod.rs` (`untrash`).
- **Low** — IMAP accounts: the first scan of a large account fetches the Message-ID of every
  message (about 200 bytes each) before the list fills; on iCloud-sized mailboxes that may
  take a minute with nothing visible yet. Page the first scan newest-first.
  `crates/flint-core/src/imap/mod.rs` (`ensure_anchored`).
- **Medium** — A Gmail message that comes back without a thread id is stored with
  `thread_id = ''` (`parse_message` uses `unwrap_or_default()`), and `thread_key` is
  `COALESCE(thread_id, message_id_hdr)`, which only skips NULL. Every such message of an
  account then shares the thread key `''` and shows as one conversation. Fixing it means
  storing NULL (and repairing existing `''` rows), so it waits for the schema work.
  `crates/flint-core/src/google/gmail.rs` (`parse_message`).
- **Low** — A new message (not a reply) is keyed by its Message-ID until Gmail gives it a
  thread: the send and the draft push then write Gmail's thread id, so the conversation's
  `thread_key` changes under it. A `ThreadRef` held for it meanwhile (an open thread view,
  a hidden row, a saved reply draft) goes stale and finds nothing.
  `crates/flint-core/src/outbox.rs` (`run_send`, `run_draft_put`).

- **Low** — A letter with anything laid out in it (a table in the signature, a floated picture)
  or a background keeps its writer's font and line height in the dark look: only mail with
  neither counts as plain correspondence. So does one that sets them with `!important`.
  `crates/flint-html/src/correspondence.rs`.
- **Low** — Unpinning a conversation takes up to about 2 s to show in the demo mailbox: the store's
  own write lands late. Before this branch too.
- **Low** — A letter of more than 2^30 pixels at the size shown (well over 10,000 lines at 2x)
  isn't painted, and shows in the plainer view (`MAX_PIXELS`, `crates/flint-html/src/picture.rs`).

## Fixed

- ~~**High** — A long letter was blank: its body was one texture, and past the graphics card's
  limit (16,384 px, a few hundred lines at 2x) nothing was drawn. No body's texture was ever freed
  either.~~ The body is painted and kept in slices, and only those near the window are on the
  card; they go with the message. `08b9c5a`
- ~~**Medium** — Find marks, selection and link clicks sat several px off their words toward the
  end of a very long letter.~~ They are placed by the exact scale, not by the rounded width.
  `f2fdf04`
- ~~**Medium** — A mail action's tooltip stayed after its click: Forward's over the composer, and
  Pin's still said "Pin" when it had become Unpin.~~ A click puts the tooltip away until the
  pointer comes back, and a button with a new name gets a new tooltip. `1d77b48`, `28a4fec`
- ~~**Low** — In the dark look, some of a letter's greys changed places (a fainter one came out
  brighter); a monospaced font further down a font list was missed, so tables typed with spaces
  fell apart; and large words in a line of fixed height ran into each other.~~ `3ee8614`,
  `7559ba1`
- ~~**Medium** — A plain letter whose program had set black text, a font and `line-height: normal`
  (a Mac's rich text, text copied out of WebKit) was dim grey, in Times, with cramped lines.~~
  Black is shown in the app's text color, and plain correspondence in its font with lines of at
  least 1.5. A dark-text letter with a code block no longer turns to white paper. `6487da6`
- ~~**Low** — Undo Send, and opening the "Draft" pill, put the caret before the text, not after it
  (`BodyEditor::set_value`).~~ `d013588`
- ~~**Medium** — After Esc from search or find, closing a menu, or selecting text in a message,
  what was typed next didn't go into the open draft.~~ The keys go back to it; what's selected
  in the message can still be copied. `d013588`, `dbba3a4`
- ~~**Medium** — An address holding an encoded word was sent as it was, though some readers find
  two addresses in it; one with a stray `<` or `>` was sent without it, to someone other than
  the card showed.~~ Both are refused. `08e1e12`
- ~~**Medium** — `[t](<data:…>)` was sent as a live link, `![x](javascript:…)` as an image, and
  3,000 bad links in one another took over 12 s to read.~~ They go as typed, read in one
  pass. `148faa2`
- ~~**High** — While a reply was open but its text had lost the keys (after resizing it,
  selecting text above, clicking a blank part of the card, or switching accounts), the next
  letters typed acted as shortcuts: `a` made it a Reply all, `f` opened Forward and put the
  rest in To.~~ Single-letter keys do nothing while a draft is on screen, and a press on the
  card or a switch of accounts leaves the keys in the text. `f82b23b`, `79b6250`
- ~~**High** — A name with quotes, commas or angle brackets in it (or a long one) could add a
  recipient to the header it was written in, or break it; file names likewise.~~ Names are
  written quoted and escaped, or as base64. `297bb88`
- ~~**Medium** — Reading an address list took time in the square of its length (5 s for 100 KB
  of brackets), which could stall sync.~~ One pass. `297bb88`
- ~~**Low** — `Ann <a@x.com> Lee` was read as the address `a@x.com>lee`.~~ `297bb88`
- ~~**Medium** — `[x](javascript:…)` was sent as a live link.~~ Only http, https, mailto and
  tel become links; others go as typed. `3b8ea95`
- ~~**High** — After Reply all and Esc, the "Reply to Priya…" pill reopened the reply still
  addressed to everyone, and someone added by hand to one message's reply went along to a reply
  to another.~~ Every way into a reply fills in the people it names, plus those added by hand
  for that message. `9af32c5`
- ~~**High** — A line break hidden in a received subject or name was written into a reply's
  headers, where it could add headers and recipients.~~ Line breaks are taken out when mail is
  read and again when it is written, and SMTP recipients come from the message, not its
  headers. `abe90bc`
- ~~**High** — Text that looks like HTML (`Vec<String>`, `a<b`) was missing from what was
  sent.~~ It is text everywhere. `b3cce66`
- ~~**High** — Inline reply: Send was drawn over the `/` menu and took its clicks; the menu
  opened under the first line, not by the caret.~~ `9af32c5`
- ~~**Medium** — A reopened draft changed: lists with blank lines, a list's first number, images,
  lists in quotes, text that looks like Markdown.~~ What was typed is stored with the draft
  (this machine only) and comes back as it was; drafts from elsewhere are converted, and
  checked by reading the result back. `abe90bc`, `b3cce66`
- ~~**Low** — "Edit" on a message that failed to send reopened it with the signature in its
  text, and sending it added the signature again.~~ `b3cce66`
- ~~**Medium** — Address lists with groups, comments, `;` or escaped quotes were misread, for
  Gmail and (malformed ones) IMAP.~~ One parser for both. `abe90bc`
- ~~**Medium** — Removing a recipient with ✕ took the keyboard focus away.~~ `9af32c5`
- ~~**Low** — Only the first line of a quote was marked in the plain part (`b3cce66`); Reply
  showed nothing while the message downloaded (`9af32c5`); a resting pointer selected a search
  row (`46e464e`); an excluded word also excluded longer words on IMAP (`abe90bc`).~~
- ~~**Low** — The reply composer never shows who it is replying to until sent.
  `crates/flint/src/views/thread.rs`.~~ To, Cc and Bcc head the reply card, editable. `1680e14`
- ~~**Medium** — Changing From on a reopened draft saved or sent a second copy from the new
  account and left the first in the old account's Drafts.~~ The old one is deleted once the new
  one is saved or queued. `1680e14`
- ~~**Medium** — Reopening a draft with Cc recipients and closing it saved it without them.~~
  `1680e14`
- ~~**Medium** — GPUI app: compose was a plain Markdown text area with no live formatting.
  `crates/flint/src/views/editor.rs`, `util/mailhtml.rs`.~~ The body formats as you write
  (`crates/flint/src/markdown/`): the text is still the Markdown, markers hide away from the
  caret, lists continue on Enter. `31c25f0`
- ~~**Low** — Composer: a line of dashes under text (a sign-off) was sent as a big heading, and
  a reopened draft lost its heading levels and the nesting of its lists.
  `crates/flint/src/util/mailhtml.rs`.~~ `31c25f0`
- ~~**Medium** — GPUI app: a sender's name came from the newest mail with that address, over
  the name on the message itself (`Contacts::resolve`), so one address that sends for many
  people named them all after the latest: after a Google Drive share from one person, every
  older share (`drive-shares-dm-noreply@google.com`) showed that person as its sender, in the
  lists and the open message.~~ The message's own name wins; the newest name seen only fills
  in when it has none. `dd5ee1c`
- ~~**Medium** — GPUI app: the thread view keyed each message by its Message-ID header, else
  its Gmail id, else the empty string (`message_key` in `views/thread.rs`), so two messages in
  one conversation with neither shared a key: expanding one expanded both, and they could
  show each other's rendered HTML.~~ Messages carry their row id (`MessageId`) and the
  thread view keys by it. `879e759`
- ~~**Medium** — `Db::open` opened a store whose `user_version` was newer than the build's
  `SCHEMA_VERSION`, running this build's schema block over it and reading rows it may not
  understand.~~ It now refuses such a store with an error and leaves the file alone.
  `48c841c`
- ~~**Medium** — GPUI app: "Mark all done" on the top date section of a big inbox blanked
  the list for a moment. Only part of that section was loaded, so hiding it left nothing,
  and reloads and page loads meanwhile fetched only rows that then hid.~~ The rows after
  the section are read first and take its place in one step; reloads and page loads read
  past hidden rows. `bb725b2`
- ~~**Medium** — GPUI app: "Mark all done" on a date section with more mail than was
  loaded made rows vanish, come back and vanish again. The loaded rows hid by ref; the rest
  of the section was found and archived in the background, and meanwhile infinite scroll
  and the reloads after the first write showed it again.~~ A bulk clear hides every row its
  rule covers (section and bucket, or category and its inbox bundle) until a reload that
  started after its single write lands. `80d11b3`
- ~~**High** — GPUI app: a row took a long time to leave the list after Done, so clearing
  mail by clicking Done quickly was impossible. The row went only after the archive write
  (queued behind sync on the database writer) and a full list reload (every loaded page,
  the inbox overview, contacts). Each change also restarted that reload and threw away the
  one in flight, so while you kept clicking, no reload ever landed.~~ Rows an action
  removes leave the list on click (kept off until a reload that started after the write
  lands; back on failure or undo), and list and shared reloads coalesce: one at a time,
  rerun once if changes came in meanwhile. `9aafcb0`
- ~~**High** — GPUI app: HTML mail with remote images took seconds to appear. Each render
  fetched every image itself, one at a time on the render thread, before painting anything,
  and the adaptive look fetched them all again for each layout (24–60 images per message is
  typical). 30 images at 200 ms each: 7.9 s blank.~~ Renders take images from a session
  cache or go without, and the misses are fetched 8 at a time, re-rendering as they land:
  the same message shows in 0.7 s and is complete at 1.2 s. `426549d`
- ~~**High** — GPUI app: mail that references a resource by a relative or scheme-relative
  URL (`/etc.clientlibs/main.min.css`, `//fonts.googleapis.com/css?...`) panics Blitz in
  `BaseDocument::resolve_url`, because the document has no base URL (it ends up a `data:`
  URL that can't be a base). The panic kills the single `mail-html` worker thread, so every
  HTML body after it fails and falls back to the old document view until restart. Fix: give
  every document a base URL that can't be fetched, and catch panics per job in the worker.
  Found by the render corpus (23 of the 3,039-message sample). `crates/flint-html/src/lib.rs`.~~ Every document has the unfetchable base `https://flint.invalid/` and the worker catches panics per job. `290e140`
- ~~**High** — GPUI app: HTML mail with a `<link rel=stylesheet>` in its `<head>` (Google
  Fonts and similar) renders blank. `MailNet` drops refused requests without ever calling the
  handler, and Blitz treats head stylesheets as render-blocking, so `resolve` returns early
  forever and the body lays out 1px tall. A failed fetch after "Load images" does the same.
  Fix: answer every request, with empty bytes when refused or failed. About 20% of recent
  HTML mail (83 of 400 sampled), e.g. AMC order confirmations. `crates/flint-html/src/lib.rs`.~~ Every request is answered, with empty bytes when refused or failed. `a320cee`
- ~~**High** — GPUI app: HTML mail whose first line mentions XHTML (an XHTML or HTML 4 doctype
  with `xmlns="http://www.w3.org/1999/xhtml"` on the same line), or whose root `<html>`
  declares that namespace, is sniffed by `HtmlDocument::from_html` and parsed as XML. Any
  unclosed `<img>`/`<br>` then swallows the rest of the mail as its children; a hidden
  tracking pixel at the top hides everything. Mail is text/html, so it should always go
  through html5ever (a leading `<!---->` defeats the sniff). 34 of 400 sampled, e.g. Guitar
  World. `crates/flint-html/src/lib.rs`.~~ A leading empty comment defeats the sniff; mail always goes through html5ever. `fb96dd4`
- ~~**High** — GPUI app: `MailDocument::height` measures the root box, so mail that sets
  `html, body { height: 100% }` is as tall as the 1px first-pass viewport and its content is
  cut off. Measure the scroll height (`scrollable_overflow_rect.bottom`) instead. Hidden
  behind the XHTML bug in the Guitar World mail. `crates/flint-html/src/lib.rs`.~~ `eac57ad`
- ~~**Medium** — GPUI app: mail that colors some backgrounds but not its text renders light
  on light. The app stylesheet sets `body { color: #cccccc }` for dark mode, so a box the
  sender gave `background: #f9f9f9` (and no text color) shows pale gray text on near-white,
  e.g. the SWElist daily email. Either render such mail on its own light ground or adapt its
  colors for dark mode (Spark does the latter). `crates/flint/src/views/mailview.rs`.~~ Mail that reads badly in the dark look is shown as designed on a white page; plain mail with only a dark text color is recolored and stays dark. `a0deaa2`
- ~~**Medium** — GPUI app: mail HTML goes through GPUI Kit's text view, a document renderer,
  not a browser. Layout tables are flattened to blocks, CSS is ignored, and inline `<code>` is
  unwrapped to plain text because the text view (0.9) paints it as a box over the whole
  paragraph. Newsletters read as a single column of text and images.
  `crates/flint/src/util/mailhtml.rs`.~~ Replaced by the Blitz renderer (688df86).
- ~~**Low** — GPUI app: mail that sets a dark text color without its own background reads dark
  on the dark ground. Needs a contrast pass, or a
  light page behind such mail. `crates/flint/src/views/mailview.rs`.~~ Same fix. `a0deaa2`
- ~~**Low** — A build still on schema v2 (any worktree behind main) that opens the shared
  `mail.db` writes `user_version = 2` back and stores new mail as plain TEXT without FTS
  entries; it also reads compacted bodies as raw BLOBs.~~ Those Electron builds are gone. `31e9e75`
- ~~**Low** — The IPC sender check's rejection paths (foreign frame / other origin) are
  verified by reading only; nothing in the app can produce such a sender to test against.~~
  The IPC layer went with the Electron app. `31e9e75`
- ~~**High** — GPUI app: the composer's text area collapsed to one visible line. `crates/flint/src/views/compose.rs`, `editor.rs`.~~ It fills the card and scrolls itself. `c848f2c`
- ~~**High** — GPUI app: long recipient lists, short windows and high zoom pushed Subject, Send and the footer out of reach in the composer. `crates/flint/src/views/compose.rs`.~~ Chips are capped and scroll; the card scrolls. `c848f2c`
- ~~**Medium** — GPUI app: search's arrow-key selection moved out of view, its advertised ⌘N opened a blank composer behind search, and opening a result over the composer hid the thread. `crates/flint/src/views/search.rs`, `app.rs`.~~ `c848f2c`
- ~~**Low** — GPUI app: New Message ignored the word-count setting. `crates/flint/src/views/compose.rs`.~~ `c848f2c`
- ~~**High** — GPUI app: unsent reply text vanished on leaving a conversation, and Undo Send could put the text in a different conversation's composer. `crates/flint/src/views/thread.rs`.~~ Text is kept per conversation and Undo returns it to its own. `a7c5a9a`
- ~~**High** — GPUI app: fixed-width HTML mail was clipped at the column with no way to reach the rest. `crates/flint/src/views/mailview.rs`, `crates/flint-html`.~~ It paints in full and scrolls sideways. `3831b6d`
- ~~**Medium** — GPUI app: a sideways swipe scrolled every page vertically. `crates/flint/src/views/list.rs`.~~ Pages are restricted to their axis. `b637fb1`
- ~~**Medium** — GPUI app: opening a reply near the bottom of a thread left Send below the window. `crates/flint/src/views/thread.rs`.~~ The card scrolls into view. `a7c5a9a`
- ~~**Medium** — GPUI app: at high zoom the reply toolbar ran over its corner buttons, the footer hint left the card, and the full-screen editor could collapse to nothing. `crates/flint/src/views/editor.rs`, `thread.rs`.~~ The toolbar wraps, the hint truncates, and the editor holds two lines while the card scrolls. `a7c5a9a`, `6631687`
- ~~**Medium** — GPUI app: long CC lists ran past the window, and HTML bodies ignored the page margins at high zoom. `crates/flint/src/views/thread.rs`, `mailview.rs`.~~ `a7c5a9a`, `3831b6d`
- ~~**Low** — GPUI app: the reply card's expand and close buttons sat about 7 px above the formatting toolbar. `crates/flint/src/views/thread.rs`.~~ `a7c5a9a`
- ~~**Medium** — GPUI app: returning from a thread reset the list to the top and to its first page. `crates/flint/src/app.rs`.~~ The list and its scroll handle are kept while a thread or Settings is open. `7b5ae19`
- ~~**Medium** — GPUI app: the header menu, filter and context menu ran off short windows, leaving the lower items unreachable. `crates/flint/src/views/widgets.rs`.~~ Popovers cap at the window height and scroll. `7b5ae19`
- ~~**Medium** — GPUI app: at 250–300% zoom the icon strip overlapped the page. `crates/flint/src/views/list.rs`.~~ The left page margin always clears the strip. `7b5ae19`, `85cf3a3`
- ~~**Low** — GPUI app: at 300% zoom the list header's unread count ran off the window. `crates/flint/src/views/list.rs`.~~ The account chip truncates and keeps its ✕. `85cf3a3`
- ~~**Low** — GPUI app: at 250–300% zoom the outbox banner and toast ran off both window edges, hiding Discard. `crates/flint/src/views/root.rs`.~~ They keep a window margin and truncate their text. `85cf3a3`
- ~~**High** — The renderer holds at most 1,500 messages per account (`WINDOW_PER_ACCOUNT`). Older inbox mail disappears from lists and search, threads can render incomplete, and thread actions only touch loaded messages. Fix: thread-level queries, actions, and FTS search in main over SQLite; renderer becomes a view. `src/renderer/src/store.ts`, `src/main/db.ts`.~~ Every list is a paged SQLite query answered by main (thread aggregates keyed by `thread_key`), actions address whole conversations, threads load complete on open, and search runs on the FTS index. The renderer holds no mail. `ca811c4`
- ~~**Medium** — One bad row empties the whole mailbox: `init` awaits `reloadMail`, and if `wireToMessage` throws on any message (seen 2026-09-08 when the storage-layer branch's compactor left zstd blob bodies in the shared `mail.db`, which this main returns as `Uint8Array` so `toParagraphs` calls `.split` on a buffer) the store stays empty and `subscribeOnce` is never reached, so no later `onMailChanged` recovers it. Make the mapping per-row tolerant and subscribe before the first load. `src/renderer/src/store.ts`, `src/renderer/src/lib/wire.ts`. Any build behind schema v3 shows an empty mailbox against the compacted database for this reason.~~ The renderer no longer hydrates rows up front; each view maps only what it shows, and the change subscription is set before the first load. `ca811c4`
- ~~**Low** — `queryWindow` still returns full bodies for the newest 1,500 messages per account, which now means decompressing them all on every hydration (tens of MB of HTML per call). Goes away with paged thread queries that fetch bodies per thread. `src/main/db.ts`.~~ Lists read no body columns; bodies are decoded only for the thread being viewed. `ca811c4`
- ~~**Low** — A sent thread with no recipients shows the user's own name in the list row. `src/renderer/src/components/inbox/ThreadRow.tsx`.~~ Rows say "To (no recipient)". `ca811c4`
- ~~**Medium** — Backfill fetched every message in full (`format=full`), so a mailbox was
  ~1 GB on disk and the first sync took a long time.~~ Metadata-first backfill: phase 1
  stores headers/labels/snippet for every message, phase 2 fills bodies newest first, and
  opening a thread fetches its missing bodies on the spot. `003d0d7`
- ~~**Medium** — A label action on a message another client deleted got a 404 from Gmail,
  which the outbox parked as failed, blocking the account's FIFO action lane; batchModify
  fails wholesale when any id is missing.~~ On 404 the batch is retried per message and a
  missing message counts as done; sync removes the row. `003d0d7`
- ~~**Medium** — HTML-only mail (no `text/plain` part, or a token one) had an empty
  `bodyText`, so it was invisible to body search and to any plain-text fallback.~~ Text is
  derived from the HTML at parse time; the compactor does the same for rows already
  stored. `003d0d7` `39d47ae`
- ~~**Low** — The v2 migration's table rebuild left ~1.1 GB of free pages: `mail.db` was
  2.2 GB on disk for 1.1 GB of live data.~~ `VACUUM` runs after any migration, with its
  timing logged. `39d47ae`
- ~~**High** — Failed sends looked sent: messages entered Sent before Gmail confirmed and
  failures only logged.~~ Persisted send lifecycle (queued/sending/sent/failed) with inline
  Retry/Edit. `cf51be0`
- ~~**High** — Drafts disappeared on restart and on add/remove account (`init` cleared
  memory); draft edits/deletes never reached Gmail.~~ Drafts are SQLite rows pushed to Gmail
  Drafts. `cf51be0`
- ~~**High** — Send-later lived in a JavaScript timer and recomputed recipients at fire
  time.~~ Feature removed: reliable scheduling needs a server. `5c2619d`
- ~~**High** — Archive/read/pin/move updated SQLite before Gmail with no rollback or retry;
  offline actions looked successful forever.~~ Persisted ops queue with backoff and a
  Retry/Discard banner. `cf51be0`
- ~~**High** — Expired history advanced the checkpoint and refreshed only 100 recent
  messages.~~ Full reconcile (deletions, label state, newest missing) commits the anchor
  only on success. `cf51be0`
- ~~**High** — Interrupted send could go out twice: recovery reset the op with attempts
  unchanged, so the re-check by Message-ID was skipped.~~ Unverified sends are deferred with
  an attempt counted. `c084582`
- ~~**High** — Full resync deleted a just-sent message when Gmail's listing lagged.~~ Only
  `synced` rows are reconciled. `c084582`
- ~~**Medium** — Electron: sandbox off, any URL scheme passed to `shell.openExternal`, IPC
  payloads and senders unvalidated.~~ `b0611e6`
- ~~**Medium** — Remote images loaded on open (tracking pixels).~~ Blocked by default with a
  per-message Load images control. `8a0571a`
- ~~**Medium** — `pnpm lint` fails on main with 19 pre-existing errors: `require()` in
  `scripts/ensure-electron.js`, and react-hooks rules in `ComposerModal.tsx`,
  `ReplyComposer.tsx`, `RichEditor.tsx`, `SearchOverlay.tsx`.~~ Scripts get plain JS
  rules; render-time ref writes moved to `useLatest`; search/composer panels mount fresh
  on open instead of resetting state in effects. `decb6c0`
- ~~**Medium** — No test coverage anywhere.~~ vitest suite over migration, upserts, outbox
  state machine, and history-expired reconcile. `832ca3b` `7944f99` `eb1de28`
- ~~**Medium** — Migration dedupe subquery was quadratic (minutes on a 1 GB mailbox).~~
  Indexed the old table first. `dffe8f2`
- ~~**Low** — A queued row adopted by upsert stayed `queued` with a Gmail id and could be
  sent again.~~ Non-draft copies mark the row `synced`. `c084582`
- ~~**Low** — Sending a draft that arrived via sync left the Gmail draft behind.~~ Draft
  delete resolves the draft id from the message id. `c084582`
- ~~**Low** — Discarding a failed send kept it as a local-only draft.~~ Pushed as a draft.
  `c084582`
- ~~**Low** — Ops enqueued by other ops waited for the next 10 s poll.~~ Drain loops until
  nothing is due. `c084582`
- ~~**Low** — Signature was hardcoded; hide-done and word-count toggles reset on restart.~~
  Persisted in the config table. `cf51be0`
