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
  - Flint and Markify install with projection off at first, so nothing changes; turning it on
    is its own visible step for the owner to see.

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
    pub rest: Paint, pub hover: Paint, pub active: Paint, pub disabled: Disabled,
    pub shadow: Slot<ShadowSpec>,
}
impl ButtonLook { pub const INHERIT: ButtonLook; pub const TOKEN: ButtonLook; pub fn or_token(&self, &ButtonLook) -> ButtonLook; }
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
- `Styled` sets the resting look; `.hover` / `.active` / ... set states. Wrappers can't beat
  call sites, because there is only one channel.
- An SVG glyph inside a component gets its colour from `Paint::icon` through
  `group`/`group_hover`. A disabled button's glyph takes `Disabled::Paint`'s `icon` over
  rest's (with `Disabled::Opacity`, rest's at that opacity) and gets no hover.
- App wrappers keep their old names and signatures and return the concrete kiln type, so
  `.ml()`, `.tooltip()`, `.when()` and `.child()` at call sites keep compiling:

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
- Caveat (Opus): a `RenderOnce` wraps its children in an id scope named after its type, so
  global element ids inside change. Markify's dev steps click by coordinates, so this
  doesn't affect pixels or tooling. Re-check before moving anything that hosts scroll
  state, such as the bounded popover panel.

## 5. Migration (pixels unchanged)
1. Done in extract-1: `kiln_ui::zoom` owns the one zoom atomic, and both apps re-export it.
2. kiln-ui `theme` module with tokens, looks, `install` and `ThemeExt`, and the neutral
   default. Each app adds `fn kiln_theme() -> Theme`, mapping its consts plus a look per
   widget family that reproduces today's values exactly, and calls `install` (projection
   off). No pixel change.
3. Move one widget family per step, behind app wrappers with unchanged signatures: buttons
   (primary, quiet, pill, outline, text_action, row_action), then popover parts, then toggle and
   key hint, then tooltip and icon button. Each step is checked by the baseline render diff
   plus clippy and tests in all three workspaces. Hover states are checked with dev `mouse:`
   steps (Markify) where possible.
4. gpui-kit projection is turned on in its own step, as an intended, visible change.
5. App view code (`c(CONST)` at about 470 sites) stays as it is. It belongs to the apps, and
   moving it onto tokens is only needed for live theme switching.

## 6. Build and test notes
- kiln-ui depends on `gpui-kit` only. Its tests need GPUI's `TestAppContext`, which comes
  from a dev-dependency on `gpui-pre = "=0.3.11"` with `test-support`: gpui-kit's own
  `test-support` pulls in gpui-fast, which pins an older taffy that doesn't build with this
  tree. Flint's screenshots feature takes the same route. Keep the version in step with the
  `gpui-pre` gpui-kit resolves to.
