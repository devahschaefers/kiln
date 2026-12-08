# Folio VERIFY-M3 fixes + M4 (Ask AI): independent verification

Verified 2026-12-08 on lemonstuff, branch `folio` (`a51a282..7a95f17`), against SPEC §1, §4 (M4)
and §5. Release build, Xvfb `:96`, NVIDIA Vulkan, scale 1, 1100×1000. Throwaway HOME/XDG/store/instance
folders, and a **private D-Bus session with its own gnome-keyring-daemon**, so the app's default
key path (the Secret Service) ran for real without touching the owner's keyring. OpenAI was always
`script/mock-openai` or my own mock, which saves every request's headers and full body and adds
malformed SSE, a 20 MB event, byte-by-byte chunks, keep-alive-forever, stall, 503, HTML 502,
`model_not_found`, region, context length and an error message echoing a key. I drove the app
with real XTEST input (xdotool) and the real CLIPBOARD (xclip). Screenshots: `docs/shots/verify-m4/`.

## Verdict: fail, one fix away

Every VERIFY-M3 finding is fixed (L-2 and L-4 leave small residues), and plain prose did not regress.

Ask AI mostly works and is careful:
- the key stays in the keyring;
- nothing is sent before a question;
- requests carry exactly what the spec says;
- errors are calm;
- the file id is reused across launches and re-uploaded when it's gone.

**But a question can't be typed by hand:** Space in the Ask input pages the document and never
inserts a space (H-1). `check-ask` can't see it because `askq:` sets the field directly. Fix H-1
before M4 lands. M-1 to M-4 should follow soon; none of them leaks the key.

## Build hygiene

- `cargo build --release` ok.
- `cargo test --workspace`: **176 passed, 0 failed, 1 ignored** (folio 25, folio-core 105, folio-engine 39, pool 7).
- `cargo clippy --workspace --all-targets`: **0 warnings**.
- `script/check-secrets` (private bus) ok; `check-ask` **24/24**; `check-text` 15/15; `check-store-corrupt` 6/6.
- `crates/`: 0 diff vs `main`. `AGENTS.md` and `tools/` are untouched since a51a282.
- History holds only made-up keys (`sk-mock-…`, `sk-test-…`) and nothing private. The largest
  files are the builder's seven M4 PNGs (0.7–0.9 MB each).
- Dev overrides are env-only:
  - `FOLIO_OPEN` steps, including `aikey:` (which logs `aikey:…`);
  - `FOLIO_SECRETS`;
  - `FOLIO_OPENAI_BASE`, http loopback only, but bypassable (L-1).
- Process note: two of my guard probes hit the fallback to `https://api.openai.com` with a made-up
  key (`GET /v1/models`, 401; no PDF, no real key). I then set a dead `ALL_PROXY` for every later run.

## VERIFY-M3 findings

| # | Verdict | How I checked |
|---|---|---|
| M-1 stacked scripts / fractions | **Fixed** | paper `meffν,sterile` (was `m e ν,ffsterile`). spec p. 134 reads the numerator line, then the denominator, and "miterLength" is found (1, pdftotext 1). |
| M-2 "χ2" | **Fixed** | Index: χ2 61 (pdftotext 59), σ8 94/94, h2 76, Mpc−1 55 (raw pdftotext 46/46). |
| M-3 tables row-wise | **Fixed** | spec p. 104 Table 40: `Key⇥Type⇥Value` / `C0⇥array⇥(Optional)…`, row by row. |
| L-1 shift-click from caret | **Fixed** | Real click, then shift-click 5 lines down on paper p. 1, then Ctrl C: the whole span. |
| L-2 compound hyphens | **Fixed, residue** | p. 5 keeps "polarization-sensitive" ×2. "polarizationsensitive-bolometer-only" (a double compound) and spec "endof-line" ×2 remain; pdftotext gives the same. |
| L-3 /Rotate 90 | **Fixed** | Crafted rotated page reads line 1 → 20 in order. |
| L-4 ragged-right | **Mostly** | images p. 10 Foreword runs on, except one break ("surreal to / the sublime"). "E ARTH AS ART" is still letter-spaced. |
| L-5 char cap | **Fixed** | 100k-glyph page: all of it readable. 300k page: "Page 1 has more text than Folio reads (its first 200,000 characters): the last 99,989 can't be selected or found." |
| L-6 copy wait | **Fixed** (code) | Gives up after `COPY_WAIT` = 12 s (`text.rs:20`). |
| L-7 mailto | **Fixed** | Fake `xdg-open` received `subject=Hi%20there&body=Line1%0ALine2`. Address `%0A` and cc CRLF were refused, `attach` dropped, `+` kept as `%2B`. |
| L-8 drag-edge autoscroll | **Fixed** | Real drag past the bottom edge: the view kept scrolling (p. 4 → 5) while the pointer held still. One abrupt single jump out of the window didn't start it. |
| L-5 (M2) corrupt store | **Fixed** | Random bytes: the notice shows on the start screen and lasts more than 6 s, and the file is set aside as `<name>-unreadable-<ms>.sqlite`. The text overflows its pill (UX 6). |
| N bench-find wording | **Fixed** | "found" vs "first_shown_ms" now documented. |

