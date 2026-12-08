# Folio M5, VERIFY-M4b fixes and Sign in with ChatGPT: independent verification (VERIFY-M5)

Verified 2026-12-08 on lemonstuff, branch `folio` (`c43ce9e..056235b`), release build, Xvfb `:96`,
NVIDIA Vulkan, scale 1. **Every Folio launch ran in a bwrap network namespace with loopback only**
(checked first: no DNS, `connect` to an OpenAI IP gives "Network is unreachable", `curl
https://auth.openai.com` fails). Most launches also had a throwaway HOME/XDG and no session bus.
Sign-in and API traffic only reached `script/mock-openai`, `script/fake-browser` and my own probes:
- an adversarial callback client: odd paths, forged state, replays, slow-loris;
- a 4-process refresh race;
- non-UTF-8 environment variables.

Only made-up `sk-mock…` keys were used. I read OpenAI's siwc pages myself (read-only fetch of
token-sharing-open-source and its sign-in, token-reference, profiles-and-sessions,
errors-and-recovery, preview-limitations and models-and-inference pages, plus ui-ux-guidelines)
and compared the code with them line by line. Pictures: `docs/shots/verify-m5/`.

## Verdict: pass with fixes

Sign in with ChatGPT follows OpenAI's docs closely and holds up to attack on every point that
matters for credentials:
- PKCE, state and nonce are right; the ID token is checked against the JWKS;
- the listener is 127.0.0.1-only and single-use;
- refreshes are serialised across processes;
- revocation happens on sign-out;
- tokens never appear in the clear.

Two medium findings should be fixed before merge:
- **M-1:** one slow local connection stalls the sign-in callback, and with it Cancel and the
  timeout.
- **M-2:** on Linux/X11, Copy Page as Image puts an empty string on the clipboard but says it
  copied the page.

One builder claim is false: **check-typing fails as committed**. Sign-in moved the key field, and
the script wasn't updated (L-1). The M5 reading modes, motion and accessibility work as described,
with 0 dropped frames. The VERIFY-M4b items are fixed.

## 1. VERIFY-M4b items

| # | Verdict | How checked |
|---|---|---|
| N-1 non-UTF-8 env | **Fixed** | `net.rs:50` uses `vars_os`. check-ask: Connect + Ask with a non-UTF-8 variable, exit 0. Mine: `ODD_VAR=caf\xe9` and `FOLIO_ODD=\xff`, a full sign-in: signed in, exit 0 |
| N-2 proxy | **Fixed** | `net.rs:245` and auth `Http::new` use no proxy for loopback. check-ask: proxy vars set, 2 requests went direct, 0 to the proxy |
| N-3 threat-model text | **Fixed** | DECISIONS:467-477 now says "defeats a copy of the home folder only" |
| N-4..N-6 messages | **Fixed** | `settings.rs:583` order (spaces checked after `sk-`), `capital()`, the minutes wording (unit test) |
| N-7 keyring wait | **Fixed** | check-ask: "Waiting for the keyring… It may be asking…" |
| Pill discoverability | **Better** | The selection ending "compared to 2015." now shows the worded "✦ Ask" pill in the margin (`pill.png`) |

## 2. Sign in with ChatGPT (security)

