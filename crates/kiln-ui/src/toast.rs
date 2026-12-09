//! The toast: the floating pill a quiet confirmation ("Moved to Done ·
//! Undo"), a banner ("2 changes waiting to sync · Retry") or a selection bar
//! sits in. Where it floats (how far above the bottom, centred in what) is
//! the app's layout; the pill is this component.
//!
//! ```ignore
//! div().absolute().bottom(px(26.)).left_0().right_0().flex().justify_center()
//!     .child(Toast::new().occlude().child(text).child(undo_button))
//! ```

use crate::style::{paint, under, Refinement};
use crate::theme::{Look, Paint, ShadowSpec, Slot, Theme, ThemeExt};
use crate::zoom::{px, BuiltAt};
use gpui_kit::{
    div, AnyElement, App, Div, InteractiveElement, Interactivity, IntoElement, ParentElement, RenderOnce,
    StyleRefinement, Styled, ViewElement, Window,
};

/// How a toast looks. Sizes are unzoomed points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ToastLook {
    /// Between the text and the buttons
    pub gap: Slot<f32>,
    pub radius: Slot<f32>,
    /// A hairline: device pixels, not zoomed
    pub border_w: Slot<f32>,
    pub pad_y: Slot<f32>,
    /// Before the text, and after the last button (a button carries its own
    /// padding, so the right side is usually the smaller)
    pub pad_l: Slot<f32>,
    pub pad_r: Slot<f32>,
    pub text: Slot<f32>,
    /// `bg`, `fg`, `border`
    pub paint: Paint,
    pub shadow: Slot<ShadowSpec>,
}

impl ToastLook {
    /// Every field `Inherit`
    pub const INHERIT: ToastLook = ToastLook {
        gap: Slot::Inherit,
        radius: Slot::Inherit,
        border_w: Slot::Inherit,
        pad_y: Slot::Inherit,
        pad_l: Slot::Inherit,
        pad_r: Slot::Inherit,
        text: Slot::Inherit,
        paint: Paint::INHERIT,
        shadow: Slot::Inherit,
    };

    /// Each `Token` field taken from `token`
    pub fn or_token(&self, token: &ToastLook) -> ToastLook {
        ToastLook {
            gap: self.gap.or_token(token.gap),
            radius: self.radius.or_token(token.radius),
            border_w: self.border_w.or_token(token.border_w),
            pad_y: self.pad_y.or_token(token.pad_y),
            pad_l: self.pad_l.or_token(token.pad_l),
            pad_r: self.pad_r.or_token(token.pad_r),
            text: self.text.or_token(token.text),
            paint: self.paint.or_token(token.paint),
            shadow: self.shadow.or_token(token.shadow),
        }
    }

    /// The installed look, with every `Token` resolved
    pub fn resolve(theme: &Theme) -> ToastLook {
        theme.look::<ToastLook>().or_token(&ToastLook::from_tokens(theme))
    }

    fn style(&self) -> StyleRefinement {
        let mut s = Refinement::default().flex().items_center().min_w_0();
        if let Some(g) = self.gap.value() {
            s = s.gap(px(g));
        }
        if let Some(r) = self.radius.value() {
            s = s.rounded(px(r));
        }
        if let Some(w) = self.border_w.value() {
            s = s.border(gpui_kit::px(w));
        }
        s = paint(s, Paint { icon: Slot::Inherit, ..self.paint });
        if let Some(y) = self.pad_y.value() {
            s = s.py(px(y));
        }
        if let Some(l) = self.pad_l.value() {
            s = s.pl(px(l));
        }
        if let Some(r) = self.pad_r.value() {
            s = s.pr(px(r));
        }
        if let Some(size) = self.text.value() {
            s = s.text_size(px(size));
        }
        if let Some(shadow) = self.shadow.value() {
            s = s.shadow(vec![shadow.box_shadow()]);
        }
        s.0
    }
}

impl Look for ToastLook {
    fn from_tokens(t: &Theme) -> Self {
        let p = &t.palette;
        ToastLook {
            gap: Slot::Set(t.space.md),
            radius: Slot::Set(t.radii.pill),
            border_w: Slot::Set(1.),
            pad_y: Slot::Set(t.space.sm),
            pad_l: Slot::Set(t.space.lg),
            pad_r: Slot::Set(t.space.sm),
            text: Slot::Set(t.text.small.size),
            paint: Paint { bg: Slot::Set(p.overlay), fg: Slot::Set(p.fg), border: Slot::Set(p.border_strong), icon: Slot::Inherit },
            shadow: Slot::Set(t.elevation.toast),
        }
    }
}