Regression spot-check against pdftotext:
- **counts are equal** for paper "Planck" 872, "multipole" 157, "ΛCDM" 312, "efficien" 60, "field" 26, and spec "stream" 1,332;
- "the" (whole words): 4,364 vs 4,371.
- The p. 5 paragraph and two-column copy are exact (`check-text`).
- New: the sideways arXiv stamp on paper p. 1 copies **between abstract lines 3 and 4** (L-7 below).

## Security and privacy

| Check | Result |
|---|---|
| Where the key lives | Secret Service item `login/N` with `xdg:schema`, `service=Folio` and `account=openai-api-key`; Settings says "kept in the GNOME Keyring". Without a bus: `~/.config/folio/secrets/{secrets.sealed,secrets.key}`, ChaCha20-Poly1305, files 0600, folder 0700, but the sealing key sits beside the sealed file (L-3). |
| Key in logs / store / output | Grepped every app log, dev output, SQLite file, home folder and `check-ask` output: **absent**. SQLite holds only the last 4 characters and an 8-byte SHA-256 tag. Nothing that holds it derives `Debug`. The Settings field is masked. |
| Authorization | Only in the `Authorization` header; logs show path and status only. OpenAI's own error text is shown unredacted (L-2). |
| TLS / destination | Default `https://api.openai.com/v1`. The override is http loopback only, but bypassable (L-1). ureq honours `HTTPS_PROXY`/`ALL_PROXY` (CONNECT keeps TLS). |
| Nothing before asking | Selecting, the pill, Ctrl+Enter, the context menu, the panel and typing: **0 requests**. Connect sends one `GET /models`. |
| What is sent | Upload: multipart with `purpose=user_data`, a 30-day expiry, and the file named by **basename only**. Question: instructions, `input_file` id, "The document is "paper.pdf", 73 pages", the selection, its page and ~1,500 characters around it. Headers: `User-Agent: Folio/0.1.0`, `accept-encoding: gzip`. **No paths, usernames or other documents.** Follow-ups resend the thread, not the PDF. |
| Disconnect | Keyring `SearchItems` went 1 → 0, and Settings went back to the key field. |
| Locked keyring | **Reads as "not connected" (M-1).** |
| Answers | Remote images are never fetched (`![](http://127.0.0.1/pixel.png)` produced no GET: GPUI has no HTTP client). Links open only after `links::check` (http, https or mailto). |

## Findings (by severity)

