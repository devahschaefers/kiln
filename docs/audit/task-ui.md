# Context (read fully)

Two native Rust + GPUI desktop apps by the same owner will be unified into one Cargo workspace, with common behaviour pulled into shared library crates that future apps will also use. You are doing a READ-ONLY audit to find what is really common.

- **Flint**, a mail client: `/Users/devahschaefers/Dev/Flint` (main branch checkout). Crates: `crates/flint-core` (SQLite store, Gmail/IMAP sync, outbox), `crates/flint-html` (Blitz HTML mail rendering), `crates/flint` (GPUI UI), `xtask`. Also `script/app`, `packaging/macos`.
- **Markify**, a Spotify client: `/Users/devahschaefers/Dev/Markify` (main branch checkout). Crates: `crates/hearth` (theme, widgets, zoom, art, links, caret — Flint's look copied into Markify), `crates/markify-core`, `crates/markify-library`, `crates/markify-lyrics`, `crates/markify`, `crates/markify-cli`, `crates/markify-macos`. Scripts in `script/` (app, shot, shot-remote, frame-bench-remote, linux-render/, local-code-signing, app_icon), docs in `docs/` (performance.md, rendering.md, macos-signing.md, macos-integration.md).
- Both depend on `gpui-kit` 0.9.0. Its source is in `~/.cargo/registry/src/*/gpui-kit-0.9.0` (and gpui-* sibling crates) if you need to know what the toolkit already provides — don't propose re-implementing what it gives for free.

## Hard rules
- READ ONLY. Do not edit, create, or delete any file anywhere. Do not run `cargo build/run/test`, do not launch either app, do not run any script in `script/`. Do not run git commands that change state (no checkout, commit, stash, fetch). `git log`, `git show`, `grep`, `rg`, `cat`, `sed -n`, `find`, `wc` are fine.
- Never print or read credential files (`~/Library/Application Support/markify`, `~/Library/Application Support/flint`, keychains, `.env`).
- Report as plain text in your final message. Do not write a report file.

## What "shared" means
The owner's words: "figure out all common patterns that both have and make a shared library both can use to abstract that behavior. same for ui stuff... the ui layer should not be fully shared it should be primitives with good defaults that both apps can override once when importing the library (and also even further downstream for specific components)... later we will make sure each app has its own design and look and feel." More apps are coming. Only extract what is really shared or clearly reusable for a future GPUI desktop app; call out what only looks alike but differs.

## Output format (strict)
For every pattern you find, one entry:

```
### <short name>
Verdict: SHARED | SIMILAR-BUT-DIFFERENT | APP-SPECIFIC | FUTURE-REUSABLE (only one app has it, but a future app clearly would want it)
Flint: <path>:<line>[-<line>] — what it does (1–2 lines)   (repeat per location; "none" if absent)
Markify: <path>:<line>[-<line>] — what it does              (repeat per location)
Differences: concrete divergences (API shape, data types, threading, error handling, policy constants) — be specific
Extraction: proposed crate + module, what the shared API would look like (a few Rust signatures), what each app keeps locally, and what blocks it (coupling to app types, global state, colours baked in)
Risk/effort: S/M/L and why
```

Use real line numbers you verified by reading the file. Do not guess paths. Distinguish code that was literally copied (hearth from Flint) from code that converged independently — diffing the two copies is valuable: say whether the copies have drifted and how.

End with:
1. A ranked list: which extractions are smallest/safest first, which are highest value.
2. Things that look alike but should NOT be shared, and why.
3. Anything surprising (bugs fixed in one copy but not the other, dead code, duplicated constants).
# Your scope: UI layer and interaction models

Audit these candidate areas across both apps (not a fixed list — add whatever else you find):
- Theme: Flint `crates/flint/src/theme.rs` vs Markify `crates/hearth/src/theme.rs`. How colours/type/radii/spacing are defined today (consts? statics? a struct? gpui-component Theme?), how they're read by components, light/dark handling, and how many hard-coded colour/size literals sit in view code instead (rough count with `rg`).
- Widgets/components: Flint `crates/flint/src/views/widgets.rs` (and inline components in `views/*.rs`) vs `crates/hearth/src/widgets.rs`, `hearth/src/music.rs` (music-specific?), Markify `views/states.rs`, `views/overlays.rs`, `views/palette.rs` (⌘K command palette), toasts, menus/popovers, buttons, icon buttons, pills/chips, empty/loading/error states, skeleton/ghost rows, tooltips, scroll fades, search fields.
- Zoom: Flint `crates/flint/src/zoom.rs` vs `crates/hearth/src/zoom.rs` (drift between copies?)
- Links (`hearth/src/link.rs`, `markify/src/links.rs`), caret (`hearth/src/caret.rs`), assets/icons (`flint/src/assets.rs`, `hearth/src/assets.rs`)
- Lists: virtualised/windowed lists. Markify's row windowing (`plan_rows` in `crates/markify/src/views/root.rs`, `track_rows` in `views/pages.rs`; read `docs/performance.md`) vs Flint's list (`crates/flint/src/views/list.rs`, which renders every loaded row and pages 50 at a time; see Flint ISSUES.md/TODO.md section 4). Also GPUI's own `uniform_list`/`list` — say whether a shared windowing primitive should wrap those or replicate Markify's approach, and why Markify didn't use them if you can tell.
- Keyboard navigation, cursor and selection models: Markify `crates/markify/src/keys.rs`, `selection.rs`, `interact.rs`; Flint's keyboard handling in `app.rs`/`views/list.rs`/`views/thread.rs` (j/k, multi-select, shift-range, ⌘A). Focus handling between panes.
- Text selection over custom-painted text (Flint mailview selection, Markify lyrics) — shared or not?
- Window setup: titlebar, traffic-light inset, drag regions, window size persistence, menus, app init sequence in `main.rs` of each app.
- Animation/motion (wash crossfade `markify/src/wash.rs`, toasts slide-in, Flint transitions), scroll handling, hover state.
- Root/view structure patterns (one big app view with notify vs entities), routing/navigation (back/forward `open_route` in Markify; Flint's views) — shareable as a primitive or not.

For the theme question specifically, the owner's requirement is: shared components take a theme and tokens installed ONCE per app at startup (colours, type scale, radii, spacing, motion, density); every component reads those defaults and can be overridden per instance or per wrapper component downstream; each app must be able to look completely different; no Flint or Markify colours baked into the library. Assess how far today's hearth/flint theme is from that, list every token category actually used, and note which gpui-kit / gpui-component theming facilities exist that a design should build on (read the gpui-kit source).

Ignore pure data/network/persistence code (another auditor covers that).