| Area | Verdict | Evidence |
|---|---|---|
| Registration params | **OK** | `client_id=dynamic_agent_client`, `agent_name_hint=Folio` only when new, `ext_agent_host_id` (UUIDv4 URN, made once, kept across sign-out), the docs' 6 scopes, `resource`. Re-auth uses the saved `oaiapp_…`, `login_hint`, and `id_token_hint` only while signed in (check-signin) |
| PKCE / state / nonce | **OK** | S256; the verifier is 64 random bytes (86 chars); state and nonce are 32 bytes each (`ring` SystemRandom). Captured authorize URL: state/nonce/challenge are 43 chars |
| Loopback listener | **OK, but M-1** | Bound `0100007F` (127.0.0.1) only, on a random port. Answers: `/`, favicon, POST, `/AUTH/CALLBACK`, `..`, absolute-form → 404; missing or forged state → 400 (sign-in waits on); a 40 KB head → reset; binary → dropped. After a good callback the port is **closed** (a replay gets ECONNREFUSED). `error=access_denied` is only honoured with the right state |
| Callback rules | **OK** | A new registration without `client_id` is refused; re-auth with another `client_id` is refused; the subject must match (check-signin) |
| ID token | **OK** | RS256 only, key by `kid` from the discovered JWKS, iss/aud/exp/iat(±5 s)/nonce/sub/sid. Unit tests cover `alg:none`, HS256-forged, unknown kid; check-signin covers a bad signature and a bad nonce. Nit: `aud` arrays are accepted without `azp` |
| Discovery | **OK** | Issuer must match; endpoints must be https on `*.openai.com` (loopback only for a dev issuer) |
| Token storage | **OK** | One record in the secret store only. My runs: 0 of 26 handed-out tokens/codes in any log, store, home or output file; check-signin: 0 of 41. `Creds` isn't `Debug`; the URL is never logged |
| Refresh race | **OK** | 4 Folio processes × 2 questions, 60 s tokens, one sealed store: 9 refreshes, all with the current token, 0 `refresh_token_reused`, 8/8 answers. Unit test: 2 accounts × 8 threads. But the lock fails open (L-3) |
| Rotation | **OK** | Access, refresh, expiry and scopes are replaced together and saved before use; no `scope` on refresh |
| Sign-out | **OK** | Revokes at the discovered `revocation_endpoint` (token, hint, client_id), up to 4 tries; clears either way; says when unconfirmed; keeps the registration and host id |
| Preview limits | **OK** | Mock-checked: `store:false`, `stream:true`, a `developer` role, no refused fields, no `previous_response_id`, no Files API, inline `file_data`; ≥50 MB or too-large/too-long → page text; the models are `GET /v1/models` `.models[visibility=list]` in order |
| Who pays | **OK** | A lapsed plan (ChatGPT forgot the session) never falls back to the key (`signin.rs:173-191`, check-signin "forgot"). An explicit sign-out moves to the key and says so |
| Errors | **OK** | usage_limit (also mid-stream) shows Manage Usage first; not eligible, chatpass and `{"detail"}` are handled; a 401 refreshes once; `invalid_client` forgets the registration |
| check-signin | **35/35** | In the sandbox (with the corpus reachable) |

## 3. M5 features (driven: dev steps for pictures, real XTEST keys and pointer for behaviour)

| Feature | Verdict | Notes |
|---|---|---|
| Single / continuous / two-up / cover | **OK** | Ctrl+1/2/3 by real keys; PgDn turns in single mode; the cover sits alone on the right, rows meet at the spine (`modes.png`) |
| Rotate | **OK** | Quarter turn, layout swapped, 92% fit |
| Presentation | **OK** | Ctrl+Shift+F: black surround, Right turns 5→6, the pill hides after ~3 s and comes back on pointer movement, Esc restores. Real fullscreen isn't observable on Xvfb (no WM) |
| Animated zoom = jump | **OK** | Pixel-identical end frames, animated vs `FOLIO_REDUCE_MOTION=1`: two zoom steps, Fit Page, a link, Back, Find Next (with pauses). Nit: Find, Next, Next fired with no pause land differently with reduce motion (the match ends up on the bottom edge) |
| Crossfade, indicator, scrubber | **OK** | Indicator "5 of 73"; the scrubber shows "Page 3,361 of 5,364" with a preview on huge.pdf. The crossfade was judged only through bench-scroll's motion timings (not frame-captured) |
| Reduce motion | **OK** | Settings switch and env; instant ends identical (above) |
| Open Recent | **macOS only** | L-4: on Linux GPUI draws no menu bar, so Open Recent can't be reached |
| Window geometry | **OK** | 777×666 @210,160 → quit → relaunch at 777×666 @212,160 (2 px drift) |
| Save a Copy | **Partly checked** | No file chooser in my bus-less sandbox, and nothing was said: an error from the prompt is dropped silently (`app.rs:980`, L-4). Copying itself was not exercised |
| Copy Page as Image | **Broken on X11** | M-2 |
| Print | **Documented** | DECISIONS M5 gives a sound reason |
| Drop highlight | **OK** | Dashed frame plus a "Drop to open" pill over a document; the start card lights up |
| Tiny / huge | **OK** | 420×520: the zoom group goes and the title fits. 2400×1500: Fit Width stops at 250% |
| Tab focus | **OK** | Real Tab moves sidebar → open → page field → − → zoom %… with a 2 px ring (`tab-focus.png`); Esc returns |
| Contrast | **OK** | `theme::contrast` test passes (part of cargo test) |

