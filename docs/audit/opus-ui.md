# UI-layer audit: Flint and Markify (read-only)

Checked at Flint `616bd22` and Markify `7d7d5fa`. Every path below starts with `Flint/` or `Markify/` (under `/Users/devahschaefers/Dev/`), or with `$REG/`, which stands for `~/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/`. I read every cited line. Counts come from `rg` and are approximate.

**What gpui-kit already gives, and what the apps use:**
- Both apps call `gpui_kit::init`. That installs gpui-component's Theme in Light mode (`$REG/gpui-component-0.9.0/src/theme/mod.rs:36-41`).
- Neither app uses `gpui_kit::component` at all (`rg 'component::'` finds nothing).
- From `gpui_kit::base` they use only `Input`, `Textarea`, `SelectableText`, `TextView` and the TextSelection API.
- Neither app ever sets the base theme tokens. The only exception is Markify's `cursor_blink` in dev runs (`Markify/crates/markify/src/main.rs:41-43`).

---

### Theme / design tokens
Verdict: SHARED (copied literally from Flint; the copied part has not drifted)
Flint: Flint/crates/flint/src/theme.rs:8-76 — `pub const` values:
- 2 font families (`FONT` "Helvetica Neue", `MONO` "Menlo")
- 9 layout metrics (`DRAG_BAND 30`, `PAGE_TOP 24`, `TOP_ROW 30`, `BUTTON 34`, `BUTTON_SMALL 30`, `STRIP_BUTTON 36`, `BUTTON_PAD 10`, `ROW_AVATAR 28`, `ROW_HEIGHT 48`)
- 15 grounds (`BG 0x151515` … `RULE_HOVER`), a 10-step text ramp (`INK` … `HINT`), 4 accent values (`ACCENT 0x6f9df0`, `_HOVER`, `_LIGHT`, `ON_ACCENT`), 2 status colours (`DANGER`, `WARN`)
- `c(hex)` and `ca(hex, alpha)`

Markify: Markify/crates/hearth/src/theme.rs:9-77 — a byte-identical copy of Flint 6-76; only the doc header differs. Additions:
- :79-85 `veil(grey)`: a grey drawn as a white veil so it tints over the cover wash; tested at :115-124.
- :87-109 music metrics (`ROW_ART`, `TRACK_ROW`, `HEADER_ART`, `BAR_ART`, `BAR_HEIGHT`, `SIDEBAR`, `QUEUE_PANEL`, `art_radius()`).

Differences:
- No drift in the copied part. Hearth adds `veil`, and Markify uses it 21 times (9 in markify, 12 in hearth). Flint uses it 0 times.
- Components read tokens as compile-time consts through `c(CONST)`. There is no struct, no Global, no runtime install, and no light/dark: both apps are dark-only and nothing observes the window appearance.
- `LINE` is used by neither app.
- `ROW_AVATAR`, `ROW_HEIGHT` and `STRIP_BUTTON` are Flint conversation-row metrics and appear 0 times in Markify.
- `DANGER` and `WARN` appear 0 times in Markify; its states.rs:9 says "no red".

Token categories in use today:
- Tokenized: colour (grounds ramp, text ramp, accent, status), fonts, and a few layout metrics.
- Implicit and untokenized (see the next entry): type scale, radii, spacing, shadows, scrims, motion, overlay z-priority (`deferred(..).with_priority(1|2)`), density (none), zoom steps (in zoom.rs).

Gap to the owner's requirement (install once, override per instance, no app colours in the library):
- It is far off. hearth *is* Flint's palette. `lib.rs:3-8` says it is "Flint's design language".
- The widgets are free `fn -> Div` that take no `cx`, so they cannot read an installed Global. Per-instance override works only by chaining onto the returned `Div`/`Stateful<Div>`; hearth `outline_button` is built that way from `pill_button` (hearth widgets.rs:233-235).
- The gpui base theme stays at Light defaults while both apps draw dark. That is why hearth needed its own caret (see Caret) and why Flint passes `selection_color` by hand (Flint thread.rs:701).

gpui-kit facilities to build on:
- `gpui_kit::base::Theme` Global, with `appearance`, `tokens: SemanticThemeTokens`, `scrollbar`, `resizable`, `cursor_blink`, and `Theme::global_mut` ($REG/gpui-base-0.9.0/src/theme.rs:22-45).
- `SemanticThemeTokens` ($REG/gpui-base-0.9.0/src/theme_tokens.rs:10-16):
  - colors: 17 roles plus `selection` (:19-44)
  - radius none…full, spacing xxs…xxl, typography (sans, mono, xs…xl, mono_md as size/line-height/weight), shadow sm/md/lg
  - Serialize/JsonSchema, `#[non_exhaustive]`
- gpui-component `Theme`, `ActiveTheme` and `MotionTokens` (durations, enter/exit/move easings, springs, distances) ($REG/gpui-component-0.9.0/src/theme/mod.rs:44-53, :151-226; theme/motion.rs:9-21), plus:
  - `apply_semantic_tokens` (mod.rs:618)
  - `sync_base` (:479)
  - `sync_system_appearance` (:361)
- gpui-base `reduce_motion` (reads the OS setting) and `motion.rs` (`Transition`, `spring`).

Extraction:
- Crate `kit-theme` (or hearth made generic), module `tokens`:
  - `pub struct Tokens { pub palette: Palette, pub text: TypeScale, pub radii: Radii, pub space: Spacing, pub motion: Motion, pub density: Density, pub metrics: Metrics }`, `impl Global`
  - `pub fn install(t: Tokens, cx: &mut App)`. It also projects into `base::Theme.tokens` (foreground, selection, ring → inputs, caret, selection) and sets `appearance`.
  - `pub trait ActiveTokens { fn tokens(&self) -> &Tokens }` for `App`
  - `Palette` should use semantic roles (`ground[n]`, `text[n]`, `accent`, `on_accent`, `danger`, `warn`, `scrim`, `elevation`), not Flint names.
