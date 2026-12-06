Requested model gemini-4-neon; the provider reported running gemini-4-neon-high.

# UI Layer & Interaction Models Audit: Flint vs Markify

Audit of `/Users/devahschaefers/Dev/Flint` (`crates/flint`) and `/Users/devahschaefers/Dev/Markify` (`crates/hearth`, `crates/markify`), cross-checked against `gpui-kit 0.9.0` (`gpui-base 0.9.0` + `gpui-component 0.9.0` + `gpui-kit-assets 0.9.0`).

---

## Pattern-by-Pattern Audit

### Theme & design tokens
Verdict: SHARED (needs full redesign from compile-time `pub const`s to a runtime GPUI `Global` theme backed by `gpui-kit` tokens)
Flint: `/Users/devahschaefers/Dev/Flint/crates/flint/src/theme.rs:1-76` — Flat module of `pub const` hex `u32` colors (15 grounds, 10 text ramp steps, 4 accent tones, 2 status tones), 2 font-name `&str`s, 9 layout metric `f32`s (`DRAG_BAND`, `PAGE_TOP`, `TOP_ROW`, `BUTTON`, `BUTTON_SMALL`, `STRIP_BUTTON`, `BUTTON_PAD`, `ROW_AVATAR`, `ROW_HEIGHT`), plus `c(u32)` and `ca(u32, f32)` helpers. Dark-only; no light mode, no `Global`, no struct.
Markify: `/Users/devahschaefers/Dev/Markify/crates/hearth/src/theme.rs:1-125` — Lines 1–77 are a **literal copy** of Flint's `theme.rs` (same constants, same hex values, same comments). Adds `veil(grey)` (lines 79–85, white alpha veil over `BG` so hover surfaces lift album-art washes) and 7 music metrics + `art_radius(size)` (lines 87–109).
Differences:
- **Copied + appended drift**: `hearth/src/theme.rs` copied Flint's constants verbatim (including Flint-only `STRIP_BUTTON`, `ROW_AVATAR`, `ROW_HEIGHT`, `PILL_HOVER`, `DANGER`, `WARN`, all unused in Markify) and added `veil()` + music metrics.
- **How components read tokens today**: Every widget and view imports `theme::*` and bakes compile-time constants (`c(BG)`, `c(ACCENT)`, `px(BUTTON)`) directly into `Div` builders without taking `cx: &App`. This makes per-app look-and-feel and light/dark switching impossible without changing every call site.
- **Hard-coded literal audit (`rg` counts)**:
  - *Color literals outside `theme.rs`*: surprisingly low — **15** occurrences in Flint (box shadows `hsla(0.,0.,0.,0.5)` in `widgets.rs:126,263`, backdrop scrims `hsla(0.,0.,0.,0.35)` in `search.rs:333`, `ACCENT_DIM = 0x344562` in `list.rs:859`, paper ground in `mailview.rs:443`, attachment/avatar palettes in `attachments.rs` & `util/identity.rs`) and **35** in Markify+hearth (**14** of those in `hearth/src/art.rs` tests/swatches; the rest are shadows/scrims, `ca(0x000000, 0.5)` play overlays in `hearth/src/music.rs:184,197`, and shader/backdrop colors).
  - *Size/type/radius literals*: pervasive and completely untokenized — Flint `views/` has **407** numeric `px(...)` literals, **86** `text_size(...)` calls across **12** distinct sizes (`10, 10.5, 11, 11.5, 12, 12.5, 13, 13.5, 14, 14.5, 15, 24`), and **33** `rounded(...)`/`rounded_full()` calls across **10** distinct radii (`5, 6, 7, 8, 9, 10, 14, 20, 23, full`). Markify `views/` + `hearth/` has **535** numeric `px(...)` literals, **104** `text_size(...)` calls across **14** distinct sizes (`10.5, 11, 11.5, 12, 12.5, 13, 13.5, 14, 14.5, 15, 16, 20, 24, 26`), and **57** `rounded(...)`/`rounded_full()` calls across **9** distinct radii (`1, 4, 5, 7, 8, 10, 12, 20, full`).
- **Token categories actually used across both apps**:
  1. *Surfaces/grounds*: canvas (`BG`), recessed/pill (`PILL`), row hover (`ROW`), panel (`PANEL`), floating popover (`POPOVER`), hover (`HOVER`, `HOVER_STRONG`, `BUTTON_HOVER`), borders/dividers (`LINE_STRONG`, `EDGE`, `RULE_HOVER`), inactive control fill (`OFF`, `STACK`), plus translucent `veil` variants.
  2. *Text ramp*: 10 steps (`INK`, `STRONG`, `BODY`, `BRIGHT`, `MUTED`, `DIM`, `QUIET`, `META`, `LABEL`, `HINT`) — could collapse to ~5–6 semantic roles (`primary`, `secondary`, `muted`, `subtle`, `faint`, `placeholder`) with overrides.
  3. *Accent & status*: `ACCENT`, `ACCENT_HOVER`, `ACCENT_LIGHT`, `ON_ACCENT`, `DANGER`, `WARN`, plus translucent accent fills (`ca(ACCENT, 0.11..0.30)` for selection/badges/chips).
  4. *Shadows & scrims*: popover shadow (`0 16 48 α0.5`), modal/palette shadow (`0 24 64..70 α0.55`), pill shadow (`0 6 20 α0.5`), drag-preview shadow (`0 4 12 α0.45`), modal scrim (`α0.35`).
  5. *Typography*: sans family, mono family, tabular numerals feature (`tnum`), and ~6 effective type tiers (micro/overline `10.5–11.5`, caption `12–12.5`, control/sm `13–13.5`, body `14–14.5`, lead/input `15–16`, page title `24–26`).
  6. *Radii*: `xs` (`4–5`), `sm` (`6–7` buttons/items), `md` (`8` rows/primary buttons), `lg` (`10–12` cards/popovers), `xl` (`14` modals), `pill` (`20`), `full`.
  7. *Spacing & control metrics*: page rhythm (`DRAG_BAND`, `PAGE_TOP`, `TOP_ROW`), control heights (`BUTTON`, `BUTTON_SMALL`), button horizontal inset (`BUTTON_PAD`), list row pitch, gaps (`2, 4, 6, 8, 10, 12, 14, 16, 20, 28`).
  8. *Motion*: Markify uses `180ms ease_out_quint` (toast enter), `1400ms bounce(ease_in_out)` (skeleton breath), `160ms` (art fade), `400ms smoothstep` (wash crossfade); Flint has no motion tokens yet.
  9. *Density*: absent today (only global zoom exists).
