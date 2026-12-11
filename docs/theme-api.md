# kiln-ui theme and component override API (draft 2: decided)

Draft 1 was reviewed by Opus and Neon in parallel (docs/audit/opus-api-review.md,
docs/audit/comparison.md). Both found the same core flaws. This version fixes all of them.

## Requirements (owner)
- Shared UI is primitives with good defaults, not a shared look.
- Each app installs its theme once at startup: colours, type scale, radii, spacing, motion,
  density.
- Every component reads those defaults and can be overridden per instance and per wrapper
  component downstream.
- Apps can look completely different. No app's values live in the library; its default is a
  neutral placeholder.
- Kiln migration rule: moving a widget into kiln-ui must not change a pixel.

## 1. Tokens: semantic roles only

```rust
#[derive(Clone, Copy, Debug)]
pub struct Palette {               // what library components read; nothing more
    pub surface: Hsla, pub raised: Hsla, pub overlay: Hsla,          // page ground, panel, popover
    pub fg: Hsla, pub fg_muted: Hsla, pub fg_subtle: Hsla, pub fg_disabled: Hsla,
    pub border: Hsla, pub border_strong: Hsla,
    pub fill_hover: Hsla, pub fill_pressed: Hsla, pub fill_selected: Hsla, pub control_off: Hsla,
    pub accent: Hsla, pub accent_hover: Hsla, pub accent_soft: Hsla, pub on_accent: Hsla,
    pub danger: Hsla, pub on_danger: Hsla, pub warn: Hsla, pub success: Hsla,
    pub focus_ring: Hsla, pub selection: Hsla, pub caret: Hsla, pub scrim: Hsla,
}
pub struct Theme {
    pub appearance: Appearance, pub palette: Palette, pub fonts: Fonts /* ui, mono */,
    pub text: TypeScale /* caption, small, body, ui, title, page: size+line height (f32) */,
    pub radii: Radii, pub space: Spacing, pub density: Density /* Compact|Regular|Comfortable */,
    pub motion: Motion, pub elevation: Elevation /* ShadowSpec in unzoomed f32 */,
    looks: LookMap,                  // per-component looks, keyed by type (below)
}
```

