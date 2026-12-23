# Kiln — lead's working plan (decided on the Mac, 2026-12-05, before handoff)

## Owner brief (current, binding)
- "no no written plan just go for it. but again for now we keep each github page as the active dev environment".
- GitHub repos devahschaefers/flint and devahschaefers/markify stay the live dev envs. Never push to them, never restructure/rewrite them.
- **Superseded 2026-12-08** (owner): "get the kiln version up to date with the upstream version. then mark the upstream version as archived." Kiln is now the dev home; both GitHub repos got a README note and were archived; script/sync is retired (SYNC.md).
- Build the unified repo LOCALLY on lemonstuff (~/Dev/Kiln), apps imported WITH history, kept in sync by a script; shared crates there; both app copies switched to the shared crates. Ask owner before any new GitHub repo or any push. Local commits fine.
- UI = primitives, theme/tokens installed once per app, overridable per instance and per wrapper; no app look baked in.
- Heavy subagents; Neon paired with Opus on hard analysis/critique, comparison logged (comparison.md). Independent verifier per step. Both apps build; tests, clippy, renders unchanged.
- Report: short milestone summaries; Neon vs Opus comparison at end.

## Layout
~/Dev/Kiln (git, branch main, NO remote push)
  apps/flint/     ← github flint main, imported by subtree merge (original SHAs kept). Its own Cargo workspace + Cargo.lock, untouched except extraction edits.
  apps/markify/   ← github markify main, same.
  crates/         shared crates, root workspace `members=["crates/*"]` (apps NOT members; separate workspaces keep each app building on its own and keep sync conflicts small)
    kiln-core     no GPUI: dirs (AppDirs + profile override), fs::{write_atomic, sweep_stale_tmp, unique_path}, env::{flag,value}, time::{now_ms, Clock, ManualClock}, log::init (rotation + dup2 stderr capture, is_installed_app), single::InstanceLock, color math (mix/luminance/contrast/hsl), retry::Policy (from markify spclient next_step), testkit::SplitMix64
    kiln-ui       GPUI (gpui-kit 0.9.0): theme (Theme Global + install + projection into gpui_component/gpui_base theme), zoom, selection (from markify selection.rs), assets::Layered (+ icon_assets!), widgets as RenderOnce with overrides (Button/PillButton/TextAction/IconButton/Toggle/KeyHint/Popover/Tooltip), menus+shell (standard menu bar, quit-on-last-window, drag band), caret, LinkText, states (ghost/breathing/message), toast host, ContextMenu<T>, modal+scrim, edge fade, motion helpers, windowing (row_range + spacer runs; GPUI `list` wrapper for mixed heights)
    kiln-dev      GPUI dev harness: <PREFIX>_OPEN step runner (wait/quit/keys/mouse/click), <PREFIX>_SHOT with Markify's draw-then-render fix, _SIZE, PopUp window kind, frame_stats + scroll_bench
    (later) kiln-net (UrlCache merging flint images.rs + markify artwork.rs, Http trait, parse_retry_after incl HTTP-date), kiln-sqlite (pragmas, enable_wal retry, migrate runner w/ both markers, writer+reader pool)
  tools/          parameterised shared scripts: macos-app (bundle/sign; Markify's script/app is superset), local-code-signing, linux-render (private display, renders from a local worktree path, xgrab)
  script/sync     fetch both GitHub repos (read-only), `git merge -X subtree=apps/<app> --no-ff`; stops on conflict and prints: conflicted files + upstream commits that touched any path in SYNC-LEDGER (extracted files) so changes get ported into the shared crate
  SYNC.md         ledger: app path → shared module, per extraction; conflict policy
  AGENTS.md       root rules = union of both apps' rules + Kiln rules
  docs/audit/     the four audit reports + comparison.md

Path deps from apps: e.g. apps/markify/crates/hearth/Cargo.toml: kiln-ui = { path = "../../../../crates/kiln-ui" }. Shared crates must NOT use `workspace = true` inheritance (they're path deps of other workspaces).

## Theme / override API (sketch to implement, then Neon+Opus API review)
```rust
// kiln-ui::theme
#[derive(Clone, Debug)]
pub struct Theme { pub palette: Palette, pub fonts: Fonts, pub text: TypeScale, pub radii: Radii,
                   pub space: Spacing, pub motion: Motion, pub density: Density, pub elevation: Elevation,
                   pub components: Components /* per-component defaults: ButtonDefaults, PillDefaults, PopoverDefaults, ... */ }
impl gpui::Global for Theme {}
pub fn install(theme: Theme, cx: &mut App);          // once, at startup; also syncs gpui-kit's own theme (dark appearance, fg, selection, caret, font)
pub trait ThemeExt { fn kiln(&self) -> &Theme; }      // impl for App (and Window via cx)
pub fn update(cx: &mut App, f: impl FnOnce(&mut Theme)); // later: live switching
// Palette uses semantic roles, not Flint names: ground ramp, text ramp, accent{base,hover,soft,on}, danger, warn, scrim, rule.
```
App side (once):
```rust
// apps/flint/crates/flint/src/theme.rs keeps its consts (values unchanged) and adds
pub fn kiln_theme() -> kiln_ui::Theme { Theme { palette: Palette { ground: [BG, PANEL, ...], ...}, components: Components { button: ButtonDefaults { height: BUTTON, radius: 8., ..Default::default() }, .. }, .. } }
// main.rs: kiln_ui::theme::install(theme::kiln_theme(), cx);
```
Component override, three levels:
```rust
Button::new("send", "Send").primary()                   // reads cx.kiln().components.button
Button::new("x", "Undo").radius(px(12.)).bg(red)        // per instance
fn danger_button(id, l) -> Button { Button::new(id, l).bg(..).text_color(..) } // downstream wrapper
// Every component impl Styled-like refinement: .style(|s: StyleRefinement| ...) as an escape hatch.
```
Pixel-identity rule: each app's Theme is built from its CURRENT consts, so moving a widget into kiln-ui must not change a pixel. The library default Theme is a neutral grey, NOT Flint's palette.

## Extraction order (smallest, safest first)
0. Scaffold + import + sync script + baselines: both apps build/test/clippy as-is in Kiln; baseline renders (Markify fixture screens via render tooling; Flint demo mailbox screens — Flint's FLINT_SHOT uses render_to_image which Linux GPUI lacks, so use xgrab like Markify's render.sh).
1. kiln-ui::zoom (byte-identical in both) + kiln-ui::selection (pure, tested) + kiln-core color math. Apps re-export (hearth::zoom = kiln_ui::zoom). Zero behaviour change.
2. kiln-core: dirs, write_atomic, env, time, log, single — adopt where behaviour-identical; behaviour FIXES (Markify dup2 panic capture, Markify single-instance lock, Markify ⌘Q menu) as separate, clearly-labelled steps.
3. kiln-ui::assets::Layered (keep each app's OWN list; don't silently fix Flint check.svg — note it).
4. kiln-ui::theme + install, then widgets moved one family at a time (buttons/pills, popover parts, toggle/key hint, tooltip, icon button) — app passes its theme; renders identical.
5. kiln-ui menus/shell; kiln-dev harness (Flint gets step runner + draw fix); states/toast/context menu/modal/fade.
6. Windowing primitive (Markify row_range/spacer runs) — adopt in Markify; Flint adoption is a feature (owner's TODO §4), propose not force.
7. kiln-net / kiln-sqlite later.
Each step: build agent (Opus) in a worktree under ~/Dev/.worktrees/Kiln/<step> → independent Opus verifier (build both apps, cargo test, clippy, render diff vs baseline) → lead merges to Kiln main.

## Upstream bugs found by the audits (report to owner; NOT fixed in GitHub repos)
- Markify views/lyrics.rs:189-198: NOT_FOUND string match never matches api::NotFound ("not found: ...") → songs without lyrics return Err (Neon; verified).
- ~~Markify views/palette.rs:722: max_h divides viewport by zoom then subtracts zoomed px(220) → palette list collapses at high zoom (Neon; verified).~~ Fixed upstream in a1a4c44 (`self.viewport.height - px(220.)`), in Kiln since the ee8c109 sync.
- Flint assets.rs:10-15 omits icons/check.svg (both auditors; verified).
- Markify no menu bar/⌘Q; installed app loses panic output (no dup2); _tasks Vec grows forever (app.rs:276); ArtStore never evicts (art.rs); Artwork::prefetch permanent-fail; pathfinder.rs:193 non-atomic write; lyrics tmp name collision; Flint gmail 429 ignores Retry-After; Flint FLINT_SHOT lacks draw fix; Flint main script/app lacks target_dir guard; Markify zoom not persisted; Flint strip glyph doesn't brighten on hover; committed __pycache__ in Flint.

- ~~Flint flint-html: 2 tests fail on macOS (inline_buttons_get_their_padding_without_changing_the_line: 38 vs 40; quirks_mode_keeps_lines_of_nbsp_and_br: 96 vs 64), pass on Linux. Same at upstream 33de4a1; font-metric dependent (found by the lead on the Mac, 2026-12-06).~~ Fixed in Kiln (`8dc525b`).

## lemonstuff facts
- ~/.worktrees and ~/.cache are symlinks to /mnt/hdd (spinning) — contrary to the brief. Use ~/Dev/Kiln, ~/Dev/.worktrees/Kiln/<branch>, ~/.local/share/kiln-render for everything. Check `readlink -f`.
- 12 cores / 16 GB: at most 2 concurrent cargo builds of a GPUI app. One shared target per workspace (~/Dev/.kiln-target/{flint,markify,crates}); disk rules in AGENTS.md.
- ~/Dev/markify and ~/Dev/Flint exist there (other agents' checkouts; don't touch). Markify's render tooling installed at ~/.local/share/markify-render (shared queue — DON'T use it; make a private copy with its own display e.g. :97 and lock).

## Revised after owner review (2026-12-05): two "per app" items move to shared

The audits marked these app-specific because only Flint has them today. The owner disagreed,
rightly, so they are now shared, extracted late:

- **Secrets** → `kiln-core::secrets`:
  - a `SecretStore` trait: get/set/delete; macOS Keychain; Linux Secret Service (Flint TODO
    already wants it); a plain dev fallback.
  - `Sealed` values: a random key held in the store, values sealed with it (AES-GCM for new
    data).
  - Flint keeps its OSCrypt v10 format only as a compatibility codec for its existing
    database.
  - Markify's Soloist key moves onto the trait. Check whether librespot's credentials cache can
    be sealed through it.
- **Optimistic updates** → `kiln-core::outbox` + `kiln-ui::optimistic`, generalised from Flint:
  - a durable intent queue in SQLite: attempts, backoff, a transient/permanent split,
    coalescing (from `flint-core/src/outbox.rs`).
  - an optimistic overlay: pending patches applied over the server snapshot, dropped once a
    snapshot at or past the write's sequence arrives, rolled back with a toast on permanent
    failure (from FlintApp `hidden`/`sweeps`/`list_seq`).
  - The first second user is Markify's planned library writes (like, save, add to playlist;
    Markify TODO), so design it against both.