- Each app keeps a `fn flint_tokens() -> Tokens` / `fn markify_tokens() -> Tokens` holding today's hex values, plus its own metrics (`TRACK_ROW`, `SIDEBAR` stay in markify).
- Blockers:
  - About 470 `c(CONST)` call sites (209 Flint, 181 markify, 77 hearth) must go through tokens.
  - The free-fn widgets have no `cx`. Either convert them to `RenderOnce` components (render gets `&mut App`) or read a thread-local snapshot, as zoom does.
  - `veil()` assumes BG is a neutral grey (it uses only the blue channel, theme.rs:83).

Risk/effort: L. It touches every view. Do it mechanically: first a `Tokens` mirror of the existing consts with identical values, then swap call sites crate by crate.

### Untokenized style literals in view code
Verdict: SIMILAR-BUT-DIFFERENT (same habits; the values have drifted)

Counts:

| Crate | `px(number)` | `text_size(px(n))` | `rounded(px(n))` | inline `hsla/rgb` | `Duration::from_millis` |
|---|---|---|---|---|---|
| Flint `crates/flint/src` | 446 | 87 (13 sizes, 9.5–24) | 35 (9 radii: 5,6,7,8,9,10,14,20,23) | 8 | 3 |
| Markify `crates/markify/src` | 463 | 80 (13 sizes, 11–26) | 29 (4–12) | 8 | 25 |
| hearth | 114 | 22 | 17 | — | — |

Flint: Flint/crates/flint/src/views/search.rs:290 — modal shadow `hsla(0,0,0,0.55)`, offset 24, blur 70.
Flint: Flint/crates/flint/src/views/compose.rs:331 — the same shadow again.
Flint: Flint/crates/flint/src/views/search.rs:333 — scrim `hsla(0,0,0,0.35)`.
Flint: Flint/crates/flint/src/views/thread.rs:503 and :590 — `hsla(0,0,0,0.25)`, 4/15.
Flint: Flint/crates/flint/src/views/list.rs:859 — `const ACCENT_DIM: u32 = 0x344562`, a colour token defined outside theme.rs.
Markify: Markify/crates/markify/src/views/palette.rs:689 — 0.55, offset 24, blur **64**.
Markify: Markify/crates/markify/src/views/palette.rs:734 — 0.35 scrim.
Markify: Markify/crates/markify/src/views/lyrics.rs:709 and :1164 — 0.42/0.45 shadows.
Markify: Markify/crates/markify/src/views/root.rs:1617, views/recents.rs:59, hearth/src/music.rs:184 and :197 — `ca(0x000000, 0.5|0.55)` black scrims.

Differences: a modal is 560 wide, r14, PANEL in Flint; 600 wide, r12, POPOVER in Markify. Each app restates popover/pill/modal shadows inline.

Extraction: put `Elevation { popover, pill, modal, card }`, `scrim`, `TypeScale` (≈ caption 10.5/11.5, small 12–12.5, body 13–13.5, ui 14, title 15, page 24) and `Radii` (7 = control, 8 = button, 10 = popover, 12–14 = modal, full) into `Tokens`. Migrate opportunistically.

Risk/effort: M (mechanical, wide).

### Interface zoom (`px` shadowing)
Verdict: SHARED (copied; the files are byte-identical; the wiring has drifted)
Flint: Flint/crates/flint/src/zoom.rs:1-53 — `AtomicU32` global, Chromium `STEPS` 50–300%, `set_zoom`, `step`, `px()` that multiplies by zoom.
Flint: Flint/crates/flint/src/app.rs:61-76 — bindings: cmd-=, cmd-+, cmd-shift-=, cmd--, cmd-0, with Ctrl on Windows.
Flint: Flint/crates/flint/src/app.rs:1359-1383 — persists zoom, debounced 400 ms (`SETTING_ZOOM` :212).
Flint: Flint/crates/flint/src/app.rs:436-437 — restores zoom at start.
Markify: Markify/crates/hearth/src/zoom.rs:1-53 — identical (`diff` is empty). Re-exported as `hearth::px` (lib.rs:19).
Markify: Markify/crates/markify/src/keys.rs:274-277 — bindings: cmd-=, cmd-+, cmd--, cmd-0 only.
Markify: Markify/crates/markify/src/keys.rs:614-625 — handlers. Zoom is also in the palette (palette.rs:294-303). It is **never persisted**.

Differences:
- Markify does not persist zoom and has no `cmd-shift-=` or Windows Ctrl bindings.
- Both divide by `zoom()` by hand for viewport maths (Flint mailview.rs:298-299, :386; Markify root.rs:511-512, now_playing.rs:538-541, :657-659, palette.rs:722).
- Shadowing hazard: a file that forgets the import gets GPUI's unzoomed `px`. Example: Markify keys.rs:909 positions the keyboard-opened menu with unzoomed `px(48.)`.
- GPUI has `window.set_rem_size` (`$REG/gpui-pre-0.3.11/src/window.rs:3339`), an engine-level alternative if sizes moved to `rems`.

Extraction: `kit::zoom` exactly as it stands, plus `pub fn bind_zoom_keys(cx)`, the `ZoomIn/ZoomOut/ZoomReset` actions, and a `ZoomChanged` callback so each app persists in its own store. Apps keep only persistence. Blocker: the zoom is process-global, so every window would share one level (fine today).

Risk/effort: S.

### General widgets (buttons, text actions, popover parts, pill, toggle, key hint)
Verdict: SHARED (copied; small drift)
Flint: Flint/crates/flint/src/views/widgets.rs:12-302:
- `avatar`, `section_label/row`, `top_row`, `page_title`, `trailing_actions`
- `text_action` (:70-85), `row_action`, `bounded_popover_panel`, `popover_panel` (:116-134), `popover_label/item/divider`
- `spacer`, `dot`, `check`, `toggle` (:183-203), `primary_button` (:206-225), `quiet_button`, `pill` (:247-269), `pill_button`, `spinner`, `key_hint`

Markify: Markify/crates/hearth/src/widgets.rs:15-367 — the same list, plus:
- `outline_button` (:233-235), built on `pill_button`
- `pill_icon_button` (:301-323)
- `tip` tooltip (:347-367)

