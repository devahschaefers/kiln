//! The button family: one component, five token-derived variants plus app
//! looks, and one style channel so call sites always win over wrappers and
//! wrappers over the theme.
//!
//! ```ignore
//! // An app wrapper: keeps its name and signature, returns the concrete type,
//! // so `.ml()`, `.tooltip()`, `.when()`, `.child()` at call sites keep working
//! pub fn pill_button(id: impl Into<ElementId>, label: impl Into<SharedString>, primary: bool, on: OnClick) -> Button {
//!     Button::new(id, label).variant(ButtonVariant::Ghost).on_click(on)
//!         .when(primary, |b| b.text_color(c(ACCENT)).font_weight(FontWeight::SEMIBOLD))
//! }
//! ```

use crate::style::{merge, paint, state_style, Refinement};
use crate::theme::{
    DensityTable, Disabled, Look, Paint, ShadowSpec, Slot, Theme, ThemeExt,
};
use crate::zoom::{px, BuiltAt};
use gpui_kit::{
    svg, AnyElement, App, ClickEvent, CursorStyle, Div, ElementId, FontWeight, Hsla, InteractiveElement,
    Interactivity, IntoElement, ParentElement, Refineable, RenderOnce, SharedString, Stateful,
    StatefulInteractiveElement, StyleRefinement, Styled, ViewElement, Window,
};
use std::sync::Arc;

/// How a button looks. Every field is a [`Slot`]: `Token` takes the variant's
/// token-derived value, `Inherit` sets nothing, `Set` pins a value. Sizes are
/// unzoomed points (except `border_w`, a hairline like GPUI's `border_1`,
/// which stays one device-independent pixel at every zoom).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ButtonLook {
    pub height: Slot<DensityTable>,
    /// A fixed width (a square glyph button); most buttons size to their label
    pub width: Slot<f32>,
    pub min_w: Slot<f32>,
    pub pad_x: Slot<f32>,
    /// Vertical margin (negative pulls a button into a tight row)
    pub my: Slot<f32>,
    pub radius: Slot<f32>,
    /// Text size; `Inherit` keeps the parent's
    pub text: Slot<f32>,
    pub weight: Slot<FontWeight>,
    pub border_w: Slot<f32>,
    /// The glyph added with [`Button::icon`]
    pub icon_size: Slot<f32>,
    /// `Set(true)`: never grow or shrink in a flex row (`flex_none`)
    pub no_shrink: Slot<bool>,
    /// `Set(true)`: centre the content (`justify_center`)
    pub center: Slot<bool>,
    /// `Set(true)`: keep the label on one line
    pub nowrap: Slot<bool>,
    /// The pointer over an enabled button. `Token`: the pointing hand.
    /// `Inherit`: set none, so whatever is under the button shows (a control
    /// with nothing to act on; see [`ButtonLook::no_cursor`]). A disabled
    /// button never sets one.
    pub cursor: Slot<CursorStyle>,
    pub rest: Paint,
    pub hover: Paint,
    pub active: Paint,
    pub disabled: Disabled,
    pub shadow: Slot<ShadowSpec>,
}

impl ButtonLook {
    /// Every field `Inherit` but `cursor`, which is `Token`: a look that sets
    /// nothing, to build app looks from
    /// (`ButtonLook { height: Slot::Set(..), ..ButtonLook::INHERIT }`), and
    /// that still shows the pointer over an enabled button. Dropping the
    /// pointer is an explicit choice: [`ButtonLook::no_cursor`].
    pub const INHERIT: ButtonLook = ButtonLook {
        height: Slot::Inherit,
        width: Slot::Inherit,
        min_w: Slot::Inherit,
        pad_x: Slot::Inherit,
        my: Slot::Inherit,
        radius: Slot::Inherit,
        text: Slot::Inherit,
        weight: Slot::Inherit,
        border_w: Slot::Inherit,
        icon_size: Slot::Inherit,
        no_shrink: Slot::Inherit,
        center: Slot::Inherit,
        nowrap: Slot::Inherit,
        cursor: Slot::Token,
        rest: Paint::INHERIT,
        hover: Paint::INHERIT,
        active: Paint::INHERIT,
        disabled: Disabled::Paint(Paint::INHERIT),
        shadow: Slot::Inherit,
    };