## 4. Regressions and hygiene

- `cargo test --workspace`: **224 passed, 0 failed, 1 ignored** (folio 33, folio-core 142,
  folio-engine 42, pool 7). `cargo clippy --workspace --all-targets`: **0 warnings**.
- Checks in the sandbox:
  - check-ask 35/35, check-signin 35/35, check-text 18, check-nav 9, check-names 6, check-panels 4;
  - check-store-corrupt 6, check-store-lock 6, check-secrets ok, check-watchdog pass.
  - **check-typing: FAIL as committed** (L-1). With `settings:ai` → `keysettings`: 13/13.
- bench-scroll (motion, warm, long, ask; 3 runs): **0 dropped frames in every measurement**. Motion
  ms-to-still 371–644 and gap max ≤16.7 ms (PERF: 375–640, ≤17.6). Warm/long/ask gap max ≤20.7 ms.
  Blank frames: 0 in 63 flings, 1–2 in 3 (PERF notes 1 in Ask).
- bench-open (load ~3): cold 339–365 ms (map 847), warm 62–161 (scan 252, map 766). This is within
  PERF's M5 table.
- bench-find: huge "interrupt" first match 133 ms, all 5,364 pages in 5.7–5.8 s; the fling during
  indexing dropped 0. Paper's "cosmic…" first match took 593 ms. All of these are as in PERF.
- `crates/`: 0 lines of diff vs main. The AGENTS.md and render.sh diffs date from before M5. History
  since c43ce9e holds only `sk-mock-…` keys and a test JWT whose issuer is `http://127.0.0.1:1`.

## 5. macOS readiness (by reading)

- A fresh clone works: `origin/folio` = `056235b` = HEAD (ls-remote).
- `gpui-kit` enables `runtime_shaders`, so the Command Line Tools suffice; MACOS.md is right that
  full Xcode isn't needed.
- `fetch-pdfium` is bash 3.2-clean (a function in place of an associative array, `shasum`
  fallback). I downloaded the pinned mac-arm64 and mac-x64 archives: both SHA-256s match the
  script, and each holds `lib/libpdfium.dylib`.
- `script/app`:
  - bundles the binary plus `Contents/Frameworks/libpdfium.dylib`, which the engine probes at
    `exe/../Frameworks` (`folio-engine/src/lib.rs:38`);
  - signs the dylib first, then the bundle;
  - checks `uname` first;
  - writes the plist correctly.
- Untestable here: GPUI's macOS crate, ring and aws-lc C builds, and the Keychain at run time.
- MACOS.md nit: it suggests `FOLIO_PDFIUM=…`, but any `FOLIO_` variable makes a development run (no
  keychain, no real sign-in). Say so there, or exempt `FOLIO_PDFIUM` in `net::testing`.

## Findings