/// The toast's pill: a row (text, then buttons) on a raised, rounded ground.
/// Forwards `Styled`, `ParentElement` and `InteractiveElement` (`.occlude()`,
/// so clicks on it never reach the page under it).
pub struct Toast {
    at: BuiltAt,
    base: Div,
}

impl Toast {
    pub fn new() -> Self {
        Self { at: BuiltAt::here(), base: div() }
    }
}

impl Default for Toast {
    fn default() -> Self {
        Self::new()
    }
}

impl RenderOnce for Toast {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let at = self.at;
        at.render(move || {
            let look = ToastLook::resolve(&cx.kiln_theme());
            let Toast { mut base, at: _ } = self;
            under(look.style(), base.style());
            base
        })
    }
}

impl IntoElement for Toast {
    type Element = ViewElement<Self>;

    #[track_caller]
    fn into_element(self) -> Self::Element {
        ViewElement::new(self)
    }
}

impl Styled for Toast {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl ParentElement for Toast {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.base.extend(elements);
    }
}

impl InteractiveElement for Toast {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.base.interactivity()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{install, Appearance, Palette};
    use gpui_kit::{canvas, hsla, Bounds, Pixels, TestAppContext};
    use std::cell::Cell;
    use std::rc::Rc;

    #[test]
    fn an_app_look_falls_back_to_tokens_where_it_says_token() {
        let mut t = Theme::dark();
        let tokens = ToastLook::from_tokens(&t);
        assert_eq!(ToastLook::resolve(&t), tokens);
        t.set_look(ToastLook { radius: Slot::Set(3.), shadow: Slot::Token, ..ToastLook::INHERIT });
        let r = ToastLook::resolve(&t);
        assert_eq!(r.radius, Slot::Set(3.));
        assert_eq!(r.shadow, Slot::Set(t.elevation.toast));
        assert_eq!(r.text, Slot::Inherit, "Inherit stays Inherit");
        let s = r.style();
        assert_eq!(s.text.font_size, None);
        assert!(s.box_shadow.is_some());
    }

    #[test]
    fn the_pill_pads_its_sides_from_the_look_and_call_sites_win() {
        let _zoom = crate::zoom::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::zoom::set_zoom(1.0);
        type Probe = Rc<Cell<Bounds<Pixels>>>;
        let (pill, text, wide): (Probe, Probe, Probe) = Default::default();
        let (p2, t2, w2) = (pill.clone(), text.clone(), wide.clone());

        struct View(Probe, Probe, Probe);
        impl gpui_kit::Render for View {
            fn render(&mut self, _: &mut Window, _: &mut gpui_kit::Context<Self>) -> impl IntoElement {
                let probe = |cell: Probe| canvas(move |b, _, _| cell.set(b), |_, _, _, _| {}).absolute().top_0().left_0().size_full();
                let block = |cell: Probe| div().relative().w(gpui_kit::px(40.)).h(gpui_kit::px(10.)).child(probe(cell));
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .child(Toast::new().relative().child(probe(self.0.clone())).child(block(self.1.clone())))
                    .child(Toast::new().pr(gpui_kit::px(1.)).relative().child(probe(self.2.clone())).child(div().w(gpui_kit::px(40.)).h(gpui_kit::px(10.))))
            }
        }

        let mut cx = TestAppContext::single();
        cx.update(|cx| {
            let mut t = Theme::new(Appearance::Dark, Palette::neutral_dark());
            t.set_look(ToastLook {
                gap: Slot::Set(0.),
                border_w: Slot::Inherit,
                pad_y: Slot::Set(5.),
                pad_l: Slot::Set(12.),
                pad_r: Slot::Set(3.),
                paint: Paint { bg: Slot::Set(hsla(0., 0., 0.2, 1.)), ..Paint::INHERIT },
                ..ToastLook::from_tokens(&t)
            });
            install(t, cx);
        });
        let (_view, vcx) = cx.add_window_view(|_, _| View(p2, t2, w2));
        vcx.run_until_parked();
        let (pill, text, wide) = (pill.get(), text.get(), wide.get());
        assert_eq!(text.origin.x, pill.origin.x + gpui_kit::px(12.), "pad_l");
        assert_eq!(text.origin.y, pill.origin.y + gpui_kit::px(5.), "pad_y");
        assert_eq!(pill.size.width, gpui_kit::px(12. + 40. + 3.));
        assert_eq!(wide.size.width, gpui_kit::px(12. + 40. + 1.), "the call site's pr");
    }
}
