# Folio M4 fixes: independent re-verification (VERIFY-M4b)

Verified 2026-12-08 on lemonstuff, branch `folio` (`5780e65..9f90924`), release build, Xvfb `:96`,
NVIDIA Vulkan, scale 1, 1100×1000. **Every app launch ran in a bwrap network namespace with
loopback only** (checked first: `api.openai.com` doesn't resolve, a raw connect to an OpenAI IP
fails), with a throwaway HOME/XDG and either a private `dbus-run-session` + gnome-keyring-daemon
or no bus at all. OpenAI was always my own mock (full bodies, close times, keep-alives, silence,
echoed keys, context length) or `script/mock-openai`; only made-up `sk-mock…` keys. I drove the
app by hand with real XTEST input (xdotool) and the real CLIPBOARD. Shots: `docs/shots/verify-m4b/`.

## Verdict: pass with fixes

H-1 and M-1 to M-4 are fixed, re-run by hand. Every check script passes and the benches drop no
frames. I found one new bug that should be fixed before merge, though it's small:
**Connect or Ask crashes the app if any environment variable isn't UTF-8** (N-1, a one-line fix).
The other new findings are low.

## VERIFY-M4 findings

| # | Verdict | How I checked (real keys unless noted) |
|---|---|---|
| H-1 typing | **Fixed** | **Settings key field:** "sk-bad 12", Space, PgDn/PgUp, Home/End, arrows, 9 → 11 masked chars, page still 5; ⌘A ⌘V pasted a key; ⌘C copies nothing (masked: good). **Ask field:** typed text, then Space, Home, `Q:`, End, `x`, ←←, `y`, PgUp/PgDn/↑/↓/End, `123` → `Q:What does this mean?y x123`; ⌘A ⌘C copied exactly that; the page and the document selection were kept. Then ⌘A ⌘V plus ` χ² ok  7`: the mock got `My question: Pasted: why 2018? χ² ok  7` **byte for byte** (double space and Unicode too). **Find:** `polarization 12` with the reading keys → `polarization 12 9`, view unmoved (pixel-compared). **Go to Page:** digits, Space, BackSpace, arrows stay in it, Return → p. 12; Esc cancels. **Esc** in the idle Ask field closes the panel. |
| M-1 locked keyring | **Fixed** | Keyring locked from session start: asking shows "The keyring is locked" with Unlock… / Try Again and sends 0 requests (`locked.png`). **Unlock…** brought up the real GNOME prompt (gcr-prompter, activated on my private bus, `unlock-prompt.png`). The password unlocked it and the question was asked again by itself (1 request, reused file id). **Disconnect** while locked says "…locked, so the key is still in it", and `SearchItems` still finds the item (`disconnect-locked.png`). A lock taken mid-launch doesn't stop asking: the key is already in memory. That is fine. |
| M-2 Stop in silence | **Fixed** | Headers, then nothing: the server saw the close **57 ms** after Esc (check-ask: 26 ms). No `folio-ask` thread is left. |
| M-3 limits | **Fixed** | Defaults with a `: ping` every 2 s after one word: closed at **60.04 s** (29 pings ignored); "OpenAI stopped sending for 60 seconds. What came is kept". `FOLIO_ASK_LIMITS=6,4,10`: first-word cut at 6.01 s; a 1-token/s stream cut at 10 s, Word0–9 kept (`timeouts.png`). |
| M-4 >50 MB | **Fixed** | 55 MB paper copy opened at p. 40 (pages 37–43 never in memory): no upload, the text of pages **37–43** (37,593 chars), and the note "55 MB, over OpenAI's 50 MB limit". |
| L-1 base URL | **Fixed**, residue | Refused, with nothing sent: `LOCALHOST`, `localhost.`, `localhost.evil`, `127.0.0.1.nip.io`, `[::ffff:127.0.0.2]`, `[0:…:1]`, `127%2e0.0.1`, `localhost:1@127.0.0.2`, `127.0.0.1:8777@127.0.0.2`, `\@` forms, `2130706433`, `127.1`. Accepted, and stayed on loopback: `localhost`, `[::1]`, `HTTP://`, `…#@127.0.0.2`, `…?@127.0.0.2`. A decoy on 127.0.0.2 got nothing. **Residue (N-2):** `HTTP(S)_PROXY`/`ALL_PROXY` sends the loopback dev call through the proxy as CONNECT, then plain HTTP inside. My fake proxy read `Authorization: Bearer sk-mock…` in the clear. `NO_PROXY=127.0.0.1` avoids it. |
| Live guard | **Holds** | Real OpenAI is reachable only with no `FOLIO_*` variable at all, or with `FOLIO_LIVE=1` exactly (plus any other `FOLIO_*`). A dev base always wins over LIVE. `FOLIO_LIVE=true`, `FOLIO_OPENAI_BASE=` (empty) and any other `FOLIO_*` (scripts, render.sh, benches) are refused, and a refused base never falls back. check-ask's no-base and `127.0.0.1@example.com` runs sent nothing. Caveat: a plain `cargo run` with no `FOLIO_*` is a "reader's launch" and uses the owner's keyring key; that is intended. |
| L-2 error text | **Fixed** | A 400 echoing the key, `http://alice:hunter2@proxy.example/v1?token=abc123` and 500 chars showed as "Bad request with key [key] sent to http://proxy.example/v1 and the document said: secret words…" (`context-and-redaction.png`). A 401 echoing the key in Settings shows only the calm line. No key, `hunter2` or `abc123` appears in any app log, store or home file. |
| L-3 sealed file | **Better, overstated** | `secrets.key` is gone; the file is 0600 in a 0700 folder. My 20-line Python script **decrypted it offline** from the file + `/etc/machine-id` (world-readable, 0444) + uid + `$HOME` path. So a copy of `~/.config` alone is safe. But anyone who also has `/etc` has the key: any local user, a whole-disk image or a `/` backup (here `/home` and `/etc` are one filesystem). DECISIONS' "a disk image read on another machine" and "another user" are not defeated by the crypto (file mode stops the second). N-3. |
| L-4 context length | **Fixed** | Its own note ("more than the model reads at once… sent the text of the pages") and its own error, not the 50 MB text. |
| L-5 thread as sent | **Fixed** | Stopped with nothing: dropped. Timed out mid-answer: resent as `Thinking about it\n\n[This answer was cut short.]`. A failed first question's passage rode with the next question. |
| L-6/L-8 | Code read | 60,000-char cap and a streamed upload are present; check-ask covers both. Not re-attacked. |
| L-7 stamp / L-2 hyphens / L-4 ragged | **Fixed** | Whole-paper ⌘A ⌘C (433,503 chars): `arXiv:1807.06209v4…` comes after page 1's footnotes, before page 2. `polarization-sensitive` ×4, `polarization-sensitive-bolometer-only` ×1. images p. 10 (real drag): the Foreword runs on whole ("surreal to the sublime"), `EARTH AS ART` is whole. Nit: "Lawrence Friedl NASA Earth Science" joins its two signature lines. |