Differences:
- `text_action` hover is `c(HOVER)` in Flint (:82) but `veil(HOVER)` in hearth (:85).
- Everything else matches line for line, ignoring whitespace.
- hearth has `#![allow(dead_code)]` (:6), which hides widgets Markify never calls: `avatar`, `dot`, `spinner`, `quiet_button`, `top_row`, `row_action` (0 call sites each).
- All of them take `OnClick = Box<dyn Fn(&ClickEvent,&mut Window,&mut App)>` and bake colours and sizes in.

Extraction:
- `kit::widgets` as `RenderOnce` builders that read `Tokens`. Each exposes:
  - a variant enum
  - a `.style(impl FnOnce(StyleRefinement) -> StyleRefinement)` override
  - a per-app defaults struct in `Tokens.components.button`, etc.
- Example: `Button::new(id, label).primary().disabled(!ok).on_click(..)`, `TextAction::new(..).accent_hover()`, `Popover::panel(width).max_h(..)`, `Pill::new()`, `Switch::new(id, on)`, `KeyHint::new("esc")`.
- Each app keeps app-flavoured composites (Flint `done_check`, `row_meta`).

Risk/effort: M.

### Glyph / icon buttons
Verdict: SIMILAR-BUT-DIFFERENT
Flint: Flint/crates/flint/src/views/root.rs:110-123 — inline strip glyph (`STRIP_BUTTON` 36, r9). It sets `text_color` on the div and on the hover style, but the `svg` has its own fixed `text_color` (:123), so the glyph does **not** brighten on hover.
Markify: Markify/crates/hearth/src/music.rs:338-353 — `glyph_button`, using `group()` + `group_hover` on the svg. The comment says "An svg takes no colour from its parent".
Markify: Markify/crates/hearth/src/music.rs:397-412 — `toggle_button`, with an on-dot.
Markify: Markify/crates/hearth/src/widgets.rs:301-323 — `pill_icon_button`, same fix.

Differences: hearth fixed the svg hover bug; Flint did not. Radii are 7/8/9 by call site.

Extraction: `IconButton::new(id, icon).size(Size::Strip|Row|Pill).active(bool).toggled(bool)`, always with group-hover on the glyph.

Risk/effort: S.

### Tooltip
Verdict: FUTURE-REUSABLE
Flint: none (0 `.tooltip(` calls).
Markify: Markify/crates/hearth/src/widgets.rs:347-367 — `tip(&'static str)` returns an AnyView builder, used 24 times.

Differences: n/a. It is `&'static str` only, and it sets `.font_family(FONT)` itself because a tooltip is its own view.

Extraction: `kit::tooltip::tip(text: impl Into<SharedString>)` reading `Tokens`. gpui-base has an unstyled tooltip popup ($REG/gpui-base-0.9.0/src/tooltip.rs) if positioning or a11y is wanted.

Risk/effort: S.

### Toast (quiet confirmation with one action)
Verdict: SIMILAR-BUT-DIFFERENT (same shape, different API)
Flint: Flint/crates/flint/src/app.rs:138-144 — `Toast {id, text, undo: Option<Handler>, action: Option<SharedString>}`. Generic closure and label.
Flint: Flint/crates/flint/src/app.rs:1241-1270 — `show_toast[_with]`, `TOAST_MS = 3200` (:207), task detached.
Flint: Flint/crates/flint/src/views/root.rs:207-240 — rendered as `pill()` + `pill_button`. It lifts to 74 when the outbox banner shows, else 26. No animation.

Markify: Markify/crates/markify/src/interact.rs:111-125 — `Toast {text, action: ToastAction, seq}`. `ToastAction` is a closed enum `None|Undo|SetUp` tied to Markify.
Markify: Markify/crates/markify/src/interact.rs:262-285 — 4500 ms, or 8000 for SetUp; the task is pushed into `push_task`.
Markify: Markify/crates/markify/src/views/overlays.rs:70-125 — `max_w 560`, a ⌘Z key hint, and a 180 ms `ease_out_quint` rise plus fade (:120-122).

Differences: closure versus enum; lifetimes 3.2 s versus 4.5/8 s; Markify animates and Flint does not; the bottom offset is app layout.

Extraction:
- `kit::toast`: `struct Toasts<A> { current: Option<ToastEntry<A>>, seq }` with `fn show(&mut self, text, action: Option<ToastButton>, ttl: Duration, cx)`, where `ToastButton { label, hint, on_click: Rc<dyn Fn(&mut Window,&mut App)> }`.
- `fn render_toast(&self, bottom: Pixels) -> Option<AnyElement>`, with motion from `Tokens.motion`.
- Model the API on Flint's closure-plus-label shape, not Markify's enum.
- gpui-base `ToastManager`/`ToastStack` ($REG/gpui-base-0.9.0/src/toast.rs:112-330) is a heavier, Sonner-style stack. Both apps want a single toast, so a thin wrapper is enough.

Risk/effort: S–M.

### Context menu / popover host
Verdict: SIMILAR-BUT-DIFFERENT (Markify is a superset)
Flint: Flint/crates/flint/src/app.rs:146-154 — `MenuEntry {Item(label, Handler), Separator}`, `ContextMenu {position, entries}`.
Flint: Flint/crates/flint/src/views/root.rs:278-318 — 190 wide, MUTED text, `deferred(anchored().position(..).snap_to_window_with_margin(8)).with_priority(2)`.
Flint: Flint/crates/flint/src/views/root.rs:78-102 — shared backdrop that closes on left or right click.
Flint: Flint/crates/flint/src/views/root.rs:200-204 and Flint/crates/flint/src/views/list.rs:447 — header/filter popovers via `Popover` enum (app.rs:131-134).

Markify: Markify/crates/markify/src/interact.rs:127-175 — `MenuEntry {Item(label, Option<hint>, action), Choice(label, chosen, action), Separator}`; `ContextMenu.selected` with `step()` (skips separators, clamps) and `chosen()`.
Markify: Markify/crates/markify/src/views/overlays.rs:130-185 — 220 wide, BODY text, hover picks the keyed entry, a check column for Choice.
Markify: Markify/crates/markify/src/views/root.rs:183-199 — the same backdrop as Flint.