    /// Every field `Token`: the variant's token-derived look
    pub const TOKEN: ButtonLook = ButtonLook {
        height: Slot::Token,
        width: Slot::Token,
        min_w: Slot::Token,
        pad_x: Slot::Token,
        my: Slot::Token,
        radius: Slot::Token,
        text: Slot::Token,
        weight: Slot::Token,
        border_w: Slot::Token,
        icon_size: Slot::Token,
        no_shrink: Slot::Token,
        center: Slot::Token,
        nowrap: Slot::Token,
        cursor: Slot::Token,
        rest: Paint::TOKEN,
        hover: Paint::TOKEN,
        active: Paint::TOKEN,
        disabled: Disabled::Paint(Paint::TOKEN),
        shadow: Slot::Token,
    };

    /// This look with no pointer (`cursor: Inherit`): for a control with
    /// nothing to act on, which shows whatever pointer is under it
    pub const fn no_cursor(self) -> ButtonLook {
        ButtonLook { cursor: Slot::Inherit, ..self }
    }

    /// Each `Token` field taken from `token` (a token-derived look)
    pub fn or_token(&self, token: &ButtonLook) -> ButtonLook {
        let disabled = match (self.disabled, token.disabled) {
            (Disabled::Opacity(o), _) => Disabled::Opacity(o),
            // An all-Token disabled paint takes the token rule as it is
            (Disabled::Paint(p), t) if p == Paint::TOKEN => t,
            (Disabled::Paint(p), Disabled::Paint(t)) => Disabled::Paint(p.or_token(t)),
            (Disabled::Paint(p), Disabled::Opacity(_)) => Disabled::Paint(p.or_token(Paint::INHERIT)),
        };
        ButtonLook {
            height: self.height.or_token(token.height),
            width: self.width.or_token(token.width),
            min_w: self.min_w.or_token(token.min_w),
            pad_x: self.pad_x.or_token(token.pad_x),
            my: self.my.or_token(token.my),
            radius: self.radius.or_token(token.radius),
            text: self.text.or_token(token.text),
            weight: self.weight.or_token(token.weight),
            border_w: self.border_w.or_token(token.border_w),
            icon_size: self.icon_size.or_token(token.icon_size),
            no_shrink: self.no_shrink.or_token(token.no_shrink),
            center: self.center.or_token(token.center),
            nowrap: self.nowrap.or_token(token.nowrap),
            cursor: self.cursor.or_token(token.cursor),
            rest: self.rest.or_token(token.rest),
            hover: self.hover.or_token(token.hover),
            active: self.active.or_token(token.active),
            disabled,
            shadow: self.shadow.or_token(token.shadow),
        }
    }

    /// The shape every token-derived variant shares
    fn token_base(t: &Theme) -> ButtonLook {
        ButtonLook {
            height: Slot::Set(DensityTable::new(28., 32., 36.)),
            width: Slot::Inherit,
            min_w: Slot::Inherit,
            pad_x: Slot::Set(t.space.md),
            my: Slot::Inherit,
            radius: Slot::Set(t.radii.md),
            text: Slot::Set(t.text.ui.size),
            weight: Slot::Set(FontWeight::MEDIUM),
            border_w: Slot::Inherit,
            icon_size: Slot::Set(16.),
            no_shrink: Slot::Set(true),
            center: Slot::Set(true),
            nowrap: Slot::Set(true),
            cursor: Slot::Set(CursorStyle::PointingHand),
            rest: Paint::INHERIT,
            hover: Paint::INHERIT,
            active: Paint { bg: Slot::Set(t.palette.fill_pressed), ..Paint::INHERIT },
            disabled: Disabled::Opacity(0.5),
            shadow: Slot::Inherit,
        }
    }
}

/// The five standard button looks a theme carries
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ButtonLooks {
    pub primary: ButtonLook,
    pub secondary: ButtonLook,
    pub ghost: ButtonLook,
    pub outline: ButtonLook,
    pub danger: ButtonLook,
}