| # | Sev | Where | Finding |
|---|---|---|---|
| H-1 | **High** | `folio/src/app.rs:99` | **Space in the Ask input is PageDown.** The binding lives in the app's key context, which encloses the panel, so it beats the text input. Typed "What does this mean?" with XTEST; it was sent as `Whatdoesthismean?` and the page moved 5 → 8 (`space-bug.png`). Arrows, Home, End and Backspace do edit the input. |
| M-1 | Med | `ai/secrets.rs:287–320`, `settings.rs:139` | **A locked keyring.** With the private keyring locked, `SearchItems` with Folio's three attributes returns nothing; without `xdg:schema` it returns the item as locked. So no unlock prompt ever appears: a connected reader asking gets "Connect OpenAI to ask" while Settings still says connected. Disconnect would treat the same not-found as removed and report "The key was removed" while it stays (code path, not run). |
| M-2 | Med | `ai/net.rs:139–148`, `:55` | **Stop during silence doesn't close the stream.** Cancel is checked only when a read returns. After Stop on a stalled answer, the socket and a `folio-ask` thread stayed open until the app quit 16 s later; it could have been up to the 300 s read timeout. On OpenAI a reasoning model that is "thinking" keeps generating, and billing, until the socket closes. Mid-stream, Stop does close it within ~0.25 s. |
| M-3 | Med | `ai/net.rs:55` | **No overall timeout.** Keep-alive comments every 5 s left the answer "streaming" indefinitely (20 s observed); only Stop ends it. Pure silence shows "streaming" for 5 min 29 s before "Can't reach OpenAI". |
| M-4 | Med | `folio/src/ask.rs:415–424` | **The text fallback sends only pages already in memory.** A 57 MB PDF sent "the text of 1 of its 73 pages" (p. 5 only), not ±3 pages, because pages not yet read or indexed are skipped. The note still says "the pages around the selection". |
| L-1 | Low | `folio/src/ask.rs:215–217` | The guard reads the host before `@`: `FOLIO_OPENAI_BASE=http://localhost:1@127.0.0.2:P/v1` passed, and the key went over plain HTTP to 127.0.0.2. A rejected base silently falls back to the real API, which is a footgun for test keys and PDFs. Env-only. |
| L-2 | Low | `ai/openai.rs:254,278` | OpenAI's raw message is shown and kept: "Bad key sk-proj-ABCDEFGHIJKLMNOPQRSTUVWX in message" appears in the panel (`errors.png`). DECISIONS says kiln-net redaction applies. |
| L-3 | Low | `ai/secrets.rs:55,77` | The sealing key sits in the same `~/.config/folio/secrets/` folder: a dotfiles sync or a folder backup carries both. Documented as no defence against the same user, but the "backup" benefit holds only for single-file copies. |
| L-4 | Low | `ai/session.rs:88,126`; `ask.rs:476` | On `context_length_exceeded` the retry says "The PDF is 9 MB, over OpenAI's 50 MB limit". |
| L-5 | Low | `ask.rs:432`, `openai.rs request` | Failed and stopped turns are resent in follow-ups: two failed questions went as `assistant: ""`, and a stopped answer is resent as if complete. |
| L-6 | Low | `ask.rs:487` | Answers have no size cap. A 4 MB one-line answer froze the UI for more than 75 s (100 % CPU, 870 MB RSS). Only an adversarial server sends this; 150k characters in paragraphs flings fine. |
| L-7 | Low | `folio-engine/src/text.rs` (rotated runs) | The arXiv margin stamp lands mid-abstract on paper p. 1 (pdftotext puts it first). It may come from the L-3 fix; not compared against the old build. |
| L-8 | Low | `session.rs:51`, `openai.rs:upload_body` | An upload holds the PDF twice (read, then copied into the multipart body): up to ~100 MB at 50 MB. |
| N | Nit | — | `[p. 9999]` becomes a link (clamped to the last page). `\rm` is left raw ("χ²_(rm eff)"). The nearby text glues across its seams ("(2020).Before"). `kiln_net::redact` keeps URL userinfo. Settings' "OpenAI doesn't keep the answers" overstates `store:false` (abuse-monitoring retention still applies). |

## Ask flow (real input unless noted)