## New findings

| # | Sev | Where | Finding |
|---|---|---|---|
| N-1 | **Med** | `folio-core/src/ai/net.rs:33` | `base()` calls `std::env::vars()`, which **panics if any variable isn't UTF-8**. With `ODD_VAR=caf\xe9` in the environment, Connect killed the app (exit 101, `panicked at …/std/src/env.rs`). Ask calls the same function (`ask.rs:530`). Use `vars_os()` and skip what doesn't decode. |
| N-2 | Low | `ai/net.rs` (ureq proxy from env) | The dev base honours proxy variables: the bearer token crosses the proxy in plain HTTP (above). A dev run without `FOLIO_SECRETS` reads the **real** keyring key, so a dev run behind a corporate proxy leaks it. Disable the proxy for loopback bases. |
| N-3 | Low (doc) | DECISIONS M4 "Threat model" | The derivation adds no secret beyond `/etc/machine-id`; say "defeats copies of the home folder only". |
| N-4 | Nit | `settings.rs:73` | A key with a space says "they start with “sk-”" although it does. |
| N-5 | Nit | Settings / Ask cards | "the GNOME Keyring is locked…" starts lower-case (two messages). |
| N-6 | Nit | Ask limits text | "It was still going after 1 minutes" (seen with a 10 s test limit; the 15-minute default reads fine). |
| N-7 | Low UX | Settings Connect | While the keyring waits on its own prompt (here, creating a first keyring), Settings says "Checking the key with OpenAI…" for as long as it waits (>26 s). |