Differences: keyboard navigation, key hints and radio choices exist only in Markify. Handler type is `Rc<dyn Fn(&mut FlintApp|MarkifyApp, ..)>`.

Extraction:
- `kit::menu::{MenuEntry<T>, ContextMenu<T>}`, generic over the app view `T`, with `step`, `chosen` and `fn render_menu<T: 'static>(menu: &ContextMenu<T>, max_h, cx: &mut Context<T>) -> AnyElement`.
- `fn backdrop(on_dismiss)`.
- The width and text colour come from Tokens defaults.
- `deferred` priority constants (`Layer::Popover = 1`, `Layer::Menu = 2`) belong in the kit.

Risk/effort: S.

### ⌘K modal (Flint search, Markify command palette)
Verdict: SIMILAR-BUT-DIFFERENT (same chrome, different content)
Flint: Flint/crates/flint/src/views/search.rs:276-339 — panel 560, r14, PANEL, shadow blur 70, scrim 0.35, `pt 64`; footer of key hints.
Flint: Flint/crates/flint/src/views/search.rs:151-165 — up/down actions in the `"Search > Input"` key context. They clamp at both ends and call `scroll_to_item(selected+1)`.
Flint: Flint/crates/flint/src/views/search.rs:114 — after new results the index is clamped.

Markify: Markify/crates/markify/src/views/palette.rs:680-742 — panel 600, r12, POPOVER, blur 64, scrim 0.35, `pt 110`; uses hearth Caret.
Markify: Markify/crates/markify/src/views/palette.rs:63 — the step *wraps* (`rem_euclid`).
Markify: Markify/crates/markify/src/views/palette.rs:186-192 — keeps the highlighted entry by key across result changes (`selection::position_of`).

Differences: three step policies (Flint search clamps; Markify palette wraps; Markify menu clamps). Flint uses an action context, Markify uses the `ListKey::Palette` routing (keys.rs:91-105).

Extraction:
- `kit::modal::modal(panel, on_dismiss)`: scrim plus centred panel plus Elevation::modal.
- `kit::highlight::Highlight { index, policy: Wrap|Clamp }` with `step`, `retain_by_key`.
- Result sources, ranking and actions stay in each app.

Risk/effort: S.

### Empty / loading / error states
Verdict: FUTURE-REUSABLE
Flint: Flint/crates/flint/src/views/list.rs:822-824 — `empty_notice(text)` (14 px META, py 60).
Flint: Flint/crates/flint/src/views/list.rs:99-127 — one inline "No account connected" message. The sentence is in `LABEL` (:116).
Flint: no loading placeholders (rows appear when loaded).

Markify: Markify/crates/markify/src/views/states.rs:1-12 — written grammar for loading, failing, empty and setup.
Markify: Markify/crates/markify/src/views/states.rs:29-31 — `ghost(w,h)`.
Markify: Markify/crates/markify/src/views/states.rs:39-46 — `breathing()`, 1400 ms `bounce(ease_in_out)`.
Markify: Markify/crates/markify/src/views/states.rs:59-68 — `badge(icon)`.
Markify: Markify/crates/markify/src/views/states.rs:83-103 — `message(icon, title, detail, actions)`, with the rule "QUIET, not LABEL: a sentence to read needs 4.5:1" (:98).
Markify: Markify/crates/markify/src/views/states.rs:71-80 — `countdown`.

Differences: Flint's no-account sentence uses LABEL (0x707070 on 0x151515 ≈ 3.7:1). Markify's own rule (states.rs:98) says a sentence needs 4.5:1.

Extraction:
- `kit::states::{ghost, ghost_line, breathing, message(icon, title, detail, actions), empty_notice}`.
- The domain enums `problem_icon`/`Problem` and the ghost layouts per page (`ghost_grid`, `ghost_rows`) stay in Markify.

Risk/effort: S.

### Scroll-edge fades
Verdict: FUTURE-REUSABLE
Flint: none.
Markify: Markify/crates/markify/src/views/root.rs:643, :1074, :1218 — inline `linear_gradient(180., stop(ca(BG,0)), stop(c(BG)))`, also over PANEL.
Markify: Markify/crates/markify/src/views/root.rs:81 and :92 — the header gradient.

Differences: n/a.

Extraction: `kit::fade::edge_fade(Edge::Top|Bottom, ground: Hsla, height: Pixels) -> Div`.

Risk/effort: S.

### Assets / icon source
Verdict: SHARED (copied pattern)
Flint: Flint/crates/flint/src/assets.rs:8-31 — `OWN` table of 4 SVGs (filter, search, compose, paperclip), falling back to `gpui_kit::assets::Assets`; `list()` merges.
Markify: Markify/crates/hearth/src/assets.rs:8-73 — the same code with 47 SVGs, plus a test (:75-83).