impl Look for ButtonLooks {
    fn from_tokens(t: &Theme) -> Self {
        let p = &t.palette;
        let base = ButtonLook::token_base(t);
        let solid = |bg: Hsla, fg: Hsla| Paint { bg: Slot::Set(bg), fg: Slot::Set(fg), icon: Slot::Set(fg), ..Paint::INHERIT };
        let text = |fg: Hsla| Paint { fg: Slot::Set(fg), icon: Slot::Set(fg), ..Paint::INHERIT };
        ButtonLooks {
            primary: ButtonLook {
                rest: solid(p.accent, p.on_accent),
                hover: Paint { bg: Slot::Set(p.accent_hover), ..Paint::INHERIT },
                active: Paint::INHERIT,
                disabled: Disabled::Paint(solid(p.control_off, p.fg_disabled)),
                ..base
            },
            secondary: ButtonLook {
                rest: solid(p.raised, p.fg),
                hover: Paint { bg: Slot::Set(p.fill_hover), ..Paint::INHERIT },
                ..base
            },
            ghost: ButtonLook {
                rest: text(p.fg_muted),
                hover: Paint { bg: Slot::Set(p.fill_hover), ..text(p.fg) },
                ..base
            },
            outline: ButtonLook {
                border_w: Slot::Set(1.),
                rest: Paint { border: Slot::Set(p.border_strong), ..text(p.fg) },
                hover: Paint { bg: Slot::Set(p.fill_hover), ..Paint::INHERIT },
                ..base
            },
            danger: ButtonLook {
                rest: solid(p.danger, p.on_danger),
                hover: Paint { bg: Slot::Set(p.danger.opacity(0.85)), ..Paint::INHERIT },
                active: Paint::INHERIT,
                ..base
            },
        }
    }
}

/// Which look a [`Button`] takes
#[derive(Clone)]
pub enum ButtonVariant {
    Primary,
    Secondary,
    Ghost,
    Outline,
    Danger,
    /// A look of its own; `Token` fields resolve like [`ButtonVariant::Secondary`]'s
    Custom(Arc<ButtonLook>),
    /// A look read from the installed theme when the button renders, for app
    /// widgets whose look lives in the app's theme (wrappers have no `cx`):
    /// `ButtonVariant::Themed(|t| t.look::<MyButtons>().text_action)`.
    /// `Token` fields resolve like [`ButtonVariant::Secondary`]'s.
    Themed(fn(&Theme) -> ButtonLook),
}

impl ButtonVariant {
    /// The look this variant has under `theme`, with every `Token` resolved
    pub fn resolve(&self, theme: &Theme) -> ButtonLook {
        let looks = theme.look::<ButtonLooks>();
        let tokens = ButtonLooks::from_tokens(theme);
        match self {
            ButtonVariant::Primary => looks.primary.or_token(&tokens.primary),
            ButtonVariant::Secondary => looks.secondary.or_token(&tokens.secondary),
            ButtonVariant::Ghost => looks.ghost.or_token(&tokens.ghost),
            ButtonVariant::Outline => looks.outline.or_token(&tokens.outline),
            ButtonVariant::Danger => looks.danger.or_token(&tokens.danger),
            ButtonVariant::Custom(look) => look.or_token(&tokens.secondary),
            ButtonVariant::Themed(f) => f(theme).or_token(&tokens.secondary),
        }
    }
}

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// The group a button with a glyph puts itself in, so the glyph (an SVG,
/// which takes no colour from its parent) can follow the button's hover
const GLYPH_GROUP: &str = "kiln-button";

/// A button. Wraps a `Stateful<Div>` and forwards `Styled`,
/// `InteractiveElement`, `StatefulInteractiveElement` and `ParentElement`, so
/// it chains like the div it replaces.
///
/// Styles merge in one order: the look (from the installed theme, resolved
/// against its tokens and zoomed), then wrappers, then the call site. The
/// state methods ([`Button::hover`], [`Button::active`],
/// [`Button::focus_visible`], [`Button::disabled_style`]) merge the same way
/// and may be called any number of times; each GPUI state is set once, when
/// the button renders.
pub struct Button {
    at: BuiltAt,
    base: Stateful<Div>,
    label: Option<SharedString>,
    icon: Option<SharedString>,
    icon_color: Option<Hsla>,
    icon_size: Option<f32>,
    group: Option<SharedString>,
    children: Vec<AnyElement>,
    variant: ButtonVariant,
    disabled: bool,
    on_click: Vec<ClickHandler>,
    hover: Option<Box<StyleRefinement>>,
    active: Option<Box<StyleRefinement>>,
    focus_visible: Option<Box<StyleRefinement>>,
    disabled_style: Option<Box<StyleRefinement>>,
}