- Each app keeps its own ramps (Flint's 15 grounds and 10 text greys) as app consts and
  maps them onto these roles. A role that isn't enough for an app's component is a look field,
  not a new palette entry.
- All sizes are unzoomed `f32` points. Components convert with `kiln_ui::px` when they render,
  so zoom (one atomic, owned by `kiln_ui::zoom`) applies everywhere, shadows included.
- Density is a discrete enum. Each look has a height table per density, so heights stay
  whole points. Text is never scaled by density.

## 2. Install once; read through `cx`

```rust
pub fn install(theme: Theme, cx: &mut App);                     // dark-only or light-only apps
pub fn install_adaptive(light: Theme, dark: Theme, cx: &mut App); // later; follows window appearance
pub fn update_theme(cx: &mut App, f: impl FnOnce(&mut Theme));   // re-projects, refreshes windows
pub trait ThemeExt { fn kiln_theme(&self) -> Arc<Theme>; }       // Arc: no borrow held on cx
```

- The Global is a private newtype `InstalledTheme(Arc<Theme>)`, so every write goes through
  `install` / `update_theme`.
- There is no thread-local snapshot. Every themed thing is a component that reads the theme
  from `cx` when it renders. App wrappers still take no `cx`, because they only build the
  component.
- Reading the theme before `install` panics in debug builds and uses the neutral default in
  release.
- **gpui-kit projection** is a separate, opt-in step (`ProjectGpuiKit::Yes`), because it changes
  pixels (caret, placeholder, input selection):
  - It goes through `gpui_component::Theme` only. First `Theme::change(mode)`, then a second
    `Theme::update` for colours, fonts and `cursor_blink`. `font_size` stays 16 (RootPlugin
    calls `set_rem_size` from it).
  - It never writes `gpui_base::Theme` directly, because `sync_base` overwrites it.
  - Input caret and selection follow `colors.foreground` and `accent` at 0.4, or are set per
    input through `InputEditorStyle`.
  - Flint and Markify installed with projection off at first, so nothing changed; turning it
    on was its own visible step for the owner to see (docs/projection.md). Both now install
    with `ProjectGpuiKit::Yes`.

## 3. Looks: per-component defaults, resolved against tokens

```rust
pub enum Slot<T> { Token, Inherit, Set(T) }   // Token: derive from theme tokens; Inherit: don't set (keeps parent's); Set: pinned
pub struct Paint { pub bg: Slot<Hsla>, pub fg: Slot<Hsla>, pub border: Slot<Hsla>, pub icon: Slot<Hsla> }
pub enum Disabled { Opacity(f32), Paint(Paint) }
pub struct ButtonLook {
    pub height: Slot<DensityTable>, pub width: Slot<f32> /* a square glyph button */, pub min_w: Slot<f32>,
    pub pad_x: Slot<f32>, pub my: Slot<f32>, pub radius: Slot<f32>, pub text: Slot<f32>, pub weight: Slot<FontWeight>,
    pub border_w: Slot<f32>,      // a hairline: device pixels, not zoomed (like GPUI's border_1)
    pub icon_size: Slot<f32>,     // the glyph added with Button::icon
    pub no_shrink: Slot<bool>,    // Set(true): flex_none
    pub center: Slot<bool>,       // Set(true): justify_center
    pub nowrap: Slot<bool>,       // Set(true): whitespace_nowrap
    pub cursor: Slot<CursorStyle>, // Token: the pointing hand (INHERIT keeps it); Inherit: none (no_cursor())
    pub rest: Paint, pub hover: Paint, pub active: Paint, pub disabled: Disabled,
    pub shadow: Slot<ShadowSpec>,
}
impl ButtonLook { pub const INHERIT: ButtonLook /* cursor: Token */; pub const TOKEN: ButtonLook;
                  pub const fn no_cursor(self) -> ButtonLook; pub fn or_token(&self, &ButtonLook) -> ButtonLook; }
pub trait Look: Clone + Send + Sync + 'static { fn from_tokens(t: &Theme) -> Self; }
pub struct ButtonLooks { pub primary: ButtonLook, pub secondary: ButtonLook, pub ghost: ButtonLook, pub outline: ButtonLook, pub danger: ButtonLook }
impl Theme { pub fn set_look<L: Look>(&mut self, l: L); pub fn look<L: Look>(&self) -> Arc<L>; } // fallback: L::from_tokens
```

- Any crate can define a `Look`, including an app's own components such as Markify's track
  row, and they all sit in the one installed theme.
- A third app that only sets tokens gets sensible components, because looks fall back to
  `from_tokens`.
- `Slot::Inherit` keeps pixel identity where today's widget sets no text size or colour and
  inherits from its parent.
- **Token resolution.** A built-in variant resolves its installed look's `Token` fields
  against that variant's own `from_tokens` look (`Primary` against the token primary, and so
  on). `Custom` and `Themed` looks have no variant of their own, so their `Token` fields
  resolve against **Secondary's** token look. A `Disabled::Paint` that is all `Token` takes the
  token rule whole (it may be `Disabled::Opacity`); otherwise its `Token` fields resolve
  field by field.
- `ButtonVariant::Themed(fn(&Theme) -> ButtonLook)` exists because app wrappers take no `cx`:
  an app keeps its own widgets' looks in a `Look` of its own (`FlintButtons`,
  `HearthButtons`) and the wrapper names it with a plain fn pointer, read when the button
  renders. `Custom(Arc<ButtonLook>)` is for a look fixed at build time.

## 4. Components: one base channel, state refinements merged