- **What `gpui-kit 0.9.0` already provides (and neither app uses!)**:
  - `gpui_base::Theme` (`gpui-base-0.9.0/src/theme.rs:23-31`) is a GPUI `Global` with `appearance: ThemeAppearance`, `tokens: SemanticThemeTokens` (`ColorTokens`, `RadiusTokens`, `SpacingTokens`, `TypographyTokens`, `ShadowTokens` in `theme_tokens.rs:12-209`), `scrollbar`, `resizable`, `plot`, and `cursor_blink`.
  - `gpui_component::Theme` (`gpui-component-0.9.0/src/theme/mod.rs:151-219`) is a GPUI `Global` with `ActiveTheme` on `App`, rich `ThemeColor`, `mode: ThemeMode`, `font_family`, `mono_font_family`, `radius`/`radius_lg`, `shadow`, `focus_ring`, `scrollbar_mode`, `motion: MotionTokens` (`motion.rs:9-21` with `duration_instant/fast/normal/slow`, `easing_enter/exit/move`, `spring_control/move`), and `Theme::update(cx, |t| ...)` which syncs down to `gpui_base::Theme` and refreshes windows.
  - **Gaps in `gpui_component::Theme`**: `spacing_tokens()` always returns `SpacingTokens::default()` (`theme/mod.rs:594-596`), `typography_tokens()` only stores `md.size` and `mono_md.size` (lines 598–605), there is no `density` multiplier, and neither app calls `Theme::update` — so `gpui-kit` sits stuck in `ThemeMode::Light`! (That's why Markify had to build `hearth::Caret` and Flint had to manually override `TextViewStyle` at `views/thread.rs:708`.)
Extraction:
- Proposed crate/module: `ui-kit::theme` (or evolved `hearth::theme` stripped of all Flint/Markify hex values and music/mail metrics).
- Install ONCE at startup via `ui_kit::theme::install(theme, cx)` which stores `AppTheme` as a GPUI `Global` AND projects its semantic colors, fonts, radii, shadows, motion, and `ThemeAppearance` into `gpui_component::Theme::update(cx, ...)` / `gpui_base::Theme` so `gpui-kit`'s `Input`, `SelectableText`, `Scrollbar`, `TextView` automatically match the app's palette!
- Proposed API:
  ```rust
  #[derive(Clone)]
  pub struct AppTheme {
      pub appearance: ThemeAppearance,
      pub colors: Palette,       // semantic surface/text/border/accent/status + optional translucent veil mode
      pub typography: TypeScale, // sans, mono, xs..title (size, line_height, weight)
      pub radii: Radii,          // xs, sm, md, lg, xl, pill, full
      pub spacing: Spacing,      // xs..xxl, control_h, control_sm_h, control_pad, row_h, drag_band
      pub shadows: Shadows,      // popover, modal, pill, drag
      pub motion: MotionTokens,  // re-export or wrap gpui_component::MotionTokens
      pub density: f32,          // 1.0 default; scales spacing/heights independently of zoom
  }
  impl Global for AppTheme {}
  pub trait HasTheme { fn ui_theme(&self) -> &AppTheme; }
  pub fn install(theme: AppTheme, cx: &mut App);
  // Per-instance override: every component implements RenderOnce (not plain `-> Div`)
  // or accepts `.style_override(...)` / `Styled` refinement so callers override tokens per call or wrapper.
  ```
- What each app keeps locally: its own `theme::flint()` / `theme::markify()` constructor (supplying its distinct colors, fonts, radii, density) plus domain metrics (`STRIP_BUTTON`, `ROW_AVATAR` in Flint; `SIDEBAR`, `QUEUE_PANEL`, `BAR_HEIGHT`, `HEADER_ART`, `art_radius` in Markify).
- Blockers: Current widget functions return plain `Div`/`Stateful<Div>` without `&App` (`cx`), so they cannot read a `Global` theme. Migrating widgets to `RenderOnce` components (which receive `cx: &mut App` in `render`) unblocks both global theme reading AND builder-style per-instance overrides (`.bg(...)`, `.rounded(...)`, `.text_color(...)`, `.size(...)`).
Risk/effort: L — Touches nearly every view file in both apps, but can be done incrementally by migrating `widgets` to `RenderOnce` components reading `AppTheme` first, then replacing inline `px(...)` / color constants view by view.

---

### Core UI widgets (buttons, pills, toggles, popovers, key hints, tooltips, icon buttons)
Verdict: SHARED
Flint: `/Users/devahschaefers/Dev/Flint/crates/flint/src/views/widgets.rs:1-302` — `avatar`, `section_label`, `section_row`, `top_row`, `page_title`, `trailing_actions`, `text_action`, `row_action`, `bounded_popover_panel`, `popover_panel`, `popover_label`, `popover_item`, `popover_divider`, `spacer`, `dot`, `check`, `toggle`, `primary_button`, `quiet_button`, `pill`, `pill_button`, `spinner`, `key_hint`. Also inline chips (`views/compose.rs:295-313`, `views/list.rs:362-383`) and strip icon buttons (`views/root.rs:110-124`).
Markify: `/Users/devahschaefers/Dev/Markify/crates/hearth/src/widgets.rs:1-367` — **Literal copy** of Flint's `widgets.rs` plus `outline_button` (lines 233–235), `pill_icon_button` (lines 301–329), and `tip` tooltip (lines 347–367). Additionally, `/Users/devahschaefers/Dev/Markify/crates/hearth/src/music.rs` contains **general-purpose** widgets mixed into the music module: `tabular()` (14–16), `marked_text()` (83–95), `glyph_button()`/`row_icon_button()`/`icon_button()`/`toggle_button()`/`inert_button()` (338–453), `slider_line()`/`progress_line()`/`seek_line()` (492–547), `nav_item()` (550–576), `fmt_count()` (636–638). Also inline pill tabs (`views/library.rs:206-221`).
Differences:
- **Copy drift**: `text_action` in Flint (`widgets.rs:82`) uses `.hover(|s| s.bg(c(HOVER))...)`, while Hearth (`widgets.rs:85`) changed it to `veil(HOVER)` so hover lifts album-art washes.
- **Unused copies in Hearth**: `avatar`, `row_action`, `dot`, `toggle`, `quiet_button`, `spinner` were copied from Flint into `hearth/src/widgets.rs` and are **completely unused** in Markify (`#![allow(dead_code)]` hides them).
- **gpui-kit overlap**: `gpui-component` already ships `Button`, `Switch`, `Popover`, `Tooltip`, `Kbd`, `Badge`, `Tag`, `Spinner`, `Slider`, `Avatar`. Both apps intentionally avoided `gpui-component`'s opinionated shadcn-style widgets in favor of minimal, unstyled-by-default GPUI primitives — OR can wrap `gpui-base` headless primitives (`gpui_base::Button`, `Switch`, `Slider`, `Tooltip`, `Popover`, `Tabs`) with `AppTheme` styling so accessibility/focus/keyboard/disableable traits come for free.
Extraction:
- Proposed crate/module: `ui-kit::widgets` (`button`, `icon_button`, `pill`, `popover`, `toggle`, `tooltip`, `nav`, `slider`, `text`, `layout`).
- Convert free functions into `#[derive(IntoElement)]` `RenderOnce` structs implementing `Styled` (or exposing builder overrides), reading defaults from `cx.ui_theme()`:
  ```rust
  #[derive(IntoElement)]
  pub struct Button { id: ElementId, label: SharedString, variant: ButtonVariant, size: ButtonSize, enabled: bool, style: StyleRefinement, on_click: Option<OnClick> }
  impl Button { pub fn primary(id, label) -> Self; pub fn quiet(id, label) -> Self; pub fn outline(id, label) -> Self; pub fn text(id, label) -> Self; }
  impl Styled for Button { ... } // downstream per-instance override!
  ```
- Pull general widgets (`tabular`, `marked_text`, `glyph_button`, `icon_button`, `toggle_button`, `slider_line`, `nav_item`) OUT of `hearth/src/music.rs` into `ui-kit::widgets`.
- What each app keeps locally: domain-specific composites (`avatar` with Flint's `Contacts` resolver, `account_chip`, `done_check` in Flint; `track_row`, `cover_card`, `play_button`, `level_bars`, `sidebar_playlist` in Markify).
- Blockers: Baked `theme::*` constants and `zoom::px` calls; `tip(&'static str)` only accepts `&'static str` (should accept `impl Into<SharedString>`).
Risk/effort: M — Straightforward mechanical refactor once `AppTheme` exists; zero domain coupling.

---

### Interface zoom
Verdict: SHARED
Flint: `/Users/devahschaefers/Dev/Flint/crates/flint/src/zoom.rs:1-53` — `STEPS` (13 Chromium steps 50%–300%), `static ZOOM: AtomicU32`, `zoom()`, `set_zoom()`, `step()`, and `px(f32) -> Pixels`. Keybindings in `/Users/devahschaefers/Dev/Flint/crates/flint/src/app.rs:66-76` (macOS/Linux `cmd` + Windows `ctrl`, including `cmd-shift-=`), debounced 400ms SQLite persistence in `app.rs:436-437,1359-1383`.
Markify: `/Users/devahschaefers/Dev/Markify/crates/hearth/src/zoom.rs:1-53` — **100% byte-for-byte identical** copy of Flint's `zoom.rs`. Keybindings in `/Users/devahschaefers/Dev/Markify/crates/markify/src/keys.rs:274-277` and handlers in `keys.rs:614-625` (plus palette commands in `views/palette.rs:294-305`).
Differences:
- **Keybinding drift**: Flint binds `cmd-shift-=` and has `#[cfg(target_os = "windows")]` `ctrl-*` bindings; Markify dropped both.
- **Persistence drift**: Flint loads/saves zoom to settings (`SETTING_ZOOM`, 400ms debounce); Markify resets to 100% on every restart.
- **No unzoom helper**: Both apps repeatedly write `f32::from(self.viewport.width) / zoom::zoom()` (`flint/views/mailview.rs:299`, `markify/views/root.rs:512`, `markify/views/now_playing.rs:539,658`) — and Markify got the math wrong in `views/palette.rs:722` (`self.viewport.height / zoom - px(220.)`).
Extraction:
- Proposed crate/module: `ui-kit::zoom`.
- Shared API:
  ```rust
  pub const STEPS: [f32; 13];
  pub fn zoom() -> f32;
  pub fn set_zoom(value: f32) -> f32;
  pub fn step(direction: i32) -> f32;
  pub fn px(value: f32) -> gpui_kit::Pixels;
  pub fn unzoom(pixels: gpui_kit::Pixels) -> f32; // prevents the palette.rs unit-mixing bug
  gpui_kit::actions!(ui_zoom, [ZoomIn, ZoomOut, ZoomReset]);
  pub fn bind_keys(cx: &mut App); // cross-platform, includes cmd-shift-=
  ```
- Each app keeps locally: hooking `ZoomIn`/`ZoomOut`/`ZoomReset` (or a callback) to its own persistence backend if desired.
- Blockers: None (note `static AtomicU32` is process-wide, which is fine for single-window desktop apps; if multi-window per-window zoom is ever wanted, move into `Window` state later).
Risk/effort: S — Literally identical code already; immediate drop-in win.

---

### Bundled SVG asset source
Verdict: SHARED
Flint: `/Users/devahschaefers/Dev/Flint/crates/flint/src/assets.rs:1-31` — `struct Assets` with `OWN: &[(&str, &[u8])]` (4 icons), falling back to `gpui_kit::assets::Assets` in both `load` and `list`.
Markify: `/Users/devahschaefers/Dev/Markify/crates/hearth/src/assets.rs:1-83` — **Literal copy** of Flint's `Assets` pattern with 47 icons (Lucide + custom `-fill` transport icons) and a unit test verifying every entry contains `<svg`.
Differences:
- Identical `AssetSource` implementation (`load` linear scan over static slice → fallback to `gpui_kit::assets::Assets`; `list` filters by prefix and extends with `gpui_kit::assets::Assets`).
- Only the icon table differs (common UI icons like `search.svg`, `check.svg`, `x.svg`, `chevron-left/right/down.svg`, `info.svg`, `circle-alert.svg`, `wifi-off.svg`, `refresh-cw.svg` vs app-specific `compose.svg`/`paperclip.svg` or `play-fill.svg`/`disc-3.svg`).
- **Subtle bug in Flint**: `/Users/devahschaefers/Dev/Flint/crates/flint/assets/icons/check.svg` exists on disk (custom 2.6px stroke) but is omitted from `OWN` (`assets.rs:10-15`), so `list.rs:844` silently renders `gpui-kit-assets`'s Lucide `check.svg` instead.
Extraction:
- Proposed crate/module: `ui-kit::assets`.
- Shared API:
  ```rust
  pub struct LayeredAssets {
      layers: Vec<&'static [(&'static str, &'static [u8])]>,
  }
  impl LayeredAssets {
      pub fn new(app_icons: &'static [(&'static str, &'static [u8])]) -> Self; // app -> ui-kit common -> gpui_kit::assets::Assets
  }
  impl AssetSource for LayeredAssets { ... }
  ```
- Each app keeps locally: its own `app_icons` slice (music glyphs in Markify; mail glyphs in Flint) and can override any shared icon by name.
- Blockers: None.
Risk/effort: S — ~30 lines, zero coupling.

---

### Text caret overlay
Verdict: FUTURE-REUSABLE (or eliminable if `gpui_base::Theme` is properly installed)
Flint: none — Flint uses raw `gpui_kit::base::Input::new(&state)` (`views/search.rs:303`, `views/compose.rs:228`, `views/settings.rs:236`) and therefore suffers from `gpui-base`'s dark-grey 1px hairline caret on dark backgrounds.
Markify: `/Users/devahschaefers/Dev/Markify/crates/hearth/src/caret.rs:1-227` — `Caret` entity wrapping `Entity<InputState>`: hides `gpui-base`'s 1px caret with `f32::MIN_POSITIVE` alpha, tracks `InputEvent::Focus`/`Blur` and cursor/value changes, computes macOS blink phase from `gpui_base::Theme::cursor_blink` (`blink_phase`), supports `show_in_inactive_windows(bool)` for headless Linux/Xvfb screenshots, and paints a device-pixel-snapped 2pt accent caret via `canvas`. Used in `views/palette.rs:215`, `app.rs:132`, `views/library.rs:76`.
Differences:
- Flint doesn't have it at all; Markify built it in `hearth` specifically to fix `gpui-base`'s un-configurable 1px caret width and default-light-theme dark foreground color.
- Even after `gpui_base::Theme` is fixed to dark mode (which fixes the color), `gpui-base` still hardcodes a 1px caret width at 85% line height and hides carets in unfocused headless Xvfb windows. So `Caret` (or a thin `TextField` wrapper that pairs `Input` + `Caret`) remains genuinely useful for Flint and future apps.
Extraction:
- Proposed crate/module: `ui-kit::input::caret` (plus a `TextField` / `SearchField` helper that bundles `InputState` + `Caret` so apps don't carry two entities per field).
- Shared API:
  ```rust
  pub struct Caret { ... }
  impl Caret {
      pub fn new<V: 'static>(input: &Entity<InputState>, cx: &mut Context<V>) -> Entity<Caret>;
      pub fn color(mut self, color: Hsla) -> Self; // defaults to theme.colors.accent
      pub fn width(mut self, width: f32) -> Self;  // defaults to theme.caret_width (2.0)
  }
  pub fn show_in_inactive_windows(show: bool);
  ```
- Blockers: `caret.rs:177` hardcodes `c(ACCENT)` and `CARET_WIDTH = 2.`; trivial to read from `cx.ui_theme()` with per-instance override.
Risk/effort: S — Already isolated in `hearth/src/caret.rs` with unit tests.

---

### Inline interactive links (`LinkText`)
Verdict: FUTURE-REUSABLE
Flint: none (Flint's HTML links are hit-tested by Blitz in `views/mailview.rs:545-572`, and plain-text mail doesn't linkify URLs yet).
Markify: `/Users/devahschaefers/Dev/Markify/crates/hearth/src/link.rs:1-222` — Custom GPUI `Element` (`LinkText`) wrapping `StyledText` with byte-range links + optional search-highlight `marks`. Preserves single-line ellipsis truncation, underlines and brightens only the hovered range, sets `PointingHand`, re-checks hover on scroll (via `request_animation_frame` in `paint`, lines 151–155), and stops propagation on press/release so parent rows don't select or activate. `/Users/devahschaefers/Dev/Markify/crates/markify/src/links.rs:1-157` maps Spotify `ArtistRef`/`AlbumRef` to `Linked { text, ranges, routes }`.
Differences:
- `hearth/src/link.rs` is already 100% domain-agnostic; `markify/src/links.rs` is purely Spotify-domain mapping (`Route`, `ArtistRef`, `AlbumRef`).
- Future apps (and Flint for clickable sender/recipient lines or inline plain-text URLs) directly benefit from `LinkText`.
Extraction:
- Proposed crate/module: `ui-kit::link` (keep `markify/src/links.rs` in Markify).
- Shared API:
  ```rust
  pub type OnLink = Rc<dyn Fn(usize, &mut Window, &mut App) + 'static>;
  pub fn link_text(id: impl Into<ElementId>, text: impl Into<SharedString>) -> LinkText;
  impl LinkText {
      pub fn links(self, links: Vec<Range<usize>>, on_link: OnLink) -> Self;
      pub fn marks(self, marks: Vec<Range<usize>>) -> Self;
      pub fn hover_color(self, color: Hsla) -> Self; // default: theme.colors.text_body
      pub fn mark_style(self, style: HighlightStyle) -> Self; // default: theme.colors.text_primary + semibold
  }
  ```
- Blockers: Hardcodes `hover: u32 = BODY` and `c(INK)` in `request_layout` (`hearth/src/link.rs:32,100,102`) — easily changed to read `cx.ui_theme()` (since `Element::request_layout` already receives `cx: &mut App`!).
Risk/effort: S — Already cleanly separated in `hearth/src/link.rs` with unit tests.

---

### Context menus & anchored popovers with backdrop dismissal
Verdict: SHARED
Flint: `/Users/devahschaefers/Dev/Flint/crates/flint/src/app.rs:130-154` (`Popover`, `MenuEntry::Item|Separator`, `ContextMenu`), `/Users/devahschaefers/Dev/Flint/crates/flint/src/views/root.rs:78-103,178-205,278-318` (full-window `menu-backdrop` catching left+right mouse down, `deferred(anchored().position(...).snap_to_window_with_margin(...))`, `bounded_popover_panel`), `/Users/devahschaefers/Dev/Flint/crates/flint/src/views/list.rs:39-41,390-448` (`popover_max_height`, `header_menu`).
Markify: `/Users/devahschaefers/Dev/Markify/crates/markify/src/interact.rs:127-172` (`MenuEntry::Item(label, hint, action) | Choice(label, checked, action) | Separator`, `ContextMenu` with keyboard `selected: Option<usize>`, `step(delta)` skipping separators, `chosen()`), `/Users/devahschaefers/Dev/Markify/crates/markify/src/views/overlays.rs:130-185` (`render_context_menu` with keyboard/hover highlight unification `menu_hovered`), `/Users/devahschaefers/Dev/Markify/crates/markify/src/views/root.rs:183-200` (identical `menu-backdrop` catching left+right mouse down).
Differences:
- **Markify evolved Flint's menu significantly**: Markify added keyboard navigation (`step`, `chosen`, `selected`), hover-tracks-keyboard (`menu_hovered` so mouse hover and arrow highlight never double up), keybinding hints on `Item`, and `Choice` (checkmark column for sort/filter options). Flint's `ContextMenu` has none of those (mouse-only, no key hints, no `Choice`).
- **Viewport clamping drift**: Flint's `popover_max_height()` (`views/list.rs:40`) clamps `.max(px(1.))`; Markify's `overlays.rs:139` does `self.viewport.height - px(24.)` without clamping.
- **Callback type coupling**: Both type `Handler`/`MenuAction` as `Rc<dyn Fn(&mut AppStruct, &mut Window, &mut Context<AppStruct>)>` coupled to the concrete root app entity.
- **gpui-kit note**: `gpui_base::popover` and `gpui_component::menu::ContextMenu` exist, but both apps prefer an explicit data-driven `Vec<MenuEntry>` rendered inside a `deferred(anchored())` overlay because it integrates with their single-view keyboard dispatcher (`menu_holds`, `Escape` stack) and custom `key_anchor` positioning.
Extraction:
- Proposed crate/module: `ui-kit::menu`.
- Shared API (generic over `V: 'static` or type-erased `Rc<dyn Fn(&mut Window, &mut App)>`):
  ```rust
  pub type ActionFn = Rc<dyn Fn(&mut Window, &mut App) + 'static>;
  pub enum MenuEntry {
      Label(SharedString),
      Item { label: SharedString, hint: Option<SharedString>, active: bool, on_select: ActionFn },
      Choice { label: SharedString, checked: bool, on_select: ActionFn },
      Separator,
  }
  pub struct MenuState { pub position: Point<Pixels>, pub entries: Vec<MenuEntry>, pub selected: Option<usize> }
  impl MenuState { pub fn step(&mut self, delta: i32); pub fn trigger(&self, w: &mut Window, cx: &mut App) -> bool; }
  pub fn menu_overlay(state: &MenuState, max_height: Pixels, on_hover: ..., on_dismiss: ...) -> AnyElement;
  pub fn dismiss_backdrop(id: impl Into<ElementId>, on_dismiss: ...) -> AnyElement;
  ```
- Each app keeps locally: domain menu builders (`thread_menu`, `header_menu` in Flint; `row_menu`, `now_menu`, `collection_menu`, `sort_menu` in Markify).
- Blockers: Changing `Rc<dyn Fn(&mut MyApp, ...)>` to `cx.listener`-backed `ActionFn` (or keeping `MenuState<V>` generic over `V`) is tiny and clean.
Risk/effort: S — High reuse, immediately upgrades Flint's menus to keyboard navigation and unified hover.

---

### Toasts & floating pill action bars
Verdict: SHARED
Flint: `/Users/devahschaefers/Dev/Flint/crates/flint/src/app.rs:138-144,207,1241-1273` (`Toast { id, text, undo, action }`, `TOAST_MS = 3200`, `show_toast`/`show_toast_with`/`dismiss_toast` with seq-guarded auto-dismiss timer); `/Users/devahschaefers/Dev/Flint/crates/flint/src/views/root.rs:207-276` (`render_toast` + `render_outbox_banner`, stacked above each other at `bottom: 26` / `74`, using `pill()` + `pill_button()`).
Markify: `/Users/devahschaefers/Dev/Markify/crates/markify/src/interact.rs:111-125,262-283` (`Toast { text, action: ToastAction, seq }`, `show_toast`/`show_toast_with`, 4500ms default / 8000ms for `SetUp`); `/Users/devahschaefers/Dev/Markify/crates/markify/src/views/overlays.rs:17-126` (`render_selection_bar` + `render_toast` stacked at `BAR_HEIGHT + 16` / `+ 72`, `pill()` + `pill_button()` + `pill_icon_button()` + `180ms ease_out_quint` slide-up/fade-in animation keyed by `("toast-in", seq)`).
Differences:
- **Action representation**: Flint uses a generic optional callback (`undo: Option<Handler>`, `action: Option<SharedString>`); Markify uses an app-specific enum (`ToastAction::None | Undo | SetUp`). Flint's callback model is strictly more general.
- **Animation & polish**: Markify added `with_animation` slide-up/fade-in, `max_w(px(560.))`, `key_hint("⌘Z")` beside Undo, and conditional duration (longer when actionable). Flint has no entrance animation and no max width (only window `px(12.)` margin).
- **gpui-kit note**: `gpui_base::toast` (`ToastStack`/`ToastManager`) exists for multi-toast stacks, whereas both apps intentionally enforce **one single centered floating pill** that replaces the previous toast on `seq` bump (and lifts above a second bottom bar like outbox banner or multi-selection bar).
Extraction:
- Proposed crate/module: `ui-kit::toast`.
- Shared API:
  ```rust
  pub struct ToastAction { pub label: SharedString, pub hint: Option<SharedString>, pub on_click: ActionFn }
  pub struct ToastSpec { pub text: SharedString, pub action: Option<ToastAction>, pub duration: Duration }
  pub struct ToastHost { current: Option<(u64, ToastSpec)>, seq: u64 }
  impl ToastHost {
      pub fn show<V: 'static>(&mut self, spec: ToastSpec, cx: &mut Context<V>); // spawns seq-guarded timer
      pub fn dismiss(&mut self);
      pub fn render(&self, bottom_offset: Pixels, cx: &App) -> Option<AnyElement>; // includes theme-driven slide-in animation
  }
  ```
- Each app keeps locally: calculating `bottom_offset` (above outbox banner in Flint; above player bar + selection bar in Markify) and domain pill bars (`render_outbox_banner`, `render_selection_bar`, both built from `ui-kit::widgets::Pill`).
- Blockers: Minimal; unify `ToastAction` to callback-based instead of Markify's enum.
Risk/effort: S — Clean, self-contained, gives Flint animated toasts for free.

---

### ⌘K command palette / search modal & fuzzy matching
Verdict: SIMILAR-BUT-DIFFERENT (shared modal shell + fuzzy matcher; domain-specific item sources & execution)
Flint: `/Users/devahschaefers/Dev/Flint/crates/flint/src/views/search.rs:1-340` — ⌘K full-text search overlay (`SearchState`: `InputState`, 120ms debounce, FTS5 SQLite query with `MIN_QUERY = 2`, `RESULT_LIMIT = 8`, `selected: usize`, `ScrollHandle` with `scroll_to_item`, `"Conversations"` + `"Actions"` ("Compose to …") groups, footer with `↑↓ navigate` / `⏎ open`, `560px` panel, `pt(64)`, `rounded(14)`, backdrop `α0.35`, hover sets `selected`).
Markify: `/Users/devahschaefers/Dev/Markify/crates/markify/src/views/palette.rs:1-792` — ⌘K command palette (`Palette`: `InputState` + `Caret`, `fuzzy_match` + `tidy` scorer with matched byte ranges, 120ms debounced async mirror song search, `selected` preserved across async results via `selection::position_of`, wrap-around `move_selection`, empty-query context/recent/commands, grouped results (`Top result`, `Playlists`, `Albums`, `Artists`, `Your songs`, `Go to`, `Commands`, `Spotify`), multi-verb `↩` / `⌥↩` / `⇧↩` execution, `600px` panel, `pt(110)`, `rounded(12)`, backdrop `α0.35`, NO scroll-to-selected, NO hover-updates-selected, NO footer).
Differences:
- **Interaction drift**:
  - Flint scrolls to selected item (`s.scroll.scroll_to_item(s.selected + 1)`) and syncs hover → `selected`; Markify doesn't scroll results on arrows and lets hover highlight independently of `selected`.
  - Markify wraps selection (`rem_euclid`), highlights matched substrings (`fuzzy_match`), preserves selection when async results arrive (`position_of`), and renders a visible `Caret`; Flint clamps selection (`saturating_sub`/`min`), has no fuzzy matcher, and lacks `Caret`.
  - Markify has a zoom bug at `palette.rs:722`: `.max_h(self.viewport.height / hearth::zoom::zoom() - px(220.))` (divides unzoomed `viewport.height` by zoom and subtracts zoomed `px(220.)`, collapsing the list at high zoom!).
- **Domain semantics**: Flint's ⌘K is an async FTS conversation search + single "Compose to …" action; Markify's ⌘K is a hybrid local fuzzy command/library launcher + async song search + 3 playback placements (`Now`/`Next`/`Last`).
- **gpui-kit note**: `gpui_component::command` (`Command`, `CommandState`, `CommandGroup`, `CommandItem`) already provides a full command palette, though with `gpui-component`'s default styling and synchronous item list.
Extraction:
- Proposed crate/module: `ui-kit::palette` (modal shell + grouped result list + keyboard/scroll/hover plumbing) and `ui-kit::fuzzy` (`fuzzy_match`, `tidy`).
- Shared API:
  ```rust
  pub fn fuzzy_match(query: &str, text: &str) -> Option<(i32, Vec<Range<usize>>)>;
  pub fn tidy_match(text: &str, ranges: &[Range<usize>]) -> bool;

  pub struct PaletteShell { width: f32, top_offset: f32, footer: Option<AnyElement>, ... }
  // Renders backdrop + occluding panel + icon/input/caret/esc header + scrollable grouped rows
  // with unified hover/selection and scroll_to_item, taking app-rendered row content.
  ```
- Each app keeps locally: query execution (FTS5 vs local fuzzy + mirror), grouping rules, and item action dispatch (`Placement` modifiers in Markify; `Compose to` / `open_thread` in Flint).
- Blockers: `MarkifyApp` handles palette arrow/enter keys inside global `keys.rs:778-785` rather than a `"Palette"` key context (whereas Flint uses `.key_context("Search")` + `Search > Input` bindings at `app.rs:60-62`). Standardizing on a `"Palette > Input"` key context simplifies both apps.
Risk/effort: M — Extracting `fuzzy` is S; extracting `PaletteShell` is M due to key-context unification.

---

### Empty, loading, error states & breathing skeletons
Verdict: FUTURE-REUSABLE (shared concept, vastly more mature in Markify)
Flint: `/Users/devahschaefers/Dev/Flint/crates/flint/src/views/list.rs:99-127,822-824` — Inline `render_no_account` (centered title `15pt semibold`, `320px` detail `13pt`, `primary_button`) and `empty_notice(text)` (`py(60)` centered `14pt` `META`). Static ring `spinner()` (`views/widgets.rs:290-297`) and `"…"` `html_placeholder()` (`views/mailview.rs:616-618`). No skeletons, no retry countdowns.
Markify: `/Users/devahschaefers/Dev/Markify/crates/markify/src/views/states.rs:1-498` — Cohesive grammar for all in-between states:
  - `ghost(w, h)` & `ghost_line(w, h, line)` (29–36) + `breathing(id, el)` (`1400ms` bouncing opacity animation `0.55..1.0`, lines 39–46)
  - `message(icon, title, detail, actions)` (59–68, 83–103): 44pt circular icon badge, `15pt` semibold title, `400px` `13pt` detail, optional action slot
  - `countdown(Instant)` (71–80), `since(ms)` relative time formatter (475–483), inline partial/cached status banners (`partial_problem`, `cached_line`, 161–213)
  - Domain ghosts (`ghost_grid`, `ghost_tiles`, `ghost_rows`, `ghost_sidebar_rows`) and `render_setup`.
Differences:
- Flint's `render_no_account` (`list.rs:103-125`) and Markify's `message()` (`states.rs:83-103`) converged independently on almost the exact same centered empty-state layout (`pt(140..180)`, `15pt` semibold `INK` title, `13pt` muted centered detail, action button below), except Markify adds an icon badge and fixed contrast (`QUIET` instead of Flint's low-contrast `LABEL`).
- **gpui-kit note**: `gpui_component::empty` and `gpui_component::skeleton`/`shimmer` exist, though `ghost` + `breathing` is only 15 lines and matches the flat non-shimmer aesthetic.
Extraction:
- Proposed crate/module: `ui-kit::states` (`EmptyState` / `StateMessage`, `SkeletonBlock` / `ghost`, `breathing`, `StatusBanner`).
- Shared API:
  ```rust
  #[derive(IntoElement)]
  pub struct StateMessage { icon: Option<SharedString>, title: SharedString, detail: SharedString, action: Option<AnyElement>, top_pad: Option<f32> }
  pub fn ghost(w: f32, h: f32) -> Ghost;
  pub fn ghost_line(w: f32, cap_h: f32, line_h: f32) -> Div;
  pub fn breathing(id: impl Into<ElementId>, child: impl IntoElement + 'static) -> AnyElement;
  ```
- Each app keeps locally: domain-shaped skeleton layouts (`ghost_rows`, `ghost_grid`, `render_setup` in Markify; thread-row skeletons in Flint) and domain error classifiers (`Problem` in Markify).
- Blockers: None; depends only on `AppTheme` (colors, spacing, motion duration).
Risk/effort: S — Very small, self-contained, immediately lifts Flint's empty/loading screens.

---

### Scroll fades & inline search/filter fields
Verdict: FUTURE-REUSABLE
Flint: `/Users/devahschaefers/Dev/Flint/crates/flint/src/views/list.rs:50-67` — Plain `overflow_y_scroll().restrict_scroll_to_axis()` with no edge fades; search is modal-only (`views/search.rs:293-305`).
Markify:
  - Scroll edge fades in `/Users/devahschaefers/Dev/Markify/crates/markify/src/views/root.rs:72-93` (top fade when `scroll.offset().y < px(-4.)`, bottom fade `28pt` into `BG`) and `views/root.rs:636-644` (sidebar bottom fade `24pt` into `BG`).
  - Inline search/filter fields in `/Users/devahschaefers/Dev/Markify/crates/markify/src/views/pages.rs:1203-1246` (title-sized search input + icon + clear `×` button + `esc`/shortcut hint) and `/Users/devahschaefers/Dev/Markify/crates/markify/src/views/library.rs:224-244` (compact `200px` filter pill + `/` / `esc` hint).
Differences:
- Markify hand-writes identical `linear_gradient(180., linear_color_stop(ca(BG, 0.), 0.), linear_color_stop(c(BG), 1.))` overlays in 3 places (and `gpui_base::ScrollableMask` also exists for masked scroll edges, though solid-ground linear-gradient overlays are cheaper and simpler when scrolling over a known surface color).
- Inline search/filter fields in Markify (`pages.rs` and `library.rs`) repeat the same Input + Caret + icon + clear button + key_hint choreography.
Extraction:
- Proposed crate/module: `ui-kit::widgets::scroll_fade` and `ui-kit::widgets::search_field`.
- Shared API:
  ```rust
  pub fn scroll_fade(edge: Edge, height: f32) -> ScrollFade; // reads theme.colors.bg, overrideable via .color(...)
  pub struct SearchField { input: Entity<InputState>, caret: Entity<Caret>, ... } // icon, clear button, idle/focused key hints
  ```
- Blockers: None.
Risk/effort: S — Purely presentational helpers.

---

### Virtualised / windowed lists
Verdict: SHARED (Markify built it; Flint `ISSUES.md:109-111` & `TODO.md:72-85` explicitly needs it)
Flint: `/Users/devahschaefers/Dev/Flint/crates/flint/src/views/list.rs:75-87,229-296` — Renders **every** loaded thread row on every redraw inside a single `overflow_y_scroll()` `Div` (`page`), fetching 50 rows at a time via infinite scroll (`max - offset < px(400.)`). No windowing or virtualisation; `TODO.md:83-85` flags this as needed once lists hold up to 1,000 rows.
Markify: `/Users/devahschaefers/Dev/Markify/crates/markify/src/views/root.rs:206-272,392-507,545-588,686-697` (`RowWindow`, `row_range`, `plan_rows`, `page_frame`, `sidebar_rows`) and `/Users/devahschaefers/Dev/Markify/crates/markify/src/views/pages.rs:479-496,898,968,1178` (`track_rows` skipping non-kept rows). Documented in `/Users/devahschaefers/Dev/Markify/docs/performance.md:51-127` (cut 3,000-song scroll frame CPU from 452ms → 6.6ms).
Differences & analysis vs GPUI's `uniform_list` / `list` / `v_virtual_list`:
- **Why Markify didn't use GPUI's `uniform_list` or `list`**:
  1. `gpui::uniform_list` requires EVERY child in the scroll container to share the exact same height (measured from item 0). Both Markify (`page_frame`: variable-height album/playlist header + cover + description + action bar above the tracks, plus footer below) and Flint (`page`: header + variable count of smart-inbox bundle rows + date section headers interspersed among 48pt thread rows) scroll the **entire page as one scroll container**. Using `uniform_list` would force a nested scroll container below the header, breaking whole-page scroll, Markify's wash-scroll (`root.rs:156`), and Markify's sticky mini-header (`root.rs:330`).
  2. `gpui::list` (`ListState`) supports heterogeneous heights, but requires imperative `ListState::splice` syncing on every list mutation and replaces `ScrollHandle` with `ListState`, breaking simple `scroll.offset()` / `bounds_for_item()` integration.
  3. `gpui_kit::base::v_virtual_list` (`gpui-base-0.9.0/src/virtual_list.rs:139`) supports variable heights via a precomputed `Rc<Vec<Size<Pixels>>>` on top of `ScrollHandle`, which works well for pure lists or lists whose headers/sections have known heights, **but** fails when an arbitrary wrapping header above the list doesn't know its height until Taffy lays it out.
- **How Markify's spacer-windowing solves this**: `page_frame` lays out the real header normally inside one standard `ScrollHandle` container, reads where item `rows_start` landed on the previous frame (`scroll.bounds_for_item(rows_start)`), computes `row_range` with `ROW_OVERSCAN = 200pt`, builds only visible rows (plus the keyboard cursor row), collapses every skipped run into a single `div().h(px(row_h * run))` spacer, maps logical row indices → child indices (`row_child`) for `scroll_to_item`, and attaches a zero-size post-paint `canvas` probe (`root.rs:477-483`) that calls `request_animation_frame()` if a jump moved the viewport outside the built window.
- **What Flint needs beyond Markify's current `RowWindow`**:
  - Markify's `RowWindow` assumes a single contiguous run of uniform-height rows (`row_h`) after `header`.
  - Flint's inbox has **sectioned** uniform rows (`Today`, `Yesterday`, `This week` headers of height `58pt` interleaved with `48pt` thread rows — note Flint's `list.rs:265` already relies on fixed `SECTION_ROW + SECTION_GAP` and `ROW_HEIGHT`!).
  - Markify's `docs/performance.md:118-121` also notes the **Library grid** (750 albums = 76–85ms/frame) needs the exact same windowing by grid row!
Extraction:
- Proposed crate/module: `ui-kit::list::window` (generalized spacer-windowing over `ScrollHandle`, NOT wrapping `uniform_list`; optionally offer a thin wrapper around `gpui_base::v_virtual_list` only for standalone full-height uniform lists with no dynamic header).
- Shared API supporting both flat uniform lists (Markify tracks, sidebar, grids) and sectioned lists (Flint inbox/folders):
  ```rust
  pub struct ListWindowState {
      scroll: ScrollHandle,
      rows_start: usize,
      laid_out_key: Option<(u64, usize)>, // route/list identity + item count
      pending_scroll: Option<ScrollRequest>, // EnsureVisible(idx) | RevealAt { idx, top_offset_rows }
  }
  pub enum ItemSpec { Row(f32), SectionHeader(f32) } // or fixed pitch + section breaks
  pub struct WindowPlan { pub visible: Range<usize>, ... }
  impl ListWindowState {
      pub fn plan_uniform(&mut self, key: u64, count: usize, row_h: f32, viewport_h: Pixels, overscan: f32) -> WindowPlan;
      pub fn plan_sections(&mut self, key: u64, sections: &[usize], header_h: f32, row_h: f32, viewport_h: Pixels, overscan: f32) -> SectionWindowPlan;
      pub fn build_container(
          &mut self,
          id: impl Into<ElementId>,
          header: Vec<AnyElement>,
          plan: &WindowPlan,
          keep_extra: Option<usize>, // e.g., keyboard cursor
          render_item: impl FnMut(usize) -> AnyElement,
          footer: Vec<AnyElement>,
      ) -> AnyElement; // emits spacers, handles scroll_to_item, installs post-paint coverage probe
  }
  ```
- Note: Also eliminates Markify's duplicated sidebar windowing logic (`views/root.rs:545-588,686-697`, which currently re-implements `RowWindow` by hand with `SIDEBAR_PITCH`/`SIDEBAR_GAP`).
- Blockers: None — Markify's `row_range` is already pure math with unit tests (`views/root.rs:1665-1708`).
Risk/effort: M — High value, solves Flint's list perf (`TODO.md §4`) and Markify's remaining library-grid & sidebar duplication in one clean primitive.

---

### Row cursor & multi-selection model
Verdict: FUTURE-REUSABLE
Flint: none today — Flint has no keyboard list cursor or multi-select yet, though `TODO.md:41` explicitly notes "once the list has j/k navigation".
Markify: `/Users/devahschaefers/Dev/Markify/crates/markify/src/selection.rs:1-225` — Pure, zero-GPUI-dependency `Selection` state machine (`cursor`, `anchor`, `BTreeSet<usize>`) supporting `single`, `toggle` (⌘-click), `extend_to` (⇧-click / ⇧j / ⇧k), `click(i, shift, cmd)`, `step(delta, n, extend)`, `all(n)`, `select_range`, `clamp(n)`, `restore(rows, cursor)`, plus `position_of(keys, key)` (and `nearest(keys, key, was)` in `interact.rs:23-26`) for keeping cursor/selection stable when underlying list data mutates or re-sorts. Used twice in Markify (`sel` for page rows, `queue_sel` for queue rows).
Differences:
- Completely domain-agnostic (operates purely on `usize` indices and `&str` keys).
- Markify also renders contiguous selected rows as a joined rounded block (`joined: (bool, bool)` in `hearth/src/music.rs:55,280-281`), a visual pattern reusable by any multi-select list.
Extraction:
- Proposed crate/module: `ui-kit::selection` (or `ui-kit::list::selection`).
- Shared API: Literally `selection.rs` as-is + `nearest()` + `Selection::joined(i) -> (bool, bool)` helper:
  ```rust
  pub struct Selection { pub cursor: Option<usize>, ... }
  impl Selection {
      pub fn click(&mut self, i: usize, shift: bool, cmd: bool);
      pub fn step(&mut self, delta: i32, n: usize, extend: bool);
      pub fn joined(&self, i: usize) -> (bool, bool); // (selected(i-1), selected(i+1))
      pub fn restore(&mut self, rows: Vec<usize>, cursor: Option<usize>);
      ...
  }
  pub fn position_of<'a>(keys: impl IntoIterator<Item = &'a str>, key: Option<&str>) -> Option<usize>;
  pub fn nearest<'a>(keys: impl IntoIterator<Item = &'a str>, key: Option<&str>, was: usize) -> Option<usize>;
  ```
- Blockers: None (zero dependencies outside `std`).
Risk/effort: S — Direct move with existing unit tests.

---

### Keyboard dispatch, input-focus gating & Escape layer stack
Verdict: SIMILAR-BUT-DIFFERENT (small focus/gating helpers are SHARED; keymaps & routing state machines are APP-SPECIFIC)
Flint: `/Users/devahschaefers/Dev/Flint/crates/flint/src/app.rs:25-77,1277-1392` — Root `KEY_CONTEXT = "Flint"`, sub-contexts `"Compose"` (`views/compose.rs:317`, `views/thread.rs:587`) and `"Search"` (`views/search.rs:278`). Guards bare-key shortcuts (`/`, `⇧P/D/S`) with `editing(window, cx)` (`window.focused(cx).is_some_and(|f| f != self.focus)`, lines 1278–1283). Escape peels layers top-down: search → menus → composer → reply → back (`on_escape`, lines 1285–1303).
Markify: `/Users/devahschaefers/Dev/Markify/crates/markify/src/keys.rs:1-800` and `/Users/devahschaefers/Dev/Markify/crates/markify/src/views/now_playing.rs:47-80` — Root `KEY_CONTEXT = "Markify"`, sub-context `"NowPlaying"` (which swallows 16 list keys via `SWALLOWED`). Guards bare keys with `typing(window, cx)` (manually enumerating all 4 `InputState` focus handles, `keys.rs:284-289`), `stand_down()` (lines 306–313), `menu_holds()` (lines 317–319), and `drop_hidden_focus()` (`keys.rs:294-303`, called every frame at `views/root.rs:32` because GPUI keeps focus on an unmounted `InputState`!). Escape peels layers top-down: menu → palette → blur text field → lyrics → library filter → queue → clear multi-select → back (`keys.rs:658-693`). Also switches focus between `Area::Page` and `Area::Queue` via `Tab`/`q`.
Differences:
- **Converged independently with a key bug fix in each**:
  - Flint's `editing()` (`window.focused(cx) != Some(self.focus)`) is cleaner and doesn't break when a new `InputState` is added (Markify's manual 4-field `typing()` list is fragile!).
  - Conversely, Markify discovered a real GPUI footgun (`drop_hidden_focus`): when a view hides an `InputState` without explicitly re-focusing root, GPUI leaves keyboard focus trapped in the hidden input, silently killing all bare-key shortcuts. Flint handles this ad-hoc in `close_search`, `close_composer_ui`, `enter`, etc.
  - Markify's `menu_holds()` check is repeated **24 times** across `register_actions` (`keys.rs:322-612`), whereas a GPUI key context on the open menu (or a focus trap via `gpui_base::FocusTrapElement`) would eliminate all 24 manual guards.
Extraction:
- Proposed crate/module: `ui-kit::keys` (tiny focus-gating utility, NOT a monolithic keymap).
- Shared API:
  ```rust
  /// True when a child input/control (anything other than `root_focus`) owns keyboard focus.
  pub fn child_has_focus(root: &FocusHandle, window: &Window, cx: &App) -> bool;
  /// Propagates the current action if a child has focus; returns true if stood down.
  pub fn stand_down_if_editing<V>(root: &FocusHandle, window: &Window, cx: &mut Context<V>) -> bool;
  /// Reclaims root focus if the currently focused handle belongs to an unmounted/hidden field.
  pub fn reclaim_if_hidden(root: &FocusHandle, visible_inputs: &[&FocusHandle], window: &mut Window, cx: &mut App);
  ```
- Each app keeps locally: its `actions!(...)`, `bind_keys`, Escape precedence order, pane `Area` enum, and shortcut handlers.
- Blockers: None; optionally adopt `gpui_base::FocusTrapElement` for modal overlays (composer, palette, context menu) to eliminate manual `menu_holds()` checks.
Risk/effort: S — Tiny utility; don't over-abstract app-specific shortcut dispatch.

---

### Text selection over custom-painted text
Verdict: APP-SPECIFIC (do NOT share between Flint and Markify)
Flint: `/Users/devahschaefers/Dev/Flint/crates/flint/src/views/mailview.rs:88-116,396-514,621-682` (Blitz-rendered HTML image overlaid with a `canvas` registering `gpui_kit::base::TextSelectionHandle` + `TextSelectionRegistration` with line rects, async worker hit-testing via `worker.select(doc_id, from, to)` and `worker.select_unit(...)` for double/triple click, painting translucent highlight quads over the image) and `/Users/devahschaefers/Dev/Flint/crates/flint/src/views/thread.rs:690-705` (plain-text bodies using `gpui_kit::base::SelectableText` with `document_order` so cross-message drag selection works seamlessly across plain and HTML messages).
Markify: `/Users/devahschaefers/Dev/Markify/crates/markify/src/views/lyrics_paint.rs:1-652` and `/Users/devahschaefers/Dev/Markify/crates/markify/src/views/lyrics.rs:1249-1360` — Custom-painted animated karaoke lyrics (blur rings, clipped word fill, glow rings, vertical lift). **Has no text selection at all** (clicking a line seeks the player to that line's timestamp; `paint::listen` only handles hover/click-to-seek/wheel).
Differences:
- Only Flint implements text selection, and `gpui-kit` (`gpui_base::SelectableText` + `TextSelectionHandle`/`TextSelectionRegistration`) ALREADY provides the entire cross-element window text-selection protocol!
- Flint's `mailview.rs` selection code is tightly coupled to `flint_html::HtmlWorker` (CSS-pixel coordinate scaling, async worker RPC, Blitz DOM `Edge`/`Unit`).
Extraction: None. Keep `mailview.rs` selection in Flint and `lyrics_paint.rs` in Markify. Future apps needing selectable text should use `gpui_kit::base::SelectableText` / `TextSelectionHandle` directly (and once `AppTheme` syncs `ColorTokens::selection` to `gpui_base::Theme`, apps won't even need to pass `.selection_color(...)` on every paragraph).
Risk/effort: N/A (not extracted).

---

### Window setup, transparent titlebar, drag band & macOS menus
Verdict: SHARED
Flint:
- `/Users/devahschaefers/Dev/Flint/crates/flint/src/main.rs:51-86` — `gpui_kit::application().with_assets(...)`, `gpui_kit::init(cx)`, `menus::install(cx)`, quit-on-last-window-closed (`cx.on_window_closed`), `Bounds::centered(1440×900)`, `min_size(800×600)`, transparent titlebar with `traffic_light_position: Some(point(px(20.), px(18.)))`, `WindowBackgroundAppearance::Opaque`, `open_window`, `cx.activate(true)`.
- `/Users/devahschaefers/Dev/Flint/crates/flint/src/menus.rs:1-33` — Standard macOS app menu (`Settings…`, `Services`, `Hide`, `Hide Others`, `Show All`, `Quit` + `cmd-q`/`cmd-h`/`alt-cmd-h`) and `File > New Message`.
- `/Users/devahschaefers/Dev/Flint/crates/flint/src/views/root.rs:58-70` — `drag-band` (`h(px(DRAG_BAND))`, `on_mouse_down`: double-click → `window.titlebar_double_click()`, single → `window.start_window_move()`).
- No window size/position persistence.
Markify:
- `/Users/devahschaefers/Dev/Markify/crates/markify/src/main.rs:35-74` — Near-identical startup sequence: `gpui_kit::init(cx)`, `on_window_closed` quit, `Bounds::centered(dev::window_size())` (default `1440×900`), `min_size(900×600)`, identical `TitlebarOptions` (`appears_transparent: true`, `traffic_light_position: Some(point(px(20.), px(18.)))`), `WindowBackgroundAppearance::Opaque`, `kind: PopUp` when `shot_requested()`, `open_window`, `cx.activate(true)`.
- `/Users/devahschaefers/Dev/Markify/crates/markify/src/views/root.rs:164-179` — **Identical** `drag-band` (absolute-positioned overlay so page washes and back/forward buttons sit under/over it).
- **Missing macOS menus**: Markify never calls `cx.set_menus(...)` and has NO `Quit` (`⌘Q`), `Hide` (`⌘H`), or `Hide Others` (`⌥⌘H`) bindings!
- No window size/position persistence.
Differences:
- Flint places `drag-band` in flex flow (`flex_shrink_0`, `root.rs:62`); Markify places it `absolute().top_0().left_0().right_0()` (`root.rs:167-170`) so top washes extend behind traffic lights and nav buttons float above it.
- Markify sets `WindowKind::PopUp` in screenshot mode so tiling WMs don't resize captures; Flint does not.
- Markify is missing `menus.rs` altogether.
Extraction:
- Proposed crate/module: `ui-kit::window` and `ui-kit::menus`.
- Shared API:
  ```rust
  pub struct AppWindowConfig {
      pub title: SharedString,
      pub default_size: Size<Pixels>,
      pub min_size: Size<Pixels>,
      pub traffic_light_position: Option<Point<Pixels>>, // default (20, 18)
      pub floating_for_capture: bool,
  }
  pub fn window_options(cfg: AppWindowConfig, cx: &mut App) -> WindowOptions;
  pub fn quit_on_last_window_closed(cx: &mut App);
  pub fn drag_band(height: f32) -> Stateful<Div>; // handles single drag + double-click titlebar zoom
  pub fn install_standard_menus(app_name: &str, app_extras: Vec<MenuItem>, extra_menus: Vec<Menu>, cx: &mut App);
  ```
- Future addition in the same module: opt-in window bounds persistence (neither app has it yet, both would benefit).
- Blockers: None.
Risk/effort: S — Fixes Markify's missing macOS app menu / `⌘Q` immediately.

---

### Animation, motion & fade pumping
Verdict: SIMILAR-BUT-DIFFERENT (use `gpui_base::motion` / `gpui_component::MotionTokens` + small shared crossfade/fade-pump helper; keep custom shader/karaoke loops app-specific)
Flint: None — Flint has zero `with_animation` or `request_animation_frame` calls (`ISSUES.md:114-115` notes static ring spinner and no enter/fade transitions).
Markify:
- `/Users/devahschaefers/Dev/Markify/crates/markify/src/wash.rs:1-99` — Generic `Wash` crossfade state machine (`CROSSFADE = 400ms`, cubic smoothstep, returns `Vec<(Tint, f32)>` layers and `moving() -> bool`).
- `/Users/devahschaefers/Dev/Markify/crates/markify/src/app.rs:1049-1069` — `pump_fades`: coalesced 16ms `cx.spawn` loop calling `cx.notify()` while `art.fading() || wash.moving() || bar_wash.moving()`. (Also a separate 16ms `cx.spawn` loop in `interact.rs:363-380` for `flash_queue`!)
- `/Users/devahschaefers/Dev/Markify/crates/markify/src/art.rs:27,68,89-90` — `160ms` linear fade-in when async cover art arrives.
- GPUI `with_animation` used in 3 places: toast slide-in (`views/overlays.rs:120-122`), skeleton breathing (`views/states.rs:42-44`), level bars (`hearth/src/music.rs:120-127`).
- Direct `window.request_animation_frame()` in `LyricsView` (`views/lyrics.rs:1329`, `lyrics_paint.rs:217`) and `NowPlaying` (`views/now_playing.rs:725`).
Differences:
- **Redundant 16ms timer loops vs `gpui_base::motion` / `request_animation_frame`**: Markify's `pump_fades` and `flash_queue` run fixed 16ms background timers (`Duration::from_millis(16)` — 62.5 Hz, unsynchronized with 120 Hz ProMotion displays!) and call `cx.notify()` on the root view, whereas `gpui_base::motion` (`gpui-base-0.9.0/src/lib.rs:135-142`) already provides `Transition`, `Spring`, `Presence`, `Keyframes`, and `apply_system_reduce_motion` synchronized to GPUI's display frame clock!
- `wash.rs` is actually a generic `Crossfade<T: PartialEq + Copy>` state machine (only coupled to `Tint` by field type).
Extraction:
- Proposed crate/module: `ui-kit::motion` — re-export `gpui_base::motion::*` + `gpui_component::MotionTokens`, plus a tiny `Crossfade<T>` (generalized from `wash.rs`) if still needed alongside `gpui_base::Transition`. Prefer `gpui::AnimationExt::with_animation` or `gpui_base::motion` over manual 16ms `cx.spawn` loops.
- Each app keeps locally: `LyricsView` karaoke frame scheduler, `NowPlaying` ambient idle/drift loop, `level_bars` animation.
- Blockers: `docs/performance.md:124-127` notes that animating inside the single root view redraws the entire window; isolating animated widgets (`Caret`, `LevelBars`, `Breathing`) as small `Entity` views or `with_animation` scopes helps, though GPUI still repaints the window on frame ticks.
Risk/effort: S — Mostly wiring `gpui_base::motion` + `MotionTokens` into `AppTheme` and avoiding more manual 16ms timer loops.

---

### Hover tracking & layout bounds probes
Verdict: SHARED (for `bounds_probe` and `group_hover` conventions)
Flint: `/Users/devahschaefers/Dev/Flint/crates/flint/src/views/list.rs:17-36,544,618-624,703` — Tracks `hovered_row: Option<(&'static str, usize)>` in `FlintApp` and triggers `cx.notify()` on every row enter/leave so it can swap the date column for action buttons (plus `done_preview` for section-check hover and `hover_thread` 65ms prefetch warm-up in `views/mailview.rs:306-328`).
Markify:
- Uses CSS-style GPUI `.group(ROW_GROUP)` + `.invisible().group_hover(ROW_GROUP, |s| s.visible())` (`hearth/src/music.rs:261,285`) so hovering rows triggers **zero** `cx.notify()` redraws and zero layout shifts (the trailing column reserves fixed width `TRAIL_W`).
- `/Users/devahschaefers/Dev/Markify/crates/markify/src/views/root.rs:1659-1662` — `bounds_probe(Rc<Cell<Bounds<Pixels>>>)`: zero-size absolute `canvas` that records layout bounds after layout. Used in 5 places (`progress_bounds`, `volume_bounds`, `key_anchor` for keyboard-opened context menus on rows/cards/recents, and layout tests).
Differences:
- Flint's `hovered_row` pattern forces a full-window re-render on every mouse move between rows (even when no prefetch is needed), whereas Markify's `group_hover` avoids entity mutations altogether. (Flint still needs `on_hover` for `hover_thread` 65ms pre-warming and `done_preview` across sibling rows.)
- `bounds_probe` doesn't exist in Flint (Flint computes slider/resize heights from `window.viewport_size()` and mouse delta).
Extraction:
- Proposed crate/module: `ui-kit::geometry::bounds_probe` (literally 3 lines, high leverage for sliders, keyboard-anchored menus, and popovers).
- Shared API:
  ```rust
  pub fn bounds_probe(cell: Rc<Cell<Bounds<Pixels>>>) -> impl IntoElement;
  ```
- Blockers: None.
Risk/effort: S — 3 lines, immediately reusable.

---

### Root view architecture & navigation / routing
Verdict: SIMILAR-BUT-DIFFERENT (navigation history stack is SHARED; monolithic root-entity view structure is an architectural pattern, not a library primitive)
Flint:
- Single `Render` entity `FlintApp` (`views/root.rs:12`) owning all state (`Screen` enum, `PageState` enum, `SearchState`, `ComposerState`, `Toast`, `ContextMenu`, `Popover`).
- Navigation (`/Users/devahschaefers/Dev/Flint/crates/flint/src/app.rs:695-783`): 1-deep `prev_view: Option<Screen>` (no forward stack), plus `saved_list: Option<(Screen, ListPage, ScrollHandle)>` so returning from a thread/Settings restores the previous list and scroll offset without reloading.
Markify:
- Primarily single `Render` entity `MarkifyApp` (`views/root.rs:28`), with 1 real sub-entity (`LyricsView`, `views/lyrics.rs:1249`), tiny helper entities (`Caret`, `Tip`, `DragPreview`), and 1 GPUI `Global` (`NpState` for Now Playing, `views/now_playing.rs:21-23`).
- Navigation (`/Users/devahschaefers/Dev/Markify/crates/markify/src/app.rs:734-765`): classic browser-style `history: Vec<Route>` (capped at 100) + `forward: Vec<Route>` (`navigate`, `go_back`, `go_forward`) + `visited` MRU list (capped at 8 for ⌘K Recent). Does NOT preserve scroll offsets across back/forward (`open_route` always resets `scroll` to 0 at `app.rs:772`).
Differences:
- **gpui-kit note**: `gpui_base::NavStack` / `NavStackState` (`gpui-base-0.9.0/src/lib.rs:143`) exists for push/pop mobile-style animated navigation stacks, which is heavier than the desktop route history both apps use.
- **Routing history**: Markify's `history`/`forward` stack (plus optional scroll-offset restoration like Flint's `saved_list`) is a tiny, clean generic `NavHistory<R>` data structure (50 lines, zero GPUI deps).
- **Root view structure**: Both apps converged on "one root app entity + `impl MyApp` split across `views/*.rs`" because GPUI cross-pane state (playing track, outbox, active account, keyboard focus) is far simpler without multi-entity subscription spaghetti. Splitting out high-frequency animated sub-views (like `LyricsView`) into child `Entity`s is a design guideline, not a shared library trait.
Extraction:
- Proposed crate/module: `ui-kit::nav::NavHistory<R>` (pure data structure, optional per-route scroll offset memory).
- Shared API:
  ```rust
  pub struct NavHistory<R: PartialEq + Clone> { current: R, back: Vec<R>, forward: Vec<R>, cap: usize }
  impl<R: PartialEq + Clone> NavHistory<R> {
      pub fn new(initial: R) -> Self;
      pub fn current(&self) -> &R;
      pub fn push(&mut self, route: R) -> bool;
      pub fn go_back(&mut self) -> Option<&R>;
      pub fn go_forward(&mut self) -> Option<&R>;
      pub fn can_go_back(&self) -> bool;
      pub fn can_go_forward(&self) -> bool;
  }
  ```
- Each app keeps locally: `Screen`/`Route` enums, async page loading (`open_route` / `enter`), and root `Render` layout.
- Blockers: None.
Risk/effort: S — Tiny pure-Rust struct; Flint can adopt it when it wants real Back/Forward history (`⌘[`/`⌘]`).

---

### Dev / screenshot automation & frame-stats harness
Verdict: SHARED (UI testing/debug infrastructure present in both apps)
Flint: `/Users/devahschaefers/Dev/Flint/crates/flint/src/dev.rs:1-131` — `FLINT_OPEN` single-screen launcher (`keys:...` keystroke injector via `Keystroke::parse` + `window.dispatch_keystroke`) and `FLINT_SHOT` / `FLINT_SHOT_DELAY_MS` (`window.render_to_image()` → PNG → `cx.quit()`, gated on `screenshots` feature).
Markify: `/Users/devahschaefers/Dev/Markify/crates/markify/src/dev.rs:1-443` and `/Users/devahschaefers/Dev/Markify/crates/markify/src/frame_stats.rs` — Evolved version of Flint's `dev.rs`: comma-separated step runner (`MARKIFY_OPEN`), `MARKIFY_SIZE=WxH`, `MARKIFY_SHOT`, `still_caret()`, `mouse:XxY` / `click:XxY` / `keys:...` dispatchers, `scrollbench` + `MARKIFY_FRAME_STATS=1` (`frame_stats::render_started()` + `frame_stats::probe()`).
Differences:
- Markify copied Flint's concept and added step scripting, `window_size()` env parsing, `still_caret()`/`show_in_inactive_windows()`, pointer/click injection, and main-thread CPU frame profiling (`frame_stats.rs` — zero cost when env var unset).
Extraction:
- Proposed crate/module: `ui-kit::dev` (behind a `dev-tools` / `screenshots` feature): `env_window_size(prefix)`, `dispatch_keys(str, window, cx)`, `capture_and_quit(path, delay, window, cx)`, `frame_stats` probe + logger.
- Each app keeps locally: its own step vocabulary (`thread:0`, `album:0`, etc.).
- Blockers: None.
Risk/effort: S — Clean utility; gives Flint frame-time profiling (`frame_stats.rs`) and `SIZE` env override for free.

---

### Domain-specific UI modules (music & mail)
Verdict: APP-SPECIFIC
Flint:
- `/Users/devahschaefers/Dev/Flint/crates/flint/src/views/editor.rs:1-271` (Markdown formatting toolbar & `/` insert menu over `TextareaState`)
- `/Users/devahschaefers/Dev/Flint/crates/flint/src/views/compose.rs:1-405` (full-screen composer, From switcher, recipient chips)
- `/Users/devahschaefers/Dev/Flint/crates/flint/src/views/thread.rs:1-757` (message timeline, expandable headers, docked/resizable reply card, attachment chips)
- `/Users/devahschaefers/Dev/Flint/crates/flint/src/views/mailview.rs:1-690` (Blitz HTML rendering, adaptive dark/paper ground, hover pre-warming, link URL preview)
Markify:
- `/Users/devahschaefers/Dev/Markify/crates/hearth/src/art.rs:1-343` (`dominant_color`, `art_tint`, WCAG contrast fitting, `Cover` state, `artwork`, `artist_picture` — note `mix`/`luminance`/`contrast`/`rgb_to_hsl`/`hsl_to_rgb` color math could move to `ui-kit::color`, while `art_tint`/`artwork` stay music/media-specific)
- `/Users/devahschaefers/Dev/Markify/crates/hearth/src/music.rs:19-307,360-385,457-489,579-633` (`TrackRow`, `level_bars`, `explicit_mark`, `cover_card`, `play_button`, `inert_play_button`, `sidebar_playlist`, `fmt_duration`, `fmt_total`)
- `/Users/devahschaefers/Dev/Markify/crates/markify/src/views/lyrics*.rs` & `now_playing*.rs` (karaoke renderer, ambient backdrop shaders)
Differences: Purely domain-specific (mail vs music). Notably, `hearth` currently bundles `art.rs` and `music.rs` inside the "shared" kit crate (`hearth/src/lib.rs:5-8`), which violates the multi-app goal — those should move back into Markify (or a `markify-ui` crate), leaving only truly generic color math (`contrast`, `luminance`, `mix`, HSL conversion) and generic widgets in the shared UI crate.
Extraction: Move `hearth/src/music.rs` (music-only parts) and `hearth/src/art.rs` (cover art/wash parts) into Markify; extract `ui-kit::color` (WCAG contrast/luminance/mix/HSL helpers) if future apps want contrast-safe tinting.
Risk/effort: S — Clean boundary separation.

---

## Closing Summary

### 1. Ranked extraction plan

**Smallest & safest first (quick wins, near-zero blast radius):**
1. `ui-kit::zoom` — Byte-for-byte identical in both repos; add `unzoom()`, cross-platform `bind_keys` (fixing Markify's missing `cmd-shift-=` and Windows keys).
2. `ui-kit::assets` (`LayeredAssets`) — Identical 30-line `AssetSource` wrapper in both apps; fixes Flint's orphaned `check.svg` bug.
3. `ui-kit::window` & `ui-kit::menus` (`window_options`, `drag_band`, `install_standard_menus`) — Fixes Markify's missing macOS menu bar & `⌘Q`.
4. `ui-kit::selection` (`Selection`, `position_of`, `nearest`) — Pure Rust with full unit tests, zero GPUI coupling.
5. `ui-kit::geometry::bounds_probe` + `ui-kit::keys` focus helpers (`child_has_focus`, `reclaim_if_hidden`) + `ui-kit::nav::NavHistory<R>` + `ui-kit::fuzzy`.
6. `ui-kit::link` (`LinkText`) & `ui-kit::input::caret` (`Caret`) — Already isolated in `hearth` with unit tests.

**Highest value (biggest architectural leverage for Flint, Markify, and future apps):**
1. **`ui-kit::theme` (`AppTheme` `Global` + `gpui_component::Theme` / `gpui_base::Theme` sync)** — Unlocks the owner's core requirement ("install once at startup, each app looks completely different, no Flint/Markify colors baked in") AND fixes `gpui-kit` being stuck in default Light mode in both apps.
2. **`ui-kit::widgets` (migrated from `theme::*` free functions to `RenderOnce` + `Styled` primitives)** — Unifies `flint/views/widgets.rs`, `hearth/widgets.rs`, and the general widgets trapped inside `hearth/music.rs`, with per-instance and downstream wrapper overrides.
3. **`ui-kit::list::window` (generalized spacer-windowing over `ScrollHandle`)** — Solves Flint's unvirtualized list (`TODO.md §4`) with section support, unifies Markify's `RowWindow` + `sidebar_rows`, and unblocks Markify's unwindowed Library grid (`docs/performance.md:118`).
4. **`ui-kit::menu` & `ui-kit::toast`** — Eliminates duplicated backdrop/anchored-popover/toast plumbing and immediately brings Markify's keyboard-navigable menus and animated toasts to Flint.
5. **`ui-kit::states` (`StateMessage`, `ghost`, `breathing`) & `ui-kit::palette` (`PaletteShell`)** — Gives every app a consistent empty/loading/error and ⌘K shell without dictating visuals.

### 2. Things that look alike but should NOT be shared

- **Text selection over custom-painted surfaces**: Flint's `mailview.rs` selects Blitz DOM text via `gpui_base::TextSelectionHandle` + async worker RPC; Markify's `lyrics_paint.rs` paints animated karaoke lyrics with click-to-seek and no text selection. Even if lyrics ever added copy, `gpui_base::SelectableText` / `TextSelectionHandle` is already the shared primitive.
- **Root `FlintApp` / `MarkifyApp` state & keyboard maps**: Both use single-entity root views with `KEY_CONTEXT`, `Escape` layers, and pane routing, but their shortcut semantics, Escape precedence (composer/reply vs lyrics/filter/queue), and multi-verb actions (`Placement::Now/Next/Last` vs `ThreadAction`) are deeply domain-specific. Sharing a framework here would create indirection without saving code.
- **List row components (`thread_row` vs `track_row`)**: Visually siblings (avatar/art on left, two columns of text, hover verbs on right), but Flint swaps date→text verbs in the right column and unread dot→Done check in the left gutter with bulk-clear preview lines, while Markify has playing-state level bars, play-on-hover lead overlay, explicit mark, `LinkText` artist/album links, and multi-select joined blocks + drag payloads. Share the *pieces* (`row_icon_button`, `Selection::joined`, `LinkText`, `ListWindowState`), not a mega `GenericRow` component.
- **`hearth/src/music.rs` & `hearth/src/art.rs`**: Currently sit in `hearth`, making it look shared, but album-art tinting washes, `TrackRow`, `level_bars`, `cover_card`, `play_button`, and `sidebar_playlist` are Spotify/media-player UI, not universal desktop primitives.
- **Flint's Markdown composer (`views/editor.rs`) & HTML mail pipeline (`views/mailview.rs`)**: Mail-specific; Markify has no rich text editing or HTML rendering.
- **Markify's `LyricsView` & `NowPlaying` backdrop renderers**: Audio-clock-driven 60/120fps visualizers and blur-ring painters; completely app-specific.

### 3. Surprising findings (bugs, drift, dead code, duplicated constants)

- **Neither app configures `gpui-kit`'s theme**: Both call `gpui_kit::init(cx)` which installs `ThemeMode::Light`, and never call `gpui_component::Theme::update` or set `gpui_base::Theme::tokens`. As a result:
  - Flint's `Input` fields have an almost-invisible dark-grey 1px caret on `#151515` ground.
  - Markify built 227 lines of `hearth::Caret` partly to work around `gpui-base`'s light-mode foreground caret.
  - Flint had to manually override `TextViewStyle` (`views/thread.rs:708`) and `SelectableText::selection_color` (`views/thread.rs:701`).
  - On Linux, any `gpui-component` widget falls back to Ubuntu font instead of the app font (`docs/rendering.md:55`).
- **Markify has no macOS menu bar (`cx.set_menus`) and no `⌘Q` binding**: Flint explicitly has `menus.rs` with the comment `"Without it a bundled Flint has no ⌘Q"`, but Markify never copied it.
- **Zoom math bug in Markify's ⌘K palette** (`crates/markify/src/views/palette.rs:722`): `.max_h(self.viewport.height / hearth::zoom::zoom() - px(220.))` mixes unzoomed `viewport.height` (divided by `zoom`!) with zoomed `px(220.)` (`220 * zoom`). At 200% zoom on a 900pt window, `max_h` shrinks to `450 - 440 = 10px`, collapsing the palette results list!
- **Orphaned icon in Flint**: `crates/flint/assets/icons/check.svg` (custom 2.6px stroke) is on disk but missing from `OWN` in `crates/flint/src/assets.rs:10-15`. `views/list.rs:844` silently renders `gpui-kit-assets`'s Lucide `check.svg` instead.
- **Unclamped popover max height in Markify**: Flint's `popover_max_height()` (`views/list.rs:40`) clamps `(viewport.height - px(24.)).max(px(1.))`; Markify's `views/overlays.rs:139` omits `.max(px(1.))`.
- **Zoom drift despite identical `zoom.rs`**: Flint binds `cmd-shift-=` + Windows `ctrl-*` and persists zoom to SQLite (`app.rs:66-76,1359-1368`); Markify omitted `cmd-shift-=`, omitted Windows keys, and never persists zoom.
- **Dead tokens & dead widgets copied into `hearth`**:
  - `LINE: u32 = 0x262626` is unused in **both** Flint and Markify.
  - `PILL_HOVER`, `STRIP_BUTTON`, `ROW_AVATAR`, `ROW_HEIGHT`, `DANGER`, `WARN` in `hearth/src/theme.rs` and `avatar`, `row_action`, `dot`, `toggle`, `quiet_button`, `spinner` in `hearth/src/widgets.rs` are unused in Markify (suppressed via `#![allow(dead_code)]`).
- **Two manual 16ms timer animation loops in Markify**: `pump_fades` (`app.rs:1049`) and `flash_queue` (`interact.rs:363`) poll on 16ms timers instead of using `window.request_animation_frame()` or `gpui_base::motion`, running unsynchronized with 120Hz displays and triggering full-window redraws.
- **Keyboard focus footgun fixed in one app, latent in the other**: Markify added `drop_hidden_focus()` (`keys.rs:294`) because unmounted GPUI `InputState`s retain focus and eat bare-key shortcuts; Flint does not have this guard and relies on manually refocusing root in each close path. Conversely, Flint's `editing()` (`window.focused(cx) != Some(self.focus)`) is much less brittle than Markify's hardcoded 4-field `typing()` check (`keys.rs:284-289`).
- **Context-menu keyboard navigation & hover drift**: Markify upgraded `ContextMenu` with arrow/j/k stepping, `Choice` checkmarks, shortcut hints, and unified hover (`menu_hovered`), while Flint's copy remained mouse-only. Meanwhile, Markify's `Palette` lost Flint's `scroll_to_item` and hover-sync from `views/search.rs`.