impl Button {
    /// A button with a text label
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        let mut b = Self::bare(id);
        b.label = Some(label.into());
        b
    }

    /// A button with no label (add a glyph with [`Button::icon`], or children)
    pub fn bare(id: impl Into<ElementId>) -> Self {
        Self {
            at: BuiltAt::here(),
            base: gpui_kit::div().id(id),
            label: None,
            icon: None,
            icon_color: None,
            icon_size: None,
            group: None,
            children: Vec::new(),
            variant: ButtonVariant::Secondary,
            disabled: false,
            on_click: Vec::new(),
            hover: None,
            active: None,
            focus_visible: None,
            disabled_style: None,
        }
    }

    pub fn variant(mut self, variant: ButtonVariant) -> Self {
        self.variant = variant;
        self
    }

    /// A disabled button keeps its tooltip but has no pointer cursor, no
    /// click and no hover style
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// An SVG glyph before the label, coloured by the look's `icon` paint
    /// (and following hover through a group)
    pub fn icon(mut self, path: impl Into<SharedString>) -> Self {
        self.icon = Some(path.into());
        self
    }

    /// The glyph's resting colour, over the look's
    pub fn icon_color(mut self, color: impl Into<Hsla>) -> Self {
        self.icon_color = Some(color.into());
        self
    }

    /// The glyph's size in unzoomed points, over the look's `icon_size`
    pub fn icon_size(mut self, size: f32) -> Self {
        self.icon_size = Some(size);
        self
    }

    /// The group the button puts itself in (default `"kiln-button"` when it
    /// has a glyph)
    pub fn group(mut self, group: impl Into<SharedString>) -> Self {
        self.group = Some(group.into());
        self
    }

    /// Called on click, unless the button is disabled. Handlers run in the
    /// order they were added.
    pub fn on_click(mut self, listener: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click.push(Box::new(listener));
        self
    }

    /// Merged over the look's hover and any earlier `.hover` (never asserts)
    pub fn hover(mut self, f: impl FnOnce(StyleRefinement) -> StyleRefinement) -> Self {
        merge(&mut self.hover, f);
        self
    }

    /// Merged over the look's pressed state and any earlier `.active`
    pub fn active(mut self, f: impl FnOnce(StyleRefinement) -> StyleRefinement) -> Self {
        merge(&mut self.active, f);
        self
    }

    /// Merged over any earlier `.focus_visible`
    pub fn focus_visible(mut self, f: impl FnOnce(StyleRefinement) -> StyleRefinement) -> Self {
        merge(&mut self.focus_visible, f);
        self
    }

    /// Styles laid over everything else while the button is disabled
    pub fn disabled_style(mut self, f: impl FnOnce(StyleRefinement) -> StyleRefinement) -> Self {
        merge(&mut self.disabled_style, f);
        self
    }

    /// The resting style the look gives (before wrapper and call-site styles)
    fn look_style(look: &ButtonLook, theme: &Theme, disabled: bool) -> StyleRefinement {
        let mut s = Refinement::default().flex().items_center();
        if look.no_shrink.value() == Some(true) {
            s = s.flex_none();
        }
        if look.center.value() == Some(true) {
            s = s.justify_center();
        }
        if look.nowrap.value() == Some(true) {
            s = s.whitespace_nowrap();
        }
        if let Some(h) = look.height.value() {
            s = s.h(px(h.get(theme.density)));
        }
        if let Some(w) = look.width.value() {
            s = s.w(px(w));
        }
        if let Some(w) = look.min_w.value() {
            s = s.min_w(px(w));
        }
        if let Some(r) = look.radius.value() {
            s = s.rounded(px(r));
        }
        if let Some(x) = look.pad_x.value() {
            s = s.px(px(x));
        }
        if let Some(y) = look.my.value() {
            s = s.my(px(y));
        }
        if let Some(size) = look.text.value() {
            s = s.text_size(px(size));
        }
        if let Some(w) = look.weight.value() {
            s = s.font_weight(w);
        }
        if let Some(w) = look.border_w.value() {
            s = s.border(gpui_kit::px(w));
        }
        if let Some(shadow) = look.shadow.value() {
            s = s.shadow(vec![shadow.box_shadow()]);
        }
        if let (false, Some(cursor)) = (disabled, look.cursor.value()) {
            s = s.cursor(cursor);
        }
        s = match (disabled, look.disabled) {
            (false, _) => paint(s, look.rest),
            (true, Disabled::Opacity(o)) => paint(s, look.rest).opacity(o),
            (true, Disabled::Paint(p)) => paint(s, p.over(look.rest)),
        };
        s.0
    }

    /// The glyph's colour: a disabled paint's `icon` when it sets one, else
    /// the call site's [`Button::icon_color`], else the resting look's
    fn glyph_color(look: &ButtonLook, disabled: bool, icon_color: Option<Hsla>) -> Option<Hsla> {
        match (disabled, look.disabled) {
            (true, Disabled::Paint(p)) if p.icon.value().is_some() => p.icon.value(),
            _ => icon_color.or(look.rest.icon.value()),
        }
    }
}

