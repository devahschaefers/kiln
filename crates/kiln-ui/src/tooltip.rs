//! A small text tooltip: `.tooltip(kiln_ui::tooltip("Play next  ⌥↩"))`.
//!
//! GPUI draws a tooltip as a view of its own, outside the element it belongs
//! to, so it inherits nothing: its look sets the font as well.

use crate::style::{paint, Refinement};
use crate::theme::{Look, Paint, Slot, Theme, ThemeExt};
use crate::zoom::px;
use gpui_kit::{div, AnyView, App, AppContext, Context, IntoElement, ParentElement, Render, SharedString, StyleRefinement, Styled, Window};

/// How a tooltip looks
#[derive(Clone, Debug, PartialEq)]
pub struct TooltipLook {
    /// `Token`: the theme's UI font
    pub font: Slot<SharedString>,
    pub pad_x: Slot<f32>,
    pub pad_y: Slot<f32>,
    pub radius: Slot<f32>,
    /// A hairline: device pixels, not zoomed
    pub border_w: Slot<f32>,
    pub text: Slot<f32>,
    pub paint: Paint,
}

impl TooltipLook {
    /// The installed look, with every `Token` resolved
    pub fn resolve(theme: &Theme) -> TooltipLook {
        let l = theme.look::<TooltipLook>();
        let t = TooltipLook::from_tokens(theme);
        TooltipLook {
            font: l.font.clone().or_token_ref(t.font),
            pad_x: l.pad_x.or_token(t.pad_x),
            pad_y: l.pad_y.or_token(t.pad_y),
            radius: l.radius.or_token(t.radius),
            border_w: l.border_w.or_token(t.border_w),
            text: l.text.or_token(t.text),
            paint: l.paint.or_token(t.paint),
        }
    }

    fn style(&self) -> StyleRefinement {
        let mut s = Refinement::default();
        if let Slot::Set(font) = &self.font {
            s = s.font_family(font.clone());
        }
        if let Some(x) = self.pad_x.value() {
            s = s.px(px(x));
        }
        if let Some(y) = self.pad_y.value() {
            s = s.py(px(y));
        }
        if let Some(r) = self.radius.value() {
            s = s.rounded(px(r));
        }
        if let Some(w) = self.border_w.value() {
            s = s.border(gpui_kit::px(w));
        }
        if let Some(size) = self.text.value() {
            s = s.text_size(px(size));
        }
        // The tooltip draws no glyph
        paint(s, Paint { icon: Slot::Inherit, ..self.paint }).0
    }
}

impl Slot<SharedString> {
    /// [`Slot::or_token`] for a value that isn't `Copy`
    pub(crate) fn or_token_ref(self, token: Slot<SharedString>) -> Slot<SharedString> {
        match self {
            Slot::Token => token,
            other => other,
        }
    }
}

impl Look for TooltipLook {
    fn from_tokens(t: &Theme) -> Self {
        let p = &t.palette;
        TooltipLook {
            font: Slot::Set(t.fonts.ui.clone()),
            pad_x: Slot::Set(t.space.sm),
            pad_y: Slot::Set(t.space.xs),
            radius: Slot::Set(t.radii.sm),
            border_w: Slot::Set(1.),
            text: Slot::Set(t.text.small.size),
            paint: Paint { bg: Slot::Set(p.overlay), fg: Slot::Set(p.fg), border: Slot::Set(p.border_strong), icon: Slot::Inherit },
        }
    }
}

/// The tooltip's view
pub struct Tooltip(SharedString);

impl Tooltip {
    pub fn new(text: impl Into<SharedString>) -> Self {
        Self(text.into())
    }
}

impl Render for Tooltip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = TooltipLook::resolve(&cx.kiln_theme());
        let mut d = div();
        *d.style() = look.style();
        d.child(self.0.clone())
    }
}

/// A tooltip builder for `.tooltip(..)`
pub fn tooltip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    move |_, cx| cx.new(|_| Tooltip(text.clone())).into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::hsla;

    #[test]
    fn the_font_comes_from_the_theme_unless_set() {
        let mut t = Theme::dark();
        t.fonts.ui = "Plex".into();
        assert_eq!(TooltipLook::resolve(&t).font, Slot::Set("Plex".into()));
        let mut look = TooltipLook::from_tokens(&t);
        look.font = Slot::Token;
        look.text = Slot::Set(12.);
        t.set_look(look);
        let r = TooltipLook::resolve(&t);
        assert_eq!(r.font, Slot::Set("Plex".into()));
        assert_eq!(r.text, Slot::Set(12.));
        let s = r.style();
        assert_eq!(s.text.font_family, Some("Plex".into()));
        assert_eq!(s.text.color, Some(t.palette.fg));
    }

    #[test]
    fn inherit_sets_nothing() {
        let look = TooltipLook {
            font: Slot::Inherit,
            pad_x: Slot::Inherit,
            pad_y: Slot::Inherit,
            radius: Slot::Inherit,
            border_w: Slot::Inherit,
            text: Slot::Inherit,
            paint: Paint { bg: Slot::Set(hsla(0., 0., 0., 1.)), ..Paint::INHERIT },
        };
        let s = look.style();
        assert_eq!(s.text.font_family, None);
        assert_eq!(s.text.color, None);
        assert!(s.background.is_some());
    }
}
