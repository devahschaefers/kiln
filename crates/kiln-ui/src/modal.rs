//! Modal parts: the scrim that dims the window behind a modal, and the panel
//! the modal sits in (a command palette, a search sheet). Where the panel
//! sits and what closes it are the app's: put a [`Scrim`] behind (or around)
//! a [`ModalPanel`] and give either the `on_mouse_down` that closes it.
//!
//! ```ignore
//! Scrim::new("palette-backdrop").flex().justify_center().pt(px(110.))
//!     .on_mouse_down(MouseButton::Left, close)
//!     .child(ModalPanel::new().w(px(600.)).child(input).child(results))
//! ```

use crate::style::{paint, under, Refinement};
use crate::theme::{Look, Paint, ShadowSpec, Slot, Theme, ThemeExt};
use crate::zoom::{px, BuiltAt};
use gpui_kit::{
    div, AnyElement, App, Div, ElementId, Hsla, InteractiveElement, Interactivity, IntoElement, ParentElement,
    RenderOnce, Stateful, StatefulInteractiveElement, StyleRefinement, Styled, ViewElement, Window,
};

/// How the modal parts look
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ModalLook {
    /// The dimming over the window
    pub scrim: Slot<Hsla>,
    pub radius: Slot<f32>,
    /// A hairline: device pixels, not zoomed
    pub border_w: Slot<f32>,
    /// The panel's `bg`, `fg` and `border`
    pub paint: Paint,
    pub shadow: Slot<ShadowSpec>,
}

impl ModalLook {
    /// Every field `Inherit`
    pub const INHERIT: ModalLook =
        ModalLook { scrim: Slot::Inherit, radius: Slot::Inherit, border_w: Slot::Inherit, paint: Paint::INHERIT, shadow: Slot::Inherit };

    /// Each `Token` field taken from `token`
    pub fn or_token(&self, token: &ModalLook) -> ModalLook {
        ModalLook {
            scrim: self.scrim.or_token(token.scrim),
            radius: self.radius.or_token(token.radius),
            border_w: self.border_w.or_token(token.border_w),
            paint: self.paint.or_token(token.paint),
            shadow: self.shadow.or_token(token.shadow),
        }
    }

    /// The installed look, with every `Token` resolved
    pub fn resolve(theme: &Theme) -> ModalLook {
        theme.look::<ModalLook>().or_token(&ModalLook::from_tokens(theme))
    }

    fn panel_style(&self) -> StyleRefinement {
        let mut s = Refinement::default();
        if let Some(r) = self.radius.value() {
            s = s.rounded(px(r));
        }
        if let Some(w) = self.border_w.value() {
            s = s.border(gpui_kit::px(w));
        }
        s = paint(s, Paint { icon: Slot::Inherit, ..self.paint });
        if let Some(shadow) = self.shadow.value() {
            s = s.shadow(vec![shadow.box_shadow()]);
        }
        s.0
    }

    fn scrim_style(&self) -> StyleRefinement {
        let mut s = Refinement::default().absolute().inset_0();
        if let Some(c) = self.scrim.value() {
            s = s.bg(c);
        }
        s.0
    }
}

impl Look for ModalLook {
    fn from_tokens(t: &Theme) -> Self {
        let p = &t.palette;
        ModalLook {
            scrim: Slot::Set(p.scrim),
            radius: Slot::Set(t.radii.lg),
            border_w: Slot::Set(1.),
            paint: Paint { bg: Slot::Set(p.raised), fg: Slot::Inherit, border: Slot::Set(p.border_strong), icon: Slot::Inherit },
            shadow: Slot::Set(t.elevation.modal),
        }
    }
}

/// The dimming over the whole window behind a modal: an absolutely placed
/// layer over its positioned parent. It has an id, so it can take clicks
/// (`on_mouse_down` to close) and hold children (the panel, centred).
pub struct Scrim {
    at: BuiltAt,
    base: Stateful<Div>,
}

impl Scrim {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self { at: BuiltAt::here(), base: div().id(id) }
    }
}

impl RenderOnce for Scrim {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let at = self.at;
        at.render(move || {
            let look = ModalLook::resolve(&cx.kiln_theme());
            let Scrim { mut base, at: _ } = self;
            under(look.scrim_style(), base.style());
            base
        })
    }
}

impl StatefulInteractiveElement for Scrim {}