impl RenderOnce for Button {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let at = self.at;
        at.render(move || {
            let theme = cx.kiln_theme();
            let look = self.variant.resolve(&theme);
            let Button {
                mut base,
                label,
                icon,
                icon_color,
                icon_size,
                group,
                children,
                disabled,
                on_click,
                hover,
                active,
                focus_visible,
                disabled_style,
                ..
            } = self;

            // Resting style: look, then everything wrappers and call sites set
            let mut style = Self::look_style(&look, &theme, disabled);
            style.refine(base.style());
            if disabled {
                if let Some(d) = disabled_style {
                    style.refine(&d);
                }
            }
            *base.style() = style;

            // States, each set once
            if disabled {
                // An empty hover, so gpui-component's hover cache doesn't keep a
                // stale hovered style when a button turns disabled under the pointer
                base = base.hover(|s| s);
            } else {
                // No hover style at all when nothing changes on hover (a control
                // with nothing to act on), as a plain div without `.hover` has
                let h = state_style(look.hover, hover);
                if h != StyleRefinement::default() {
                    base = base.hover(move |_| h);
                }

                let a = state_style(look.active, active);
                if a != StyleRefinement::default() {
                    base = base.active(move |_| a);
                }
                for listener in on_click {
                    base = base.on_click(listener);
                }
            }
            if let Some(f) = focus_visible {
                base = base.focus_visible(move |_| *f);
            }

            let group = group.or_else(|| icon.as_ref().map(|_| GLYPH_GROUP.into()));
            if let Some(g) = &group {
                base = base.group(g.clone());
            }
            if let Some(path) = icon {
                let mut glyph = svg().path(path);
                if let Some(size) = icon_size.or(look.icon_size.value()) {
                    glyph = glyph.size(px(size));
                }
                if let Some(color) = Self::glyph_color(&look, disabled, icon_color) {
                    glyph = glyph.text_color(color);
                }
                if let (false, Some(color), Some(g)) = (disabled, look.hover.icon.value(), group) {
                    glyph = glyph.group_hover(g, move |s| s.text_color(color));
                }
                base = base.child(glyph);
            }
            if let Some(label) = label {
                base = base.child(label);
            }
            base.children(children)
        })
    }
}

impl IntoElement for Button {
    type Element = ViewElement<Self>;

    #[track_caller]
    fn into_element(self) -> Self::Element {
        ViewElement::new(self)
    }
}

impl Styled for Button {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl InteractiveElement for Button {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.base.interactivity()
    }
}

impl StatefulInteractiveElement for Button {}

impl ParentElement for Button {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{install, Appearance, Palette};
    use gpui_kit::{canvas, div, hsla, Bounds, Pixels, TestAppContext};
    use std::cell::Cell;
    use std::rc::Rc;

    fn red() -> Hsla {
        hsla(0., 1., 0.5, 1.)
    }
    fn blue() -> Hsla {
        hsla(0.6, 1., 0.5, 1.)
    }

    /// An app look: pinned sizes, an inherited text size
    fn pill() -> ButtonLook {
        ButtonLook {
            height: Slot::Set(DensityTable::all(30.)),
            pad_x: Slot::Set(10.),
            radius: Slot::Set(7.),
            no_shrink: Slot::Set(true),
            cursor: Slot::Set(CursorStyle::PointingHand),
            rest: Paint { fg: Slot::Set(blue()), ..Paint::INHERIT },
            hover: Paint { bg: Slot::Set(red()), fg: Slot::Set(red()), ..Paint::INHERIT },
            ..ButtonLook::INHERIT
        }
    }

