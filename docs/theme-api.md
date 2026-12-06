# kiln-ui theme and component override API (draft 1, for review)

## Requirements (owner)
- Shared UI is primitives with good defaults, not a shared look.
- Each app installs its theme and tokens **once** at startup: colours, type scale, radii,
  spacing, motion, density.
- Every component reads those defaults, and can be overridden per instance and per wrapper
  component further downstream.
- Each app must be able to look completely different. No Flint or Markify values in the
  library; the library default is a neutral placeholder.
- Migration constraint (Kiln): moving a widget into kiln-ui must not change a pixel in either
  app. Each app's theme is built from its current consts.

## Starting point (from the audits)
- Flint `theme.rs` and Markify `hearth/theme.rs` hold the same compile-time `pub const u32`
  colours and `f32` metrics, read as `c(CONST)` at about 470 call sites (209 Flint,
  181 markify, 77 hearth).
- Widgets are free functions (`fn primary_button(..) -> Stateful<Div>`) with no `cx`. They
  bake in colours and sizes, and are overridden today only by chaining more style onto the
  returned `Div`.
- `zoom::px` shadows GPUI's `px` and multiplies by a process-global zoom read from an
  atomic, with no `cx`.
- gpui-kit's own theme (`gpui_base::Theme`, `gpui_component::Theme`) is never configured, so
  it stays at the Light defaults: invisible carets, hand-set selection colours, Ubuntu font
  in gpui-component widgets on Linux.
- gpui-component `Theme` has gaps: `spacing_tokens()` always returns the default and
  typography stores only the md size. It can't be the source of truth; we project into it.

## Proposal

### 1. The theme value

```rust
// kiln-ui/src/theme/mod.rs
#[derive(Clone, Debug)]
pub struct Theme {
    pub appearance: Appearance,          // Dark | Light (drives gpui-kit's own theme)
    pub palette: Palette,
    pub fonts: Fonts,                    // ui, mono
    pub text: TypeScale,                 // named sizes: caption, small, body, ui, title, page (+ line heights, weights)
    pub radii: Radii,                    // control, button, popover, modal, pill(full)
    pub space: Spacing,                  // xxs..xxl
    pub motion: Motion,                  // fast/normal/slow durations, easings, respects OS reduced motion
    pub density: Density,                // scale for control heights and paddings (1.0 = regular)
    pub elevation: Elevation,            // popover / modal / pill / card shadows, scrim
    pub components: Components,          // per-component defaults (below)
}

#[derive(Clone, Debug)]
pub struct Palette {
    pub ground: Grounds,     // base, raised, panel, popover, row, hover, hover_strong, selected, off, stack
    pub text: TextRamp,      // primary, strong, body, secondary, muted, dim, quiet, meta, label, hint
    pub line: Lines,         // subtle, strong, edge, rule_hover
    pub accent: Accent,      // base, hover, soft, on_accent
    pub danger: Hsla,
    pub warn: Hsla,
    pub selection: Hsla,
    pub caret: Hsla,
}

impl Default for Theme { /* neutral greys + a neutral blue; deliberately not any app's look */ }
```