| # | Sev | Where | Finding |
|---|---|---|---|
| M-1 | **Med** | `folio-core/src/ai/loopback.rs:50-100` | The callback is served one connection at a time, inline. `one()` reads the head with a 5 s timeout *per read* and up to 16 KB, and checks neither cancel nor the deadline. Measured: a local client sending one header line every 4 s held the listener for its whole 30–40 s. The real callback waited 31 s; **Cancel at 3 s took effect at 40 s**; a 5 s sign-in timeout fired at 40 s. 16 KB at 1 B/4 s is hours. Any local process can do this. Fix: give each head a total deadline of ~2 s, check `cancel` between reads, or serve each connection on its own thread |
| M-2 | **Med** | `folio/src/app.rs:996-1015` | Copy Page as Image calls `write_to_clipboard(ClipboardItem::new_image(png))`. GPUI's X11 backend writes only `item.text()` (gpui-pre-linux `x11/client.rs:1841`). The clipboard offers just UTF8_STRING/text (xclip TARGETS), holding an empty string, so it **clobbers the reader's clipboard**, while the toast says "Page copied as an image". Paste inside Folio's own cache would work, so the app looks fine to itself. Fix: on Linux write `image/png` yourself (X11 selection) or hide the command there; at least don't claim success |
| L-1 | Low | `script/check-typing:26` | The first step, `settings:ai`, types into the key field, which now sits inside the closed "Use an API key instead" disclosure. No key arrives, the mock is never hit, and the analysis dies on a missing `mock.jsonl` (exit 1). Using `keysettings`: 13/13 pass. The builder's "every check passes" was false |
| L-2 | Low | `folio-core/src/ai/session.rs:190`, `folio/src/ask.rs:639-645` | A 401 after a successful refresh becomes `SignedOut`. The UI forgets who is signed in, but the tokens stay in the secret store, unrevoked. Docs: a 401 means check the account and scopes; ask for a new sign-in after a terminal refresh error. Show the failure, keep the session (or end it properly) |
| L-3 | Low | `folio-core/src/ai/auth.rs:797-805` | The cross-process refresh lock fails open: any error (an unwritable folder, a path that is a directory) returns `None`, and the refresh goes ahead unserialised with no log line. Log it, and refuse or retry |
| L-4 | Low | `folio/src/app.rs:246-270, 980` | On Linux, Open Recent exists only in `set_menus`, which GPUI's Linux backend doesn't draw. Save a Copy silently does nothing if the file chooser fails (no portal) |
| L-5 | Low | `folio-core/src/ai/auth.rs:495` | A refresh refused with 400/401 and *no known code* (e.g. a `{"detail":…}` body) ends the session and erases the tokens. Docs list the terminal codes; the rest shouldn't erase credentials |
| N-1 | Nit | `auth.rs:761` | A refreshed `id_token` replaces the kept one unverified (it's only a hint) |
| N-2 | Nit | `auth.rs` `finish` | `invalid_grant` at the code exchange of a *new* registration drops the issued client id, so a retry registers again. Docs: retry with the issued id |
| N-3 | Nit | `jwt.rs` | A multi-valued `aud` is accepted without an `azp` check |
| N-4 | Nit | AGENTS.md:4, SPEC.md:115 | "Kiln is local only / has no remote" is stale now that Kiln is public |
| N-5 | Nit | MACOS.md:51 | `FOLIO_PDFIUM` silently makes a development run |

## UX ("better than Preview"?)

- **Reading modes and motion** are now at or above Preview's level: two-up with a spine, a
  cover, rotate, a calm presentation pill, the scrubber with previews (Preview has none), and
  glides that end exactly where jumps would.
- **Settings ▸ Ask AI, signed out:** the ChatGPT invite sits above the *API-key* model list (Astra,
  Sol, Luna) and an "Off" picker. That list only applies to a key the reader doesn't have. Hide
  it until a key is connected.
- **Signed in / plan off:** the status line under the card repeats the card ("Signed in as…",
  the red "Signed in, but Folio isn't allowed…").
- **Welcome modal:** right words and a single Got it, but it opens over the still-open Settings
  sheet. Two layers of dim make it look busy; close Settings first, or show it in place.
- **Usage limit** card: Manage Usage is primary, then an API key. That is exactly the
  guidelines' hierarchy, and it reads well in all three looks.
- **Start screen:** the drop card is tidy, but the space around it is large and empty on a first
  run. A short keyboard hint line was planned and not done (M5-PLAN).
- **Presentation in Xvfb:** I could not see real fullscreen. On a real desktop it needs a quick
  manual look.
- The toolbar title is the file name for paper.pdf because that file has no metadata title,
  which is correct.

## Gaps

- No real OpenAI or auth.openai.com, by design; the first live sign-in is the owner's.
- macOS and Wayland were not run. Real fullscreen and a desktop file chooser were not checked
  (Xvfb, no WM, no portal).
- The crossfade wasn't captured frame by frame. Save a Copy's copy itself wasn't exercised.