```rust
#[derive(IntoElement)]
pub struct Button { base: Stateful<Div>, label: Option<SharedString>, variant: ButtonVariant,
                    disabled: bool, hover: Option<Box<StyleRefinement>>, active: Option<Box<StyleRefinement>>,
                    focus_visible: Option<Box<StyleRefinement>>, disabled_style: Option<Box<StyleRefinement>> }
pub enum ButtonVariant { Primary, Secondary, Ghost, Outline, Danger,
                        Custom(Arc<ButtonLook>),         // a look of its own, fixed when the button is built
                        Themed(fn(&Theme) -> ButtonLook) } // a look read from the installed theme at render

// Forwarded to the inner Stateful<Div>, so everything chains as it does today:
impl Styled for Button { .. }  impl InteractiveElement for Button { .. }
impl StatefulInteractiveElement for Button {}  impl ParentElement for Button { .. }   // + FluentBuilder (free)
impl Button {   // inherent methods shadow the trait ones: they merge, never assert
    pub fn new(id, label) -> Self; pub fn bare(id) -> Self;   // bare: no label (a glyph or children)
    pub fn variant(self, ButtonVariant) -> Self; pub fn disabled(self, bool) -> Self;
    pub fn icon(self, path) -> Self;          // SVG glyph before the label, coloured by Paint::icon
    pub fn icon_color(self, color) -> Self;   // the glyph's resting colour, over the look's
    pub fn icon_size(self, points) -> Self;   // the glyph's size, over the look's (Button::bare + icon is the icon button)
    pub fn group(self, name) -> Self;         // default "kiln-button" when there is a glyph
    pub fn on_click(self, f) -> Self;         // inherent, not the trait's: dropped when disabled; several run in order
    pub fn hover(self, f: impl FnOnce(StyleRefinement) -> StyleRefinement) -> Self;
    pub fn active(..) -> Self; pub fn focus_visible(..) -> Self; pub fn disabled_style(..) -> Self;
}
```

- Render order for every state: look defaults (resolved from tokens and zoomed), then
  overrides in call order (the wrapper's, then the call site's). Each state is set once with
  `.hover(|_| merged)`.
- Disabled buttons still get `.hover(|s| s)`, to dodge gpui-component's stale-hover quirk,
  plus no cursor and no click.
- An enabled button whose hover changes nothing (the look's `hover` all `Inherit`, no
  `.hover` from wrapper or call site) gets no hover style at all, as a plain div has; with
  `cursor: Inherit` too, it is a control with nothing to act on that still takes its
  click (Markify's `inert_button`). Unlike `.disabled(true)`, its `on_click` runs.
- `cursor` is a look field like any other, but `ButtonLook::INHERIT` leaves it at `Token`,
  so an app look built from `..ButtonLook::INHERIT` keeps the pointer without saying so.
  Dropping it is explicit: `look.no_cursor()` (`cursor: Inherit`, which sets no cursor at
  all, so whatever is under the button shows). Markify's inert transport looks are the
  only ones that do. Both apps' theme tests check that every look has the pointer, except
  the inert ones, which must not.
- `Styled` sets the resting look; `.hover` / `.active` / ... set states. Wrappers can't beat
  call sites, because there is only one channel.
- An SVG glyph inside a component gets its colour from `Paint::icon` through
  `group`/`group_hover`. A disabled button's glyph takes `Disabled::Paint`'s `icon` over
  rest's (with `Disabled::Opacity`, rest's at that opacity) and gets no hover.
- **Glyph colour precedence** (`Button::glyph_color`), highest first:
  1. disabled, with a `Disabled::Paint` whose `icon` is `Set`: that icon. It beats the call
     site's `icon_color` too, so a dimmed glyph can't be re-lit by the caller;
  2. the call site's `icon_color`;
  3. the resting look's `rest.icon`.
  Hover (`hover.icon`, through the group) applies only to an enabled button.
- App wrappers keep their old names and parameters and now return the concrete kiln type
  instead of `Div`/`Stateful<Div>`, so `.ml()`, `.tooltip()`, `.when()` and `.child()` at
  call sites keep compiling. App-internal helpers that took the old type as an argument
  take `impl IntoElement` instead (Markify's `with_key`/`glyph_with_key` in
  `views/overlays.rs`); that is the only signature change.

```rust
pub fn pill_button(id: impl Into<ElementId>, label: impl Into<SharedString>, primary: bool, on: OnClick) -> kiln_ui::Button {
    kiln_ui::Button::new(id, label).variant(ButtonVariant::Ghost).on_click(on)
        .when(primary, |b| b.text_color(c(ACCENT)).font_weight(FontWeight::SEMIBOLD))
}
```