Colours are `Hsla` (GPUI's type) so apps can build them from hex, HSL or code. All sizes in
the theme are **unzoomed** logical points (`f32`). Components convert with `kiln_ui::px`, so
zoom keeps working.

### 2. Installing it once

```rust
pub fn install(theme: Theme, cx: &mut App);
```

- Sets `Theme` as a GPUI `Global`.
- Also publishes an `Arc<Theme>` snapshot to a process-wide slot. That way builder functions
  and code without `cx` (today's free-function widgets, like `zoom::px`) can read it with
  `kiln_ui::theme()`. GPUI renders on the main thread only, so a `thread_local!` /
  `RefCell<Arc<Theme>>` is enough.
- Projects into gpui-kit: `gpui_base::Theme { appearance, tokens.colors.{foreground,
  selection, ring, ..}, typography.sans }` and `gpui_component::Theme::update(..)` (mode,
  font_family, colours that matter: input caret/selection, popover, scrollbar). gpui-kit's
  Input, SelectableText, TextView and Scrollbar then match the app without per-call
  overrides.

```rust
pub fn theme() -> Arc<Theme>;                                      // snapshot, no cx
pub trait ThemeExt { fn kiln_theme(&self) -> &Theme; }             // impl for App
pub fn update_theme(cx: &mut App, f: impl FnOnce(&mut Theme));    // later: live switching; refreshes windows
```

App side, once (Flint; Markify the same with its own values):

```rust
// apps/flint/crates/flint/src/theme.rs: the consts stay, values unchanged
pub fn kiln_theme() -> kiln_ui::Theme {
    let mut t = kiln_ui::Theme::dark();
    t.fonts.ui = FONT.into();
    t.palette.ground.base = c(BG).into();
    t.palette.ground.popover = c(POPOVER).into();
    // ... every token from the consts
    t.components.button = ButtonDefaults { height: BUTTON, height_small: BUTTON_SMALL, pad_x: BUTTON_PAD, radius: 8., ..t.components.button };
    t
}
// main.rs
kiln_ui::install(theme::kiln_theme(), cx);
```

### 3. Components: defaults, per-instance overrides, wrappers

Every shared component is a builder struct that implements `IntoElement` (via `RenderOnce`)
and GPUI's `Styled`. Its defaults come from `theme().components.<name>`. Three override
levels:

```rust
// a) defaults: from the installed theme
Button::new("send", "Send").primary().on_click(..)

// b) per instance: typed knobs for the common things, Styled for anything else.
//    The Styled refinement is applied AFTER the defaults, so it always wins.
Button::new("undo", "Undo").radius(12.).bg(red).text_size(px(15.))

// c) downstream wrapper: an app (or one screen) defines its own variant once
pub fn danger_button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    let t = kiln_ui::theme();
    Button::new(id, label).bg(t.palette.danger).hover_bg(t.palette.danger.opacity(0.85))
}
```

```rust
#[derive(IntoElement)]
pub struct Button {
    id: ElementId, label: SharedString, variant: ButtonVariant, size: ControlSize,
    disabled: bool, on_click: Option<OnClick>,
    o: ButtonOverrides,          // Option<..> per typed knob: bg, hover_bg, fg, hover_fg, radius, height, pad_x
    style: StyleRefinement,      // Styled escape hatch
}
impl Styled for Button { fn style(&mut self) -> &mut StyleRefinement { &mut self.style } }
impl RenderOnce for Button {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = cx.kiln_theme(); let d = &t.components.button; let v = d.variant(self.variant);
        let mut el = div().id(self.id).h(px(self.o.height.unwrap_or(d.height(self.size))))
            .px(px(self.o.pad_x.unwrap_or(d.pad_x))).rounded(px(self.o.radius.unwrap_or(d.radius)))
            .bg(self.o.bg.unwrap_or(v.bg)).text_color(self.o.fg.unwrap_or(v.fg))
            .hover(|s| s.bg(self.o.hover_bg.unwrap_or(v.hover_bg)));
        el.style().refine(&self.style);     // per-instance Styled wins
        el.child(self.label)
    }
}
```

Hover and active states can't go through `Styled` (they are closures on the element), so
each component that has them exposes typed `hover_*` knobs.

### 4. Migration that keeps pixels

1. kiln-ui gets `Theme`, `install`, `theme()`, and the neutral default. Each app adds
   `kiln_theme()` from its consts and calls `install`. No visual change.
2. Widgets move one family at a time. The app's old function becomes a one-line wrapper
   (`pub fn primary_button(id, l, on) -> impl IntoElement { kiln_ui::Button::new(id, l).primary().on_click(on) }`),
   so call sites don't change and upstream syncs rarely conflict. Each step is checked by a
   render diff.
3. The `c(CONST)` sites in app views stay as they are. They are the app's own code. They can
   move to `theme().palette.*` later, app by app, if the owner wants live theming.
4. Projecting into gpui-kit's theme fixes the caret and selection colour. Do it as a separate
   step with an intended visual change (Flint's caret becomes visible), shown to the owner.

### Open questions for review
- Free functions plus a thread-local snapshot, or `RenderOnce` everywhere with `cx` only?
  (We propose both: snapshot for zero-churn migration, `cx` in new components.)
- Is `Components` (per-component default structs in the theme) the right place for
  per-component defaults, or should defaults live beside each component and be swapped with
  `install_component_defaults::<Button>(..)`?
- How should variants extend? A closed `ButtonVariant` enum, or open named styles the app
  registers (`t.components.button.variants.insert("danger", ..)`)?
- Hover and active overrides, given GPUI's closure-based state styles.
- Light/dark: one `Theme` per appearance, with install taking both and following the
  system appearance?
- Density: one global scale, or per-component overrides of heights?
- Should `zoom` stay a separate process-global, or move into the theme (`t.zoom`)? It's
  set at runtime by keys, unlike everything else in the theme.