    #[test]
    fn variants_fall_back_to_their_tokens() {
        let t = Theme::dark();
        let tokens = ButtonLooks::from_tokens(&t);
        assert_eq!(ButtonVariant::Primary.resolve(&t), tokens.primary);
        assert_eq!(ButtonVariant::Primary.resolve(&t).rest.bg, Slot::Set(t.palette.accent));

        // An app look with a Token field takes the variant's token value there
        let mut app = Theme::dark();
        let ghost = ButtonLook { pad_x: Slot::Token, ..pill() };
        app.set_look(ButtonLooks { ghost, ..tokens });
        let r = ButtonVariant::Ghost.resolve(&app);
        assert_eq!(r.pad_x, Slot::Set(app.space.md));
        assert_eq!(r.height, Slot::Set(DensityTable::all(30.)));
        assert_eq!(r.text, Slot::Inherit, "Inherit stays Inherit");

        let custom = ButtonVariant::Custom(Arc::new(ButtonLook { radius: Slot::Token, ..pill() })).resolve(&app);
        assert_eq!(custom.radius, tokens.secondary.radius);
        let themed = ButtonVariant::Themed(|t| ButtonLook { min_w: Slot::Set(t.radii.lg), ..ButtonLook::INHERIT }).resolve(&app);
        assert_eq!(themed.min_w, Slot::Set(app.radii.lg));
    }

    #[test]
    fn disabled_paint_resolves_and_layers() {
        let t = Theme::dark();
        let tokens = ButtonLooks::from_tokens(&t);
        // All-Token disabled takes the token rule whole, opacity included
        assert_eq!(ButtonLook::TOKEN.or_token(&tokens.ghost).disabled, Disabled::Opacity(0.5));
        let look = ButtonLook {
            disabled: Disabled::Paint(Paint { bg: Slot::Set(red()), ..Paint::INHERIT }),
            ..pill()
        };
        let s = Button::look_style(&look, &t, true);
        let want = Refinement::default().bg(red()).text_color(blue()).0;
        assert_eq!(s.background, want.background);
        assert_eq!(s.text.color, want.text.color, "rest's colour shows through Inherit");
        assert_eq!(s.mouse_cursor, None, "no pointer when disabled");
        assert_eq!(Button::look_style(&look, &t, false).mouse_cursor, Some(CursorStyle::PointingHand));
    }

    #[test]
    fn the_cursor_comes_from_the_look() {
        let t = Theme::dark();
        let tokens = ButtonLooks::from_tokens(&t);
        assert_eq!(tokens.ghost.cursor, Slot::Set(CursorStyle::PointingHand), "the token rule: a pointing hand");
        let inert = ButtonLook { cursor: Slot::Inherit, hover: Paint::INHERIT, ..pill() };
        assert_eq!(Button::look_style(&inert, &t, false).mouse_cursor, None, "Inherit sets none");
        let text = ButtonLook { cursor: Slot::Set(CursorStyle::IBeam), ..pill() };
        assert_eq!(Button::look_style(&text, &t, false).mouse_cursor, Some(CursorStyle::IBeam));
        assert_eq!(Button::look_style(&text, &t, true).mouse_cursor, None, "never when disabled");
        // A Token cursor in an app look takes the variant's
        let resolved = ButtonVariant::Custom(Arc::new(ButtonLook { cursor: Slot::Token, ..pill() })).resolve(&t);
        assert_eq!(resolved.cursor, Slot::Set(CursorStyle::PointingHand));
    }

    #[test]
    fn a_look_built_from_inherit_keeps_the_pointer_unless_it_says_no_cursor() {
        let t = Theme::dark();
        let pointer = Some(CursorStyle::PointingHand);
        // An app look that names no cursor: the pointer, for every variant
        let plain = ButtonLook { pad_x: Slot::Set(9.), ..ButtonLook::INHERIT };
        for v in [ButtonVariant::Custom(Arc::new(plain)), ButtonVariant::Themed(|_| ButtonLook::INHERIT)] {
            assert_eq!(Button::look_style(&v.resolve(&t), &t, false).mouse_cursor, pointer);
        }
        let mut app = Theme::dark();
        app.set_look(ButtonLooks {
            primary: plain,
            secondary: plain,
            ghost: plain,
            outline: plain,
            danger: plain,
        });
        for (i, v) in [ButtonVariant::Primary, ButtonVariant::Secondary, ButtonVariant::Ghost, ButtonVariant::Outline, ButtonVariant::Danger]
            .into_iter()
            .enumerate()
        {
            assert_eq!(Button::look_style(&v.resolve(&app), &app, false).mouse_cursor, pointer, "variant {i}");
        }
        // Dropping it is explicit, and sets none (not an arrow)
        let inert = plain.no_cursor();
        assert_eq!(inert.cursor, Slot::Inherit);
        let r = ButtonVariant::Custom(Arc::new(inert)).resolve(&t);
        assert_eq!(Button::look_style(&r, &t, false).mouse_cursor, None);
        assert_eq!(ButtonLook { cursor: Slot::Token, ..inert }, plain);
    }