## Regressions and hygiene

- Reading keys after the fields close: Space pages, ↓ scrolls, ⌘A selects the whole document and ⌘C copies it (433,503 chars). Real drag selection, the pill, ⌘↩ and citations all work.
- `cargo test --workspace`: **190 passed, 0 failed, 1 ignored** (folio 27, folio-core 116, folio-engine 40, pool 7). `cargo clippy --workspace --all-targets`: **0 warnings**.
- In the sandbox, every check passes:
  - `check-typing` 13/13 and `check-ask` 31/31;
  - `check-text` 18, `check-nav` 9, `check-panels` 4, `check-names` 6;
  - `check-store-corrupt` 6, `check-store-lock` 6;
  - `check-watchdog` pass and `check-secrets` ok.
- `crates/`: 0 lines of diff vs `main`; `AGENTS.md` and `tools/` are untouched. History since 5780e65 holds only made-up keys (`sk-mock-…`, `sk-test-…`, `sk-proj-ABCD…`, `sk-live-0123…`).

## Bench (bench-scroll, focused window, sandboxed; PERF.md in brackets)

| measure | mine | PERF.md |
|---|---|---|
| ask, streaming 20k ↓ / ↑ / 60k ↓ (×3) | 0/0/0 dropped; max 16.98–18.45; settle 35–40 / 0 / 36–39 ms | 0; ≤19.2; 33–53 |
| ask, streaming 150k ↓ / ↑ (×3) | **0 / 0 dropped**; max ≤19.0; blank 1, 1, 2 ↓; settle ↓ **87.7, 87.5, 40** ms, ↑ 28–32 | 0; 1 blank; 32–52 |
| warm 20k / 60k, long 150k ↓↑ (×2) | 0 dropped everywhere; max ≤19.7; settle 39–51 ms | 0; ≤19.1; 36–59 |

The dropped frames from VERIFY-M4 are gone. Two of the three fast fling-down landings took ~88 ms
to turn sharp, against PERF's 32–52 (fresh pages; within "no blank, no stutter").

**Streaming latency.** I timed the gap from the mock writing a token to the first pixel change in
the answer area (XGetImage every ~4 ms):
- **one token a second:** 9–44 ms, median 36 (1–2 frames);
- **20 tokens a second:** updates come in batches, at most **135 ms** behind (the 120 ms
  coalescing).

It reads as smooth streaming, with no visible lag (`panel-streamed.png`).

## Look

- **The pill** (`pill.png`): in body text it is almost always the round margin button. That holds
  even for a selection ending on a short line like "(2020).": the 26 px pill is taller than a
  line, so the spot beside the end overlaps the lines above and below. The button covers no text
  and is clearly aligned with the last line. But the word "Ask" is now rarely seen, and a bare
  sparkle in the margin is less discoverable. Consider letting the side pill overlap the line
  gap, or a shorter pill.
- **The locked and timeout cards** are calm, specific and have actions (`locked.png`,
  `timeouts.png`). Only the latest failed turn offers Try Again.
- **Citations** are now accent-coloured links.
- **The panel** wraps well.
- **Settings:** Esc now closes the sheet.

## Gaps

- macOS Keychain and Wayland: not tested.
- Real OpenAI: not called, by design.