| Step | Result |
|---|---|
| Pill | Appears ~0.3 s after the drag, under the selection's end; it covers a word of the next line (`pill.png`). A click opens the panel and sends 0 requests. |
| Ctrl+Enter / context menu | Both attach the new passage; "Ask about This… Ctrl+Enter" (`context-menu.png`). |
| Streaming, Markdown | Bold, ordered and bullet lists, a fenced code block with its language, a table, `$\frac{a}{b}$` → a/b, `$$…$$` on its own line, "$5" left alone (`answer-markdown.png`). |
| Follow-up | `developer, user(doc), user(q1+passage), assistant, user(q2)`, the same file id, no re-upload. |
| Stop / Esc | Keeps 44 characters, and the mock logged the client closing within ~0.25 s; Esc stops too (`night-streaming.png`). See M-2 for silence. |
| New thread / Copy | The thread clears. Copy put the 539-character Markdown, as written, on CLIPBOARD. |
| Citations | `[p. 5: "Before summarizing"]` jumped to p. 5, and the words glowed (`citation-glow.png`). |
| File id | Reused in later launches; a restarted mock ("No such File") led to one re-upload and an answer. |
| Fallbacks | Upload 413 or 500, or over 50 MB: the pages' text is sent instead, with a note (M-4). The model setting is honoured (`gpt-6-luna`). |
| Errors | 401, 429 + `Retry-After: 12` / HTTP date ("4 minutes"), quota, 500, 503, HTML 502 ("busy"), `model_not_found` (+ Open Settings), region, offline ("Can't reach OpenAI"), `response.failed` (keeps partial), `incomplete` ("stopped early") — all calm (`errors.png`). |
| SSE | Multi-line `data`, CR-only lines, a broken UTF-8 line, bad JSON, a 20 MB line (dropped, then "after-huge" shown), byte-by-byte CRLF chunks: all as specified. A stream that ends without `completed` says "connection closed before the answer was finished". |
| Stall | Silence: "streaming" for **5 min 29 s**, then "Can't reach OpenAI" (read timeout), partial answer kept. |
| Disconnect, re-connect | The keyring item is removed. A pasted key is masked, checked, and stored again. |

## Bench (bench-scroll ×2, focused window; PERF.md in brackets)

| measure | mine | PERF.md |
|---|---|---|
| ask, streaming: 20k ↓ / ↑ / 60k ↓ dropped, max gap | 0/0/0; 18.4–21.7 ms; settle 33–51 ms | 0/0/0; ≤18.9; 32/0/40 |
| ask, streaming: 150k ↓ / ↑ | **2, 0 / 4, 6 dropped**; max 24.7–30.2 ms; 1 blank in each ↓ | 0 / 0; 18.0 / 17.9; 2 blank |
| warm 20k / 60k; long 150k ↓↑ | 0 dropped everywhere; max ≤ 20.4 ms; settle 39–56 ms | 0; ≤ 19.1; 36–59 |
| finished answer 10k / 40k / 150k chars, then 20k + 150k flings (my mock) | 0 dropped, max ≤ 18.9 ms | — |

The fast flings with an answer streaming drop up to 6 of ~500 frames (≈1 %), worse than PERF.md's
0. That is under 30 % off by time, but not "no dropped frames".

## UX against "better than Preview"

1. **H-1** makes typing a question unusable. This is the first thing every reader does.
2. Citations are drawn as faintly underlined body text; they are hard to see as links (`answer-markdown.png`). Preview has none, but "p. 5" should look tappable.
3. The pill sits on the next line's text.
4. The quoted passage is clipped mid-word without an ellipsis ("B-mode polarization spec").
5. With Settings open after Connect, Esc and Ctrl+Q did nothing until the sheet was closed with ×. Esc with the Ask input focused and idle didn't close the panel.
6. The corrupt-store notice runs past its pill ("…Your PDFs are untouch", `corrupt-notice-overflow.png`).
7. The context menu's "Ctrl+Enter" touches the menu's right edge.
8. "What is sent" is told only the first time the panel opens, and never again.

## Gaps

- macOS Keychain: not built here.
- Disconnect with a locked keyring: follows the code path, not run.
- No GNOME prompter on the private bus, so the unlock dialog itself was never seen.
- Real OpenAI streaming (event mix, reasoning silences): only mocked.
- Wayland: not tested.
