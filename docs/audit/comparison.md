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