Three override levels: `install` (the app's theme and looks), wrapper functions, and instance
chaining.

- Layout-only helpers (`spacer`, `top_row`, `trailing_actions`) stay plain `Div` functions in
  the apps.
- Themed presets that return a `Div` today (`popover_panel`, `pill`, `section_row`) become
  small components that forward `ParentElement` and `Styled`.
- Element ids (Opus's caveat, closed in verify-3): a `RenderOnce` wraps its children in an
  id scope named after its type, so the global ids inside change, but they are stable
  from frame to frame, so hover, click, tooltip and scroll state stay put. The bounded
  popover panel's scroll id is `popover-panel` inside the `PopoverPanel` scope
  (popover.rs); nothing outside reads it (no `ScrollHandle`, `track_scroll` or
  `scroll_to` on any popover in either app), and dev steps click by coordinates. A
  component that hosts scroll state someone *does* read by id must take a
  `ScrollHandle` instead.

### Other components

Each is a component in the sense above (forwards `Styled`, `ParentElement`, and the
interactive traits where it is interactive) and reads one `Look` from the theme. Every
look has `resolve(theme)`: the installed look with each `Token` taken from `from_tokens`.
`PopoverLook`, `ToggleLook` and `KeyHintLook` also have an `INHERIT` constant to build app
looks from.

```rust
// popover.rs: the floating panel and the parts of a menu
pub struct PopoverLook { pub panel: PanelLook, pub label: PopoverLabelLook, pub item: PopoverItemLook, pub divider: DividerLook }
pub struct PanelLook { pad_y, radius, border_w /* hairline */, text, paint: Paint /* bg, fg (Inherit keeps the parent's), border */, shadow }
pub struct PopoverLabelLook { pad_x, pad_top, pad_bottom, text, weight, fg, uppercase: Slot<bool> }
pub struct PopoverItemLook { gap, pad_x, pad_y, rest: Paint, current: Paint /* laid over rest */, hover: Paint }
pub struct DividerLook { my, thickness /* zoomed */, color }
PopoverPanel::new(width_pt)          // occludes: clicks never reach what's behind
    .bounded(max_h: Pixels)          // max height; scrolls vertically only past it (id "popover-panel")
PopoverLabel::new(label)             // the label first, then any children
PopoverItem::new(id, current: bool)  // + .hover(f) merged over the look's; InteractiveElement + StatefulInteractiveElement
PopoverDivider::new()

// toggle.rs
pub struct ToggleLook { track_w, track_h, knob, inset, on: Slot<Hsla>, off: Slot<Hsla>, knob_color }
Toggle::new(id, on: bool)            // a track with a knob; forwards Styled + the interactive traits
pub struct KeyHintLook { text, fg }
KeyHint::new(text)                   // flex_none + nowrap; the text first, then any children

// tooltip.rs
pub struct TooltipLook { font: Slot<SharedString> /* Token: fonts.ui */, pad_x, pad_y, radius, border_w, text, paint }
tooltip(text) -> impl Fn(&mut Window, &mut App) -> AnyView   // for `.tooltip(..)`
```

- A tooltip is drawn as a view of its own and inherits nothing, so its look sets the font.

Added in extract-4 (each app's look holds the numbers its code had inline):

```rust
// toast.rs: the floating pill a toast, a banner or a selection bar sits in
pub struct ToastLook { gap, radius, border_w, pad_y, pad_l, pad_r, text, paint, shadow /* Token: elevation.toast */ }
Toast::new()                         // Styled + ParentElement + InteractiveElement (.occlude())

// states.rs
pub struct StatesLook { pub ghost: GhostLook, pub message: MessageLook, pub notice: NoticeLook }
pub struct GhostLook { bg, max_radius }          // radius = min(h / 2, max_radius)
pub struct MessageLook { pad_top, badge, badge_bg, glyph, glyph_color, title_gap, title_text, title_weight,
                         title_fg, detail_gap, detail_max_w, detail_text, detail_line, detail_fg, actions_gap }
pub struct NoticeLook { pad_y, text, fg }
Ghost::new(w_pt, h_pt)               // a loading placeholder; `.rounded_full()` at the call site wins
Message::new(icon, title, detail).actions(Option<AnyElement>)   // disc + glyph, title, sentence (if any), actions
Notice::new(text)                    // one quiet centred line

// popover.rs
pub struct ContextMenuLook { width, margin /* from the window's edge */, margin_zooms: Slot<bool>, text, fg /* over the panel's */ }
                                     // margin_zooms: Set(true) zooms the margin (Flint); otherwise
                                     // (Token, Inherit) it is in window points (Markify, since ee8c109)
ContextMenu::new(position: Point<Pixels>, max_h: Pixels)   // a bounded PopoverPanel, anchored, deferred;
                                     // `width: Inherit` sets no width (sized by its entries)
    .priority(n)                     // default CONTEXT_MENU_PRIORITY = 2

// modal.rs
pub struct ModalLook { scrim: Slot<Hsla> /* Token: palette.scrim */, radius, border_w, paint, shadow /* Token: elevation.modal */ }
Scrim::new(id)                       // absolute, inset 0, the scrim colour; takes clicks and children
ModalPanel::new()                    // occludes; size and layout are the call site's

// motion.rs
pub enum Easing { Linear, EaseInOut, EaseOutQuint, BounceInOut }   // GPUI's curves, named
pub struct AppearLook { duration_ms: Slot<u32>, rise, easing: Slot<Easing> }
pub struct BreatheLook { period_ms: Slot<u32>, low, high, easing }
Appear::new(id, element)             // rises `rise` points into place as it fades in, once per id
Breathe::new(id, element)            // in a plain div, opacity low..high, repeating
```

Added in extract-5:

```rust
// shell.rs: the window shell (no app's title, sizes, menus or keys)
WindowSpec::new(title, size, min_size)          // centred, Windowed, Opaque
    .transparent_titlebar(Option<Point<Pixels>>) // the view reaches the top edge; where the traffic lights go
    .kind(WindowKind)                            // Markify's screenshot runs float (PopUp)
    .options(cx) -> WindowOptions;  .open(cx, build)  // gpui_kit::open_window, then cx.activate(true)
quit_when_last_window_closes(cx)
drag_band() -> Stateful<Div>         // id "drag-band": press drags, double-click is the titlebar's; size and place are the app's
pub struct RootLook { bg, fg, font: Slot<SharedString>, text }   // Token: surface, fg, fonts.ui, text.body
root_frame(el, cx) -> el             // relative, size_full, flex column, then RootLook
actions!(kiln_shell, [Quit, Hide, HideOthers, ShowAll])
bind_app_menu_actions(cx)            // the handlers, plus cmd-q, cmd-h, alt-cmd-h
app_menu(name, lead: impl IntoIterator<Item = MenuItem>) -> Menu   // lead, Services, Hide <name>, Hide Others, Show All, Quit <name>
zoom_bindings(in, out, reset) -> [KeyBinding; 5]   // cmd-= cmd-+ cmd-shift-= cmd-- cmd-0 (ctrl- on Windows), no context

// windowing.rs: long lists of equal rows in one ordinary scroll container
row_range(n, h, over, y, view_h, top: Option<f32>, reveal: Option<Reveal>, near: Option<usize>) -> Range<usize>
pub struct Reveal { row, lead, home_below }      // where a revealed row lands
scroll_view(&ScrollHandle, fallback_h) -> (y, view_h)
pub struct RowWindow { rows, row_h, n }          // plan(..), keeps(i, cursor), covers(..), gap(len) -> Pixels, redraw_probe(scroll, first)
RowRuns::new(n, keep) -> runs() [Run::Row(i) | Run::Gap { start, len }], piece_of(row)
rows_height(h, n, zoom, scale) -> f32            // n rows, each rounded to device pixels on its own (plan, covers and gap measure with it)
```

Added in the Markify sync to ee8c109 (docs/sync/markify-ee8c109.md):

```rust
// zoom.rs: the chosen zoom, and pieces drawn at a zoom of their own
chosen() -> f32                      // what ⌘ +/− chose; zoom() is the scope's inside scoped(), else chosen()
scoped(z, || build) -> R             // every px inside comes out at z (a thread-local, while building)
set_window(w, h, scale); window() -> Option<(f32, f32)> /* None before the first */; scale() -> f32
cap(zoom, size, most), capped(size, most)   // a frame piece's zoom, stopped at its share of the window
soft_cap(zoom, size, most), PAST_SHARE      // main content: slows past its share, never stops
toward(zoom, most), fit(room, size)         // a piece that must fit: reaches `most` at 300%
chrome(v) -> Pixels                  // room for the window's own chrome: zooms in, never shrinks below 100%
pub struct BuiltAt                   // here(), render(|| ..): the scope a component was built in
```

- Every `RenderOnce` in kiln-ui (Button, the popover parts, ContextMenu, Toggle, KeyHint,
  Toast, Scrim, ModalPanel, Ghost, Message, Notice, Appear, Breathe) captures `BuiltAt::here()`
  when made and renders inside it: GPUI calls `render` during layout, after the caller's
  `scoped` has ended, so without it a component in a capped piece would size at the chosen
  zoom. Outside any scope nothing changes. Animation and tooltip closures stay unscoped.
- An app's minimum window stays the app's (Markify: `hearth::zoom::MIN_WINDOW`, and
  `hearth::zoom::window()` falls back to it before the first frame).
- kiln-dev: `<P>_ZOOM=<factor>` (`DevConfig::zoom`, `kiln_dev::apply_zoom(&DEV)` before the
  window opens) and the runner's own `zoom:<factor>` step. kiln-dev depends on kiln-ui for this.

- Each app keeps its own menus (Flint's Settings… and File > New Message; Markify has no
  menu bar, markify#3), its actions, its window sizes and its title. Markify binds its own
  four zoom keys (no ⌘⇧=, no Windows Ctrl), so it doesn't take `zoom_bindings`.
- Windowing has no look. How Flint would adopt it is in docs/windowing-flint.md.

- `Elevation` gains `modal` (both apps set their modal's shadow there).
- Where things float stays the apps' layout: the toast's bottom offset and centring row,
  the modal's position and what closes it (each app's scrim keeps its own element tree:
  Flint's is a non-occluding sibling under the sheet, Markify's the occluding parent).
- A context menu's entries (and their handler types) stay the apps'; the component is the
  panel and its placement.
- `Appear` and `Breathe` are `RenderOnce` wrappers, because the look is read at render
  (wrappers have no `cx`); the animation's id sits inside their type's id scope, which is
  stable from frame to frame.
- `from_tokens` for each is a neutral default derived from the tokens (for example the
  switch is as tall as a line of body text). Flint and Markify set every field they
  render, so their pixels don't depend on these defaults. (Parts an app never renders
  keep `from_tokens`: Flint's `StatesLook` ghost and message, Markify's `notice`, and the
  `ButtonLooks` variants no wrapper uses.)

## 5. Migration (pixels unchanged)
1. Done in extract-1: `kiln_ui::zoom` owns the one zoom atomic, and both apps re-export it.
2. kiln-ui `theme` module with tokens, looks, `install` and `ThemeExt`, and the neutral
   default. Each app adds `fn kiln_theme() -> Theme`, mapping its consts plus a look per
   widget family that reproduces today's values exactly, and calls `install` (projection
   off). No pixel change.
3. Move one widget family per step, behind app wrappers with unchanged signatures: buttons
   (primary, quiet, pill, outline, text_action, row_action), then popover parts, then toggle and
   key hint, then tooltip and icon button (extract-1 to 3); then Markify's transport glyphs,
   the toast, the in-between states, the context menu, the modal and the motion helpers
   (extract-4). Each step is checked by the baseline render diff
   plus clippy and tests in all three workspaces. Hover states are checked with dev `mouse:`
   steps (Markify) where possible.
4. gpui-kit projection is turned on in its own step, as an intended, visible change
   (done: docs/projection.md).
5. App view code (`c(CONST)` at about 470 sites) stays as it is. It belongs to the apps, and
   moving it onto tokens is only needed for live theme switching.

## 6. Build and test notes
- kiln-ui depends on `gpui-kit` only. Its tests need GPUI's `TestAppContext`, which comes
  from a dev-dependency on `gpui-pre = "=0.3.11"` with `test-support`: gpui-kit's own
  `test-support` pulls in gpui-fast, which pins an older taffy that doesn't build with this
  tree. Flint's screenshots feature takes the same route. Keep the version in step with the
  `gpui-pre` gpui-kit resolves to.