Differences:
- 42 of hearth's 47 SVGs are byte-identical to the gpui-kit-assets Lucide catalog. gpui-kit-assets already ships `icon_assets!(Name, [..])` to select catalog icons without copying ($REG/gpui-kit-assets-0.9.0/src/lib.rs:71; README "Default component icons and application extras").
- Only the 5 `-fill` transport glyphs are hearth's own drawings.
- Dead files:
  - Flint `assets/icons/check.svg` is not in `OWN`, so the kit's default `check.svg` (a different file) is what renders at list.rs:844.
  - hearth `assets/icons/refresh-cw.svg` is not in `OWN` (Markify root.rs:660 gets the kit's default one).
- hearth lib.rs:7 says "Nothing here knows about Markify", but its assets are Markify transport glyphs (assets.rs:1-2).

Extraction: `kit::assets::Layered<const N>` or a macro `app_assets!(Name, own: [...], lucide: [...])`, composing own bytes, `icon_assets!` and the kit `Assets`. Each app keeps only its own drawings.

Risk/effort: S.

### Caret for single-line inputs
Verdict: FUTURE-REUSABLE (Markify fixed a problem that Flint still has)
Flint: none. Flint uses `base::Input` in search.rs:303, compose.rs:228 and settings.rs:236 with the default caret.
Markify: Markify/crates/hearth/src/caret.rs:1-22 — the doc explains that base Input draws a 1 px caret in the base theme's foreground (a dark hairline on this ground) that can't be restyled.
Markify: Markify/crates/hearth/src/caret.rs:57-66 — hides it via `InputEditorStyle { caret: ~transparent }`.
Markify: Markify/crates/hearth/src/caret.rs:107 — `blink_phase`, which honours `base::Theme.cursor_blink`.
Markify: Markify/crates/hearth/src/caret.rs:138 — paints a 2 pt ACCENT caret.
Used at Markify/crates/markify/src/app.rs:132, palette.rs:215 and library.rs:76.

Differences: per hearth's own analysis, Flint's text fields show the hairline caret. I have not checked this visually.

Extraction: `kit::caret::Caret::new(&input, cx)` with colour and width from Tokens. Also project `foreground`/`selection` into base `Theme.tokens` in `install()`, which may make part of this unnecessary.

Risk/effort: S.

### Inline links in a single text line
Verdict: FUTURE-REUSABLE (the hearth part); APP-SPECIFIC (Markify routes)
Flint: none in native text. Mail links are hit-tested in the Blitz document (mailview.rs doc :11-13).
Markify: Markify/crates/hearth/src/link.rs:21-71 and :203 — the `LinkText` element:
- byte-range links inside one truncating `StyledText`
- hover underline and colour, search `marks`
- its click stops propagation
Markify: Markify/crates/markify/src/links.rs:13-90 — maps artists and albums to `Route`. App-specific.

Differences: n/a. gpui-base `Link` ($REG/gpui-base-0.9.0/src/link.rs:24) is a whole-element link, not ranges inside a line, so it does not duplicate `LinkText`.

Extraction: move `kit::link::LinkText` as is, with its default hover colour taken from Tokens instead of `BODY`. Flint could use it for sender and recipient names.

Risk/effort: S.

### Art, image slot, colour maths
Verdict: FUTURE-REUSABLE (colour maths and image slot); APP-SPECIFIC (`Tint` wash)
Flint: Flint/crates/flint/src/views/widgets.rs:12-27 — initials `avatar` (Flint's one ornament).
Flint: Flint/crates/flint/src/util/identity.rs:14-15 — avatar palette.
Flint: no fade-in image slot.
Markify: Markify/crates/hearth/src/art.rs:122-176 — `Cover {Ready(img, fade), Pending, Missing}` and `cover_tile` (keeps its size, ground under a fading image, a glyph when missing).
Markify: Markify/crates/hearth/src/art.rs:180-230 — `mix`, `luminance`, `contrast` (WCAG), `rgb_to_hsl`, `hsl_to_rgb`, with tests.
Markify: Markify/crates/hearth/src/art.rs:16-72 — `Tint`/`art_tint`, the cover wash (music-specific).

Differences: image loaders differ completely (Markify `art.rs` decode buckets versus Flint `images.rs` S3-FIFO disk cache for mail). They are not UI and should not be shared here.

Extraction:
- `kit::color` (pure functions; usable for token validation tests such as "body text ≥ 4.5:1 on every ground").
- `kit::image_slot::ImageSlot { Ready(Arc<RenderImage>, f32), Pending, Missing }` with `fn image_slot(slot, size, radius, ground, missing_glyph)`.

Risk/effort: S.

### List row anatomy and hover reveal
Verdict: SIMILAR-BUT-DIFFERENT
Flint: Flint/crates/flint/src/views/list.rs:511-707 — `thread_row`: avatar, sender, subject, date; hover swaps the date for verbs.
Flint: Flint/crates/flint/src/views/list.rs:17-27 — hover is held in app state (`hovered_row`) and every hover calls `cx.notify()`. The comment says GPUI "cannot change an element's display between layout and paint".
Markify: Markify/crates/hearth/src/music.rs:98, :140-261 — `track_row`. A fixed-width trailing slot (`TRAIL_W` :103) uses `group_hover(ROW_GROUP, visible|invisible)`, so hovering costs no re-render.

Differences: state-driven re-render versus pure group-hover visibility (the cheaper approach Markify's perf notes rely on: "hover churn … only the hovered row changes", docs/performance.md:96). Row heights are 48 versus 56/48.

Extraction: `kit::row::ListRow::new(id).lead(el).primary(el).secondary(el).trailing(meta).hover_actions(els)`, with a fixed trailing width and group-hover visibility. The music and mail content stays in each app.

Risk/effort: M.

### Windowed long lists
Verdict: FUTURE-REUSABLE (Markify has it; Flint needs it per Flint/TODO.md:83-86 and ISSUES.md:109-111)
Flint: Flint/crates/flint/src/views/list.rs:50-66 — one `overflow_y_scroll` div builds every loaded row.
Flint: Flint/crates/flint/src/views/list.rs:74-87 — infinite scroll is checked *inside render* (`max - offset < 400`) and pages 50 at a time.
Markify: Markify/crates/markify/src/views/root.rs:209-247 — `RowWindow`, `ROW_OVERSCAN = 200` (:225), `covers()` re-check.
Markify: Markify/crates/markify/src/views/root.rs:250 — `row_range` (pure function).
Markify: Markify/crates/markify/src/views/root.rs:392-488 — `page_frame`: header, built rows, one spacer per unbuilt run, footer, all in one scroll container. The keyboard row is always kept (`keeps`, :244). A canvas asks for another frame if layout moved past the built rows (:473-485).
Markify: Markify/crates/markify/src/views/root.rs:490-506 — `plan_rows`.
Markify: Markify/crates/markify/src/views/root.rs:686-697 — `sidebar_rows`.
Markify: Markify/crates/markify/src/views/pages.rs:479-488 — `track_rows`.
Results are in Markify/docs/performance.md:55-89 (Liked Songs 290 ms down to 11 ms a frame).

Differences:
- Markify needs one fixed row height per run. Flint's list mixes section rows (26 + 28 + 4) with 48 rows and bundle rows.
- I can't tell from the code, commit `5e47bc3` or the docs why Markify avoided GPUI `uniform_list`/`list` ($REG/gpui-pre-0.3.11/src/elements/uniform_list.rs:22, list.rs:24).
- Inferred reason: the page's header (cover wash, title), the rows and the footer share one `ScrollHandle`, which `bounds_for_item`/`scroll_to_item` address by child index. The goal was a pixel-identical page. `uniform_list` would need uniform items (the header is not), and `list` brings its own `ListState` scroll model.
- gpui-base also has `VirtualList` for variable sizes ($REG/gpui-base-0.9.0/src/virtual_list.rs:139-174).

Extraction:
- `kit::window_rows`: pure `row_range(n, h, over, y, view_h, top, reveal, near) -> Range<usize>` plus `fn spacer_runs(n, keep: impl Fn(usize)->bool, row_h) -> Vec<Slot>` for mixed pages that must stay one scroll container (Markify).
- For a plain feed with mixed heights (Flint), recommend a thin wrapper over GPUI `list`/`ListState`. Extending Markify's approach to variable heights means reimplementing what `list` already measures.
- Move Flint's near-bottom paging trigger out of render into the wrapper's "reached end" callback.

Risk/effort: M.

### Selection model (cursor, anchor, set)
Verdict: FUTURE-REUSABLE (Markify only; Flint has no list keyboard navigation at all)
Flint: none. No j/k, no multi-select, no shift-range, no ⌘A. Bindings are only those in Flint/crates/flint/src/app.rs:49-76. TODO.md:41-42 waits "once the list has j/k navigation".
Markify: Markify/crates/markify/src/selection.rs:1-147 (plus tests to :225) — `Selection {cursor, anchor, set: BTreeSet<usize>}`:
- `single`, `toggle` (⌘-click), `extend_to` (⇧), `click(i, shift, cmd)`
- `step(delta, n, extend)`, `all(n)`, `indices()`, `restore(rows, cursor)`, `select_range`, `clamp`
- `position_of` (:8-11)
Markify: Markify/crates/markify/src/interact.rs:22-25 — `nearest`. Used for the page and the queue (app.rs:224-227).

Differences: n/a. It has no GPUI dependency.

Extraction: move `kit::selection` unchanged, plus `nearest`/`position_of`. Flint gets j/k, shift-range and ⌘A by binding actions to it.

Risk/effort: S (first extraction; pure and tested).

### Keyboard model (bare keys versus text fields, escape layering, pane focus)
Verdict: SIMILAR-BUT-DIFFERENT
Flint: Flint/crates/flint/src/app.rs:47-76 — actions under the `"Flint"` key context; zoom is global.
Flint: Flint/crates/flint/src/app.rs:1277-1282 — `editing()`: any focus other than the root's `self.focus` counts as typing.
Flint: Flint/crates/flint/src/app.rs:1284-1302 — `on_escape` picks the topmost layer: search, then menus, then composer, then reply, then back, then inbox.
Flint: Flint/crates/flint/src/views/root.rs:28-45 — every handler is registered on the root div.

Markify: Markify/crates/markify/src/keys.rs:224-280 — about 50 bindings under the `"Markify"` context.
Markify: Markify/crates/markify/src/keys.rs:284-290 — `typing()` lists 4 inputs explicitly.
Markify: Markify/crates/markify/src/keys.rs:294-304 — `drop_hidden_focus`.
Markify: Markify/crates/markify/src/keys.rs:306-319 — `stand_down` and `menu_holds`, repeated in nearly every handler (:323-640).
Markify: Markify/crates/markify/src/keys.rs:658-695 — `on_back`, the escape layering.
Markify: Markify/crates/markify/src/keys.rs:91-150 — `ListKey`/`StepKey` routing.
Markify: Markify/crates/markify/src/interact.rs:14-19 — `Area {Page, Queue}` is the pane focus, as an enum rather than FocusHandles.

Differences: Flint's "focus ≠ root" test is general; Markify's per-input list is fragile, because a new field must be added to it. Both keep one root `FocusHandle` (Flint app.rs:229, Markify app.rs:246). The escape order and routing are app semantics.

Extraction:
- `kit::keys`: `fn typing(window, root: &FocusHandle) -> bool` (Flint's rule).
- A `Guard` helper or macro to cut the `menu_holds`/`stand_down` boilerplate.
- An optional `LayerStack` (ordered `Vec<(LayerId, on_escape)>`) if the owner wants escape handled generically.
- Bindings, `Area` and the ordering stay in each app.

Risk/effort: S for the helpers; escape layering is optional (M).

### Text selection over custom-painted text
Verdict: APP-SPECIFIC
Flint: Flint/crates/flint/src/views/mailview.rs:15-19, :399-454, :611-655 — takes part in gpui-base window selection (`TextSelectionHandle/Registration/Coverage`) for Blitz-painted mail.
Flint: Flint/crates/flint/src/views/thread.rs:699-701 — `SelectableText` with `selection_color(ca(ACCENT,0.3))`.
Markify: none. Lyrics are painted (lyrics_paint.rs) and not selectable.

Differences: n/a. The toolkit already provides the mechanism.

Extraction: none beyond `install()` setting `Tokens.selection` into `base::Theme.tokens.colors.selection`, so per-element `selection_color` goes away.

Risk/effort: —

### Window setup and app shell (main.rs)
Verdict: SHARED (converged; near-identical)
Flint: Flint/crates/flint/src/main.rs:51-86 — `application().with_assets().with_http_client()`, then `gpui_kit::init`, `bind_keys`, `menus::install`, quit-on-last-window-closed (:58-63).
Flint: Flint/crates/flint/src/main.rs:65-77 — 1440×900 centred, min 800×600, transparent titlebar, traffic lights at (20, 18), Opaque. Then `open_window`, `activate(true)`.
Flint: Flint/crates/flint/src/views/root.rs:58-70 — drag band as a 30 pt flex row; double-click calls `titlebar_double_click`, otherwise `start_window_move`.

Markify: Markify/crates/markify/src/main.rs:35-74 — the same sequence and values. Differences: min 900×600, size from `MARKIFY_SIZE` (dev.rs:58-66), `WindowKind::PopUp` for screenshot runs.
Markify: Markify/crates/markify/src/views/root.rs:164-178 — the same drag-band handler, but absolutely positioned over a scrolling page.

Differences:
- **Markify installs no menu bar and binds no ⌘Q** (`rg set_menus|cmd-q` finds nothing in Markify). Flint's menus.rs:1-2 says "Without it a bundled Flint has no ⌘Q".
- Neither app persists window size or position.

Extraction:
- `kit::shell::AppShell { title, default_size, min_size, traffic_lights, assets }`, with `fn run<V>(self, build: impl FnOnce(&mut Window,&mut App)->Entity<V>)` covering init, quit-on-last-window and activate.
- `fn drag_band(height) -> Stateful<Div>`.
- `kit::menus::standard(app_name, extra: Vec<Menu>)` for About, Settings, Services, Hide, Hide Others, Show All, Quit, with the cmd-q, cmd-h and alt-cmd-h bindings (from Flint menus.rs:7-33).
- An optional `WindowBoundsStore` callback.

Risk/effort: S.

### Logging when bundled, single instance
Verdict: SIMILAR-BUT-DIFFERENT
Flint: Flint/crates/flint/src/applog.rs:10-39 — when stderr is not a TTY inside `.app`, it `dup2`s stdout and stderr to `~/Library/Logs/Flint/flint.log`, rotating `previous`. Panics are captured too.
Flint: Flint/crates/flint/src/single.rs:10-15 — instance lock.
Markify: Markify/crates/markify/src/main.rs:82-101 — `env_logger::Target::Pipe(file)` only, so panics in the installed app go nowhere. No instance lock.

Differences: fd-level versus logger-level redirection.

Extraction: `kit::shell::log_to_file_when_bundled(app_name)` (Flint's dup2 approach). The instance lock belongs to the data auditor (it guards Flint's outbox).

Risk/effort: S.

### Dev harness (open steps, keystrokes, screenshot), frame stats
Verdict: SIMILAR-BUT-DIFFERENT (harness); FUTURE-REUSABLE (frame stats)
Flint: Flint/crates/flint/src/dev.rs:1-131 — `FLINT_OPEN` steps including `keys:` sent through `dispatch_keystroke` (:47-62); `FLINT_SHOT` uses `render_to_image` after a delay (:106-130).
Markify: Markify/crates/markify/src/dev.rs:44-66 and :385-443 — `MARKIFY_OPEN/SHOT/SIZE`, `pump_frames` (draws on a timer with the display asleep), waits for art to load.
Markify: Markify/crates/markify/src/frame_stats.rs:1-12, :41-135 — frame timing p50/p95 and `scroll_bench`.

Differences: env prefixes, readiness predicates, Markify's frame pump.

Extraction: `kit::dev::{Shot::from_env(prefix), dispatch_keys(window, &str), pump_frames, frame_stats::probe()}`, with an app-supplied `ready: impl Fn(&V)->bool`. Steps per screen stay in each app.

Risk/effort: S–M.

### Motion
Verdict: SIMILAR-BUT-DIFFERENT (Flint has none; Markify's is ad hoc)
Flint: none. ISSUES.md:113-114 says "CSS spinner, enter/fade transitions … are not reproduced".
Markify: Markify/crates/markify/src/views/overlays.rs:120 — toast 180 ms.
Markify: Markify/crates/markify/src/views/states.rs:42 — breathing 1400 ms.
Markify: Markify/crates/hearth/src/music.rs:120-122 — level bars 780/620/900 ms.
Markify: Markify/crates/markify/src/wash.rs:8, :50-58 — crossfade 400 ms, its own smoothstep.
Markify: Markify/crates/markify/src/interact.rs:109 — `FLASH_MS` 900.
Markify: Markify/crates/markify/src/views/now_playing.rs:177-196 — its own `ease_in_out/ease/ease_out`.

Differences: smoothstep is written three times (wash.rs:56, now_playing.rs:189, lyrics_backdrop.rs:303). `white(alpha)` is duplicated (lyrics.rs:328, lyrics_paint.rs:78). Neither app honours reduced motion, although gpui-base reads it ($REG/gpui-base-0.9.0/src/reduce_motion.rs:1-8).

Extraction: `Tokens.motion` modelled on gpui-component `MotionTokens` (fast 120, normal 180, slow 280, and easings), `kit::motion::{smoothstep, ease_out_cubic, Crossfade<T>}` (the generic core of `Wash`), and a `reduced()` check.

Risk/effort: S.

### Root view structure and navigation
Verdict: SIMILAR-BUT-DIFFERENT
Flint: Flint/crates/flint/src/views/root.rs:12-104 — one `FlintApp` entity (about 41 fields) renders everything; child entities exist only for inputs.
Flint: Flint/crates/flint/src/app.rs:239, :760-780 — navigation is `view: Screen` plus a one-level `prev_view`.
Markify: Markify/crates/markify/src/app.rs:150 — one `MarkifyApp` (about 70 fields); `LyricsView` is the only child view (views/lyrics.rs:347).
Markify: Markify/crates/markify/src/app.rs:177, :734-765 — `history`/`forward` stacks capped at 100.
Markify: Markify/crates/markify/src/app.rs:767 — `open_route` (load per route, `page_seq` cancellation).
Markify: Markify/crates/markify/src/views/root.rs:286 — back and forward chevrons.

Differences: one level versus a browser-style trail. Both pay "one view, so every notify redraws the window" (Markify/docs/performance.md:73-74, :124-127).

Extraction: don't share the root. Use gpui-base `History<T>` ($REG/gpui-base-0.9.0/src/history.rs:8-113: push, back, forward, max_entries, retain) instead of hand-rolled stacks, and write down "page as a cached child entity" as the recommended structure for new apps. `open_route` loading is app-specific.

Risk/effort: S to adopt `History`; L to restructure views (not recommended now).

### Music and mail domain widgets
Verdict: APP-SPECIFIC
Flint: list.rs `done_check` / `row_meta` / `send_status` (:829-897); thread, compose and editor views.
Markify: Markify/crates/hearth/src/music.rs:14-655 — `track_row`, `level_bars`, `cover_card`, transport, play, seek and slider lines, `nav_item`, `sidebar_playlist`, `fmt_duration`.
Markify: Markify/crates/markify/src/wash.rs — the `Tint` wash.
Markify: Markify/crates/markify/src/interact.rs:178-245 — drag payloads.
Markify: Markify/crates/markify/src/views/overlays.rs:17-64, :189-294 — selection bar, drag preview.

Differences: n/a.

Extraction: keep them in app crates; a `markify-ui` crate if wanted. Generic bits already listed are `glyph_button`, `slider_line`→`kit::slider`, `tabular()`, `fmt_count`. hearth's music metrics in theme.rs:87-109 should move out of any shared crate.

Risk/effort: —

---

## 1. Ranking

Smallest and safest first:
1. `selection.rs` and `nearest`/`position_of`: pure and tested.
2. `zoom.rs`: identical in both. Add zoom key binding and persistence hooks.
3. Colour maths (hearth/art.rs:180-230) and `smoothstep`/easing helpers.
4. Assets layering, switched to `icon_assets!` (deletes 42 copied SVGs and two dead files).
5. App shell: window options, drag band, quit-on-last-window, standard menu bar, log-to-file.
6. `ContextMenu<T>`, the modal and scrim, toast host, `Highlight` step policy.
7. Empty/loading/error states, scroll fades, tooltip, `LinkText`, image slot, Caret.
8. `row_range` windowing helper, plus a `list`-backed wrapper for Flint.
9. The `Tokens` struct with `install()`, and widgets rebuilt as `RenderOnce` with overrides (largest; it unblocks the "different look per app" goal).

Highest value:
- `Tokens` with `install()`. Without it no shared widget can be re-skinned, and hearth stays Flint-coloured.
- Windowing plus selection plus list keyboard navigation. Flint's two open TODOs are exactly these (TODO.md:41-42, :83-86), and Markify has working, measured code.
- States grammar and the menu bar. A cheap fix for Markify's missing ⌘Q and for Flint having no loading states.

## 2. Looks alike but should not be shared
- Escape and back ordering, and `ListKey`/`StepKey` routing. They encode each app's layers (composer and reply versus palette, lyrics and queue). Share only the `typing()` helper and the guard.
- `ToastAction` (Markify enum) and `FolderView`/`Screen`/`Route`. They are app navigation. Share the closure-based toast and `History<T>`, not the route enums.
- Image loaders (Markify `art.rs` decode buckets versus Flint `images.rs` S3-FIFO mail cache). Different policies and owners.
- Cover `Tint`/`veil` wash. It is tied to album art and a neutral-grey BG assumption.
- `track_row` versus `thread_row` contents. Share only the row anatomy and hover-reveal primitive.
- Mail text selection. Already a gpui-base mechanism, used only by Flint.
- Markify's spacer windowing as Flint's list solution. Flint's rows have mixed heights; use GPUI `list` there.

## 3. Surprises
- **Markify has no menu bar and no ⌘Q** (nothing found for `set_menus` or `cmd-q`). Flint added menus.rs for exactly this reason (menus.rs:1-2).
- **Flint strip glyphs don't brighten on hover**: the svg has a fixed colour (root.rs:116-123). hearth fixed the same trap with group-hover (widgets.rs:315-321, music.rs:350-352).
- **Flint inputs still use the base Input caret**, which hearth's own doc describes as a dark hairline on this ground (caret.rs:4-9). Both apps leave the base theme at Light defaults (gpui-component theme/mod.rs:39).
- **Contrast fix not carried back**: Flint's no-account sentence uses LABEL (list.rs:116, about 3.7:1), while Markify states.rs:98 has a rule that sentences need 4.5:1.
- **Copy drift**: `text_action` hover is `c(HOVER)` in Flint (widgets.rs:82) and `veil(HOVER)` in hearth (widgets.rs:85).
- **Dead code**:
  - `#![allow(dead_code)]` (hearth widgets.rs:6) hides 6 widgets Markify never calls: `avatar`, `dot`, `spinner`, `quiet_button`, `top_row`, `row_action`.
  - The `LINE` token is used nowhere.
  - `ROW_AVATAR`, `ROW_HEIGHT` and `STRIP_BUTTON` are unused in Markify.
  - Flint `assets/icons/check.svg` and hearth `assets/icons/refresh-cw.svg` ship but are never served; the kit's own files render instead.
- **42 of 47 hearth SVGs** are byte copies of the gpui-kit-assets catalog that `icon_assets!` already offers.
- **hearth is not app-neutral**, despite lib.rs:7: Markify glyphs (assets.rs:1-2) and music metrics (theme.rs:87-109).
- **Zoom**: Markify never persists it and lacks `cmd-shift-=`. Markify keys.rs:909 places a menu with unzoomed `px(48.)`, which shows the hazard of shadowing `px` by import.
- **Bundled Markify loses panics** (logger-only redirect, main.rs:87-90). Flint `dup2`s the fds (applog.rs:35-38).
- **Duplicated constants**: smoothstep three times in Markify; `white(alpha)` twice; modal shadow and 0.35 scrim restated in Flint search, Flint compose and Markify palette with drifted values (blur 70 versus 64, r14 versus 12, PANEL versus POPOVER); `ACCENT_DIM` lives outside theme.rs in Flint (list.rs:859).
- **Flint triggers `load_more` from inside `render_list`** (list.rs:74-87). It works, but side effects start in render.
- **Three highlight-step policies**: Flint search clamps (search.rs:151-163), Markify palette wraps (palette.rs:63), Markify menu clamps (interact.rs:151-163).
- **Neither app honours the OS reduced-motion setting**, though gpui-base provides it.
