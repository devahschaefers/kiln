# Neon (gemini-4-neon, thought high) vs Opus 5.5 — comparison log

## Task 1: non-UI common-pattern audit (identical brief, run in parallel, read-only)
- Output: Neon 57 KB, 24 entries. Opus 45 KB, 34 entries (finer-grained: split clock, env flags, colour math, download helpers, throttled notifier, lazy resource, problem classification into own entries).
- Both found: dirs, atomic writes (both spotted pathfinder.rs:193 non-atomic + lyrics fixed tmp name), url image cache, TTL JSON caches, SQLite, logging w/ Markify missing dup2 panic capture, single-instance, tasks/debounce + Markify `_tasks` leak, retry/Retry-After (Flint gmail 429 ignores it), keychain, dev hooks + Flint missing draw-fix, frame_stats, menus (Markify has no ⌘Q), packaging/signing drift, render tooling, profiles, splitmix dupes, Artwork::prefetch permanent-fail bug, MARKIFY_BUILD unused / `cargo app` stale doc.
- Neon only (verified by lead):
  - REAL BUG: Markify `views/lyrics.rs:191-198` matches librespot text "Requested entity was not found", but `Spclient::get` returns `api::NotFound` whose Display is "not found: ..." (api/mod.rs:51-55) → a song without Spotify lyrics returns Err not Ok(None). Verified.
  - REAL BUG: Flint `assets.rs:10-15` OWN omits `icons/check.svg` though the file exists and list.rs:844 uses it → falls back to gpui-kit's check. Verified.
  - Flint applog `.app/Contents/MacOS/` check also matches `--bundle-only` builds under target/.
  - seed_demo.py duplicates v6 DDL, omits IMAP_DDL.
- Opus only:
  - ArtStore (`markify/src/art.rs` entries) never evicted → uncapped BGRA copies. Verified (no remove in art.rs).
  - `stop_sync` busy-waits up to 2 s on main thread; mirror sync polled every 100 ms.
  - Flint main script/app lacks target_dir guard (empty cargo metadata → rm -rf "/release/Flint.app").
  - committed `__pycache__/seed_demo.cpython-314.pyc` in Flint.
  - Flint FLINT_OPEN debug-only vs MARKIFY_OPEN in release.
  - Markify has no global profile override (live agent runs write real art/lyrics caches).
- Verdict style: Neon used compound verdicts ("SHARED (x) / APP-SPECIFIC (y)") — more nuanced, less strict to format. Opus stuck to the format exactly. Opus gave more concrete API signatures; Neon gave a sharper "should NOT share" section (sync engines, FTS search, optimistic overlays — with reasons) and more bugs that matter at runtime.
- Accuracy so far: every spot-checked claim from both was correct.