    #[test]
    fn a_disabled_glyph_takes_the_disabled_paints_icon() {
        let rest = Paint { icon: Slot::Set(blue()), ..Paint::INHERIT };
        let dimmed = ButtonLook {
            rest,
            disabled: Disabled::Paint(Paint { icon: Slot::Set(red()), ..Paint::INHERIT }),
            ..pill()
        };
        assert_eq!(Button::glyph_color(&dimmed, true, None), Some(red()));
        assert_eq!(Button::glyph_color(&dimmed, true, Some(blue())), Some(red()), "over the call site's resting colour");
        assert_eq!(Button::glyph_color(&dimmed, false, None), Some(blue()));
        assert_eq!(Button::glyph_color(&dimmed, false, Some(red())), Some(red()));

        // A disabled paint that leaves the icon alone, or an opacity rule, keeps rest's
        let plain = ButtonLook { rest, disabled: Disabled::Paint(Paint::INHERIT), ..pill() };
        assert_eq!(Button::glyph_color(&plain, true, None), Some(blue()));
        assert_eq!(Button::glyph_color(&plain, true, Some(red())), Some(red()));
        let faded = ButtonLook { rest, disabled: Disabled::Opacity(0.5), ..pill() };
        assert_eq!(Button::glyph_color(&faded, true, None), Some(blue()));
    }

    #[test]
    fn states_merge_look_then_wrapper_then_call_site() {
        let b = Button::new("b", "Hi")
            .hover(|s| s.text_color(blue()))
            .hover(|s| s.border_color(blue()));
        let s = state_style(pill().hover, b.hover);
        let want = Refinement::default().bg(red()).text_color(blue()).border_color(blue()).0;
        assert_eq!(s, want);
        assert_eq!(state_style(Paint::INHERIT, None), StyleRefinement::default());
    }

    #[test]
    fn call_sites_beat_the_look_and_children_follow_the_label() {
        let _zoom = crate::zoom::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::zoom::set_zoom(1.0);
        let a: Rc<Cell<Bounds<Pixels>>> = Rc::default();
        let b: Rc<Cell<Bounds<Pixels>>> = Rc::default();
        let (a2, b2) = (a.clone(), b.clone());

        struct Two(Rc<Cell<Bounds<Pixels>>>, Rc<Cell<Bounds<Pixels>>>);
        impl gpui_kit::Render for Two {
            fn render(&mut self, _: &mut Window, _: &mut gpui_kit::Context<Self>) -> impl IntoElement {
                let probe = |cell: Rc<Cell<Bounds<Pixels>>>| canvas(move |b, _, _| cell.set(b), |_, _, _, _| {}).absolute().size_full();
                div()
                    .flex()
                    .items_start()
                    .child(Button::new("a", "A").variant(ButtonVariant::Ghost).relative().child(probe(self.0.clone())))
                    .child(
                        Button::new("b", "B")
                            .variant(ButtonVariant::Ghost)
                            .h(gpui_kit::px(40.))
                            .ml(gpui_kit::px(5.))
                            .relative()
                            .child(probe(self.1.clone())),
                    )
            }
        }

        let mut cx = TestAppContext::single();
        cx.update(|cx| {
            let mut t = Theme::new(Appearance::Dark, Palette::neutral_dark());
            let tokens = ButtonLooks::from_tokens(&t);
            t.set_look(ButtonLooks { ghost: pill(), ..tokens });
            install(t, cx);
        });
        let (_view, vcx) = cx.add_window_view(|_, _| Two(a2, b2));
        vcx.run_until_parked();
        let (a, b) = (a.get(), b.get());
        assert_eq!(a.size.height, gpui_kit::px(30.), "the look's height");
        assert_eq!(b.size.height, gpui_kit::px(40.), "the call site's height wins");
        assert_eq!(b.origin.x, a.origin.x + a.size.width + gpui_kit::px(5.), "the call site's margin");
    }
}