/// The panel a modal sits in. It occludes, so the pointer over it never
/// reaches the scrim or the page under it. Size and layout are the call
/// site's.
pub struct ModalPanel {
    at: BuiltAt,
    base: Div,
}

impl ModalPanel {
    pub fn new() -> Self {
        Self { at: BuiltAt::here(), base: div().occlude() }
    }
}

impl Default for ModalPanel {
    fn default() -> Self {
        Self::new()
    }
}

impl RenderOnce for ModalPanel {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let at = self.at;
        at.render(move || {
            let look = ModalLook::resolve(&cx.kiln_theme());
            let ModalPanel { mut base, at: _ } = self;
            under(look.panel_style(), base.style());
            base
        })
    }
}

macro_rules! component {
    ($($t:ty),*) => {$(
        impl Styled for $t {
            fn style(&mut self) -> &mut StyleRefinement {
                self.base.style()
            }
        }

        impl ParentElement for $t {
            fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
                self.base.extend(elements);
            }
        }

        impl InteractiveElement for $t {
            fn interactivity(&mut self) -> &mut Interactivity {
                self.base.interactivity()
            }
        }

        impl IntoElement for $t {
            type Element = ViewElement<Self>;

            #[track_caller]
            fn into_element(self) -> Self::Element {
                ViewElement::new(self)
            }
        }
    )*};
}

component!(Scrim, ModalPanel);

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
        assert_eq!(ModalLook::resolve(&t).scrim, Slot::Set(t.palette.scrim));
        t.set_look(ModalLook { scrim: Slot::Set(hsla(0., 0., 0., 0.35)), shadow: Slot::Token, ..ModalLook::INHERIT });
        let r = ModalLook::resolve(&t);
        assert_eq!(r.scrim, Slot::Set(hsla(0., 0., 0., 0.35)));
        assert_eq!(r.shadow, Slot::Set(t.elevation.modal));
        assert_eq!(r.radius, Slot::Inherit);
        assert_eq!(r.panel_style().corner_radii, Default::default());
        assert_eq!(r.scrim_style().background, Some(hsla(0., 0., 0., 0.35).into()));
    }

    #[test]
    fn the_scrim_covers_its_parent_and_the_panel_sizes_at_the_call_site() {
        let _zoom = crate::zoom::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::zoom::set_zoom(1.0);
        type Probe = Rc<Cell<Bounds<Pixels>>>;
        let (frame, scrim, panel): (Probe, Probe, Probe) = Default::default();
        let (f2, s2, p2) = (frame.clone(), scrim.clone(), panel.clone());

        struct View(Probe, Probe, Probe);
        impl gpui_kit::Render for View {
            fn render(&mut self, _: &mut Window, _: &mut gpui_kit::Context<Self>) -> impl IntoElement {
                let probe = |cell: Probe| canvas(move |b, _, _| cell.set(b), |_, _, _, _| {}).absolute().top_0().left_0().size_full();
                div()
                    .relative()
                    .w(gpui_kit::px(300.))
                    .h(gpui_kit::px(200.))
                    .child(probe(self.0.clone()))
                    .child(
                        Scrim::new("scrim")
                            .flex()
                            .justify_center()
                            .pt(gpui_kit::px(20.))
                            .child(probe(self.1.clone()))
                            .child(ModalPanel::new().relative().w(gpui_kit::px(100.)).h(gpui_kit::px(50.)).child(probe(self.2.clone()))),
                    )
            }
        }

        let mut cx = TestAppContext::single();
        cx.update(|cx| {
            let mut t = Theme::new(Appearance::Dark, Palette::neutral_dark());
            t.set_look(ModalLook { border_w: Slot::Inherit, ..ModalLook::from_tokens(&t) });
            install(t, cx);
        });
        let (_view, vcx) = cx.add_window_view(|_, _| View(f2, s2, p2));
        vcx.run_until_parked();
        let (frame, scrim, panel) = (frame.get(), scrim.get(), panel.get());
        assert_eq!(scrim, frame, "inset 0 over its positioned parent");
        assert_eq!(panel.size.width, gpui_kit::px(100.));
        assert_eq!(panel.origin.x, frame.origin.x + gpui_kit::px(100.), "centred by the call site's flex");
        assert_eq!(panel.origin.y, frame.origin.y + gpui_kit::px(20.));
    }
}