## Task 2: UI-layer audit (identical brief, parallel, read-only)
- Output: Neon 71 KB, 21 entries + ranking. Opus 42 KB, 24 entries (Opus written compactly with counts table of untokenized literals: px/text_size/rounded/hsla per crate).
- Both found: theme is compile-time consts (Flint's palette in hearth, byte-identical, no drift), gpui-kit theme never installed (stuck in Light → caret hack, manual selection colour), zoom.rs identical but Markify doesn't persist/bind cmd-shift-=, Markify no menu bar/⌘Q, Flint check.svg orphaned, dead widgets behind `#![allow(dead_code)]`, LINE unused, windowing (Markify spacer windows; Flint needs), selection model pure+tested = first extraction, Flint `editing()` better than Markify `typing()` list, motion ad hoc, don't share root/routing/escape order/text selection.
- Neon only (verified by lead):
  - REAL BUG: Markify palette.rs:722 `max_h(viewport.height / zoom() - px(220.))` mixes unzoomed and zoomed (`hearth::px`) units → at 200% zoom on 900 pt window results list collapses to ~10 px. Verified (palette.rs imports hearth::px).
  - Markify overlays.rs:139 popover max height lacks Flint's `.max(px(1.))` clamp.
  - Two 16 ms timer animation loops (pump_fades app.rs:1049, flash_queue interact.rs:363).
  - gpui-component Theme gaps: spacing_tokens() always default, typography only md size — important for the theme design (can't rely on gpui-component for all tokens).
  - Markify `drop_hidden_focus` guard missing in Flint; Markify palette lost Flint's scroll_to_item/hover sync.
- Opus only:
  - Quantified untokenized literals (≈470 c(CONST) sites; 446/463/114 px literals; 13 text sizes; radii sets) — directly useful for migration sizing.
  - Flint strip glyph doesn't brighten on hover (svg fixed colour, root.rs:116-123); hearth fixed via group-hover.
  - 42 of 47 hearth SVGs are byte copies of gpui-kit-assets Lucide; `icon_assets!` exists. refresh-cw.svg orphaned in hearth.
  - Contrast: Flint no-account sentence LABEL ≈3.7:1 vs Markify's 4.5:1 rule.
  - Unzoomed px(48.) in Markify keys.rs:909.
  - Recommends GPUI `list` for Flint's mixed-height list rather than extending Markify's spacer approach; gpui-base `History<T>`, `VirtualList`, `ToastManager`, reduce_motion exist.
  - Three highlight-step policies (clamp/wrap/clamp).
- Overall so far: Neon finds more runtime bugs (3 verified real bugs Opus missed across both tasks: lyrics 404, palette zoom, + check.svg shared). Opus is more precise/quantified, follows format strictly, better toolkit-reuse awareness (icon_assets!, History, list). Both accurate on everything spot-checked. Neon outputs ~40-60% longer.

## Task 3: critical review of kiln-ui theme/override API draft 1 (identical brief, parallel, read-only)
Full texts: Opus in docs/audit/opus-api-review.md; Neon in its T3 child thread "Neon review: kiln-ui theme API" (Mac env), summarised here.
- Both independently found the same core flaws, with matching file:line evidence in gpui-pre/gpui-base/gpui-component:
  state styles (hover/active/focus) are refined AFTER base_style, so per-instance `.bg()` loses on hover (div.rs:3474-3588); hover/active are stored refinements, not closures (div.rs:866-871) and `.hover` asserts if set twice;
  wrappers returning `impl IntoElement` break call sites that chain `.ml()`, `.tooltip()`, `.when()`, `.child()` (both cited real call sites);
  one ButtonDefaults can't reproduce the 6 real button variants (both tabulated pad/radius/text/weight/disabled differences);
  palette = Flint's ramp renamed; gpui_base::Theme is #[non_exhaustive] and overwritten by sync_base; mode+colours in one Theme::update loses colours; gpui_base::Input caret = colors.foreground, selection = accent@0.4 (not caret/selection tokens);
  `cx.kiln_theme() -> &Theme` borrow blocks cx.listener → return Arc; thread_local snapshot leaks across test Apps / wrong on background threads; shadows as Pixels don't zoom → unzoomed spec; density as f32 multiplier gives fractional px → discrete tables; zoom must be one atomic owned by kiln; TypeMap-style per-component defaults inside Theme; closed enum + Custom variant; Light/Dark via adaptive install + observe_window_appearance; Markify's cursor_blink write is lost on next update.
- Neon only: RootPlugin calls `set_rem_size(theme.font_size)` and paints root bg/fg/font every frame (gpui-component root.rs:711-726) → projecting font_size ≠16 rescales all rems; precedence inversion between typed knobs and Styled (wrapper `.h()` beats call-site `.height()`); `StyleRefinement` inline ≈700 B per builder → Box it; disabled buttons must still attach `.hover(|s| s)` (gpui-component button.rs:751-757 hover-cache quirk); Toggle thumb uses INK → black thumb on a light theme; missing roles (success, on_danger, focus_ring, disabled); private Global newtype so nobody bypasses re-projection; feature-gate the gpui_component projection.
- Opus only: RenderOnce wraps each component in `window.with_id(type_name)` (view.rs:511-521) → element ids inside change (breaks id-based lookups/tools, not pixels); placeholder colour = muted_foreground so projection changes placeholders too; ThemeRegistry observer calls Theme::change again later; fonts should be inherited not set by components (Slot::Inherit), only separately-rooted trees (tooltips) set font; `Slot<T>{Token, Inherit, Set}` look fields resolved against tokens at render (makes "a third app that only sets tokens" work); counted 200/156/75 c() + 43 ca() + 21 veil(); "Ubuntu font" claim irrelevant (neither app uses gpui-component widgets).
- Verdict: near-identical core diagnosis (strong agreement = high confidence). Neon slightly more original runtime catches (rem_size, hover cache, toggle thumb) and nicer clickable citations; Opus slightly more precise on pixel-identity mechanics (Slot::Inherit, id scoping, placeholder) and more compact. Both accurate on every claim the lead spot-checked so far. Neon ~1.5x longer.

## Task 4: kiln-net and kiln-sqlite design (2026-12-06)

Same brief (docs/audit/task-net.md), run independently on the Mac, read-only. Reports: neon-net.md (7,266 words), opus-net.md (6,819 words).

**Agreement.** Both found the same stacks: ureq 3 for simple GETs in both apps, Flint's async reqwest for Gmail, librespot's hyper for Spotify, and rusqlite 0.41 bundled with WAL, a 5 s busy_timeout, foreign keys on and a 64 MB journal limit. Both flagged the same two pragma and migration differences: Flint uses synchronous=FULL and Markify NORMAL, and Flint marks migrations with user_version while Markify uses a schema_migrations table. Both proposed nearly the same shape for both crates, and both put secrets and the outbox on top of them.

**Differences in the design.**
- Neon put the URL byte cache (Flint images.rs plus Markify artwork.rs) and a reqwest feature into phase 1.
- Opus deferred the URL cache to a phase 2 with its own design review, and kept kiln-net ureq-only so it adds no TLS stack.
- Opus's migration plan is more operational. Each step lists its concrete risks:
  - Flint's FULL durability silently becoming NORMAL;
  - Flint's migration transaction going from DEFERRED to IMMEDIATE;
  - Flint counting retries where the policy counts tries;
  - error text that Markify's text matching depends on;
  - ureq's status-as-error default letting soloist write an HTML error page to download.tar.gz.
- Opus also specified exactly how the outbox DDL stays byte-identical.

**Bugs, spot-checked by the lead.**
- **Opus only.**
  - B1 (confirmed by reading `live_source.rs:510-547`): spclient errors read "HTTP 403", which `status_code()` never parses, so they fall through to `SourceError::Network` and get retried.
  - B2 (confirmed by reading Flint `secrets.rs:66-70,133-165`): a keychain error makes `seal` store the Google refresh token as `plain:<token>` in SQLite, and the unavailable key is cached for the rest of the process. Neon described the `plain:` fallback but didn't call it a bug.
  - Also: B4, a locked keychain fails outbox ops permanently; B7, no timeout on librespot HTTP; B8, a possible double send on a 5xx.
- **Neon only.**
  - Artwork stores fetched bytes to disk before validating them (confirmed in `artwork.rs:221-231,318-322`). A body cut off at MAX_IMAGE, or a 200 HTML page, stays cached.
  - Silent `.take(MAX)` truncation in four places.
  - The OAuth 401 refresh can stampede.
  - The scheduler never restarts a failed backfill.
  - An outbox crash gap between two transactions.
- **Both.** Retry-After ignored (flint#3), the lyrics NOT_FOUND bug, pathfinder's non-atomic write, the lyrics tmp race, and Markify's 401 retry reusing the same token.

**Verdict.** Close on inventory and API. Opus's plan is the one to build from: risks attached to each step, a more conservative scope, and it found the security-relevant B2. Neon again found more distinct runtime bugs in caching and concurrency. The pattern from Tasks 1 to 3 holds: Neon is broader at bug-hunting, Opus is more precise and better at engineering the migration.

## Task 5: kiln-net URL byte cache design (2026-12-06)

The same brief (docs/audit/task-urlcache.md) was given to both models, run independently on the Mac, read-only. Reports: neon-urlcache.md and opus-urlcache.md.

**Where they agree.**
- Both corrected the brief: Markify runs 8 fetch threads, not 4.
- Both put the cache in kiln-net, reusing kiln_net::Client and kiln_core::fs.
- Both keep decoding, Markify's 192 MB decoded tier and the GPU ArtStore in the apps.
- Both say markify#5 belongs in Markify, and that it needs `drop_image` as well as a capacity cap.
- Both found that HTML and truncated bytes get cached in both apps.
- Both made validation an app hook: Neon's `ValidateFn`, Opus's `accept`. Neon gave the reason: Flint's cache also serves CSS and fonts to Blitz.

**Where they differ.**
- **Eviction and layout.** Opus showed that Flint's two-tier rule (stale prefetches first, then LRU) produces exactly Markify's LRU order, because Markify stores every file as used. So one policy is enough, and Markify's flat files would move into `kept/` on first open. Neon kept both layouts as they are, behind `Eviction::{Lru, TwoTier}`.
- **Prefetch failure bug.** Opus found that `Artwork::prefetch` has no callers (the lead confirmed this by grep), so the permanent-fail bug that earlier audits from both models reported can't fire today. Neon still listed it.
- **Thread-leak bug.** Neon reported 8 fetch threads holding `Arc<Inner>` across their 5 s waits, which keeps an `Artwork` alive after it is dropped. That is plausible from the code, but in practice it only affects non-global instances, which means tests, since the app uses `Artwork::global()`. Neon called it high-impact, which overstates it.
- **Bugs only Opus found:** a Flint read/evict race that leaves an untracked file; cover hits on disk queued behind slow network fetches; Flint never calling `drop_image` on replaced mail-body images.

**Lead decision.** Build on Opus's API and migration plan, but keep Markify's flat disk layout as it is (Neon's position) for now. The GitHub repos are still the live dev environment, and upstream Markify shares the same cache folder on the owner's Mac. Moving its files would make the two builds fight over the cache. The single-policy layout can become a labelled step at cutover.

**Verdict.** Both reports are high quality and agree on structure. Opus was more accurate on the facts: it corrected two claims from earlier audits and caught the uncalled prefetch. Neon judged the deployment constraint better: preserve layouts, and validate CSS and fonts through a hook. The pattern from Tasks 1–4 mostly holds: Opus is more precise and Neon is broader. In this task Neon also made the better engineering call on one point.
