//! The on/off switch and the key hint: two small controls that sit at the end
//! of a settings row or beside a button.

use crate::style::{under, Refinement};
use crate::theme::{Look, Slot, Theme, ThemeExt};
use crate::zoom::{px, BuiltAt};
use gpui_kit::{
    div, AnyElement, App, Div, ElementId, Hsla, InteractiveElement, Interactivity, IntoElement, ParentElement,
    RenderOnce, SharedString, Stateful, StatefulInteractiveElement, StyleRefinement, Styled, ViewElement, Window,
};

/// How the switch looks. Sizes are unzoomed points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ToggleLook {
    pub track_w: Slot<f32>,
    pub track_h: Slot<f32>,
    /// The knob's diameter
    pub knob: Slot<f32>,
    /// Between the knob and the track's edge
    pub inset: Slot<f32>,
    /// The track when on, and when off
    pub on: Slot<Hsla>,
    pub off: Slot<Hsla>,
    pub knob_color: Slot<Hsla>,
}

impl ToggleLook {
    /// Every field `Inherit`
    pub const INHERIT: ToggleLook = ToggleLook {
        track_w: Slot::Inherit,
        track_h: Slot::Inherit,
        knob: Slot::Inherit,
        inset: Slot::Inherit,
        on: Slot::Inherit,
        off: Slot::Inherit,
        knob_color: Slot::Inherit,
    };

    /// Each `Token` field taken from `token`
    pub fn or_token(&self, token: &ToggleLook) -> ToggleLook {
        ToggleLook {
            track_w: self.track_w.or_token(token.track_w),
            track_h: self.track_h.or_token(token.track_h),
            knob: self.knob.or_token(token.knob),
            inset: self.inset.or_token(token.inset),
            on: self.on.or_token(token.on),
            off: self.off.or_token(token.off),
            knob_color: self.knob_color.or_token(token.knob_color),
        }
    }

    /// The installed look, with every `Token` resolved
    pub fn resolve(theme: &Theme) -> ToggleLook {
        theme.look::<ToggleLook>().or_token(&ToggleLook::from_tokens(theme))
    }

    /// The knob's distance from the track's left edge
    fn knob_left(&self, on: bool) -> f32 {
        let inset = self.inset.value().unwrap_or(0.);
        match (on, self.track_w.value(), self.knob.value()) {
            (true, Some(w), Some(k)) => w - k - inset,
            _ => inset,
        }
    }
}

impl Look for ToggleLook {
    fn from_tokens(t: &Theme) -> Self {
        let p = &t.palette;
        // As tall as a line of body text, the knob inset half the smallest
        // space step, and the knob's travel its own width
        let track_h = t.text.body.line;
        let inset = t.space.xs / 2.;
        let knob = track_h - 2. * inset;
        ToggleLook {
            track_w: Slot::Set(track_h + knob),
            track_h: Slot::Set(track_h),
            knob: Slot::Set(knob),
            inset: Slot::Set(inset),
            on: Slot::Set(p.accent),
            off: Slot::Set(p.control_off),
            knob_color: Slot::Set(p.fg),
        }
    }
}

/// An on/off switch: a rounded track with a knob that sits right when on.
/// Forwards `Styled` and the interactive traits to the track, so
/// `.on_click(..)` and `.tooltip(..)` chain as on a div.
pub struct Toggle {
    at: BuiltAt,
    base: Stateful<Div>,
    on: bool,
}

impl Toggle {
    pub fn new(id: impl Into<ElementId>, on: bool) -> Self {
        Self { at: BuiltAt::here(), base: div().id(id), on }
    }

    fn track_style(look: &ToggleLook, on: bool) -> StyleRefinement {
        let mut s = Refinement::default().relative().flex_shrink_0();
        if let Some(w) = look.track_w.value() {
            s = s.w(px(w));
        }
        if let Some(h) = look.track_h.value() {
            s = s.h(px(h));
        }
        s = s.rounded_full().cursor_pointer();
        if let Some(bg) = if on { look.on } else { look.off }.value() {
            s = s.bg(bg);
        }
        s.0
    }

    fn knob(look: &ToggleLook, on: bool) -> Div {
        let mut knob = div().absolute();
        if let Some(i) = look.inset.value() {
            knob = knob.top(px(i));
        }
        knob = knob.left(px(look.knob_left(on)));
        if let Some(k) = look.knob.value() {
            knob = knob.size(px(k));
        }
        knob = knob.rounded_full();
        if let Some(c) = look.knob_color.value() {
            knob = knob.bg(c);
        }
        knob
    }
}

impl RenderOnce for Toggle {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let at = self.at;
        at.render(move || {
            let look = ToggleLook::resolve(&cx.kiln_theme());
            let Toggle { mut base, on, at: _ } = self;
            under(Self::track_style(&look, on), base.style());
            base.child(Self::knob(&look, on))
        })
    }
}

impl IntoElement for Toggle {
    type Element = ViewElement<Self>;

    #[track_caller]
    fn into_element(self) -> Self::Element {
        ViewElement::new(self)
    }
}

impl Styled for Toggle {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl InteractiveElement for Toggle {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.base.interactivity()
    }
}

impl StatefulInteractiveElement for Toggle {}

/// How a key hint looks
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct KeyHintLook {
    pub text: Slot<f32>,
    pub fg: Slot<Hsla>,
}

impl KeyHintLook {
    /// Every field `Inherit`
    pub const INHERIT: KeyHintLook = KeyHintLook { text: Slot::Inherit, fg: Slot::Inherit };

    /// The installed look, with every `Token` resolved
    pub fn resolve(theme: &Theme) -> KeyHintLook {
        let look = theme.look::<KeyHintLook>();
        let token = KeyHintLook::from_tokens(theme);
        KeyHintLook { text: look.text.or_token(token.text), fg: look.fg.or_token(token.fg) }
    }
}

impl Look for KeyHintLook {
    fn from_tokens(t: &Theme) -> Self {
        KeyHintLook { text: Slot::Set(t.text.caption.size), fg: Slot::Set(t.palette.fg_subtle) }
    }
}

/// A keyboard shortcut or usage hint beside a control ("⌘,", "esc",
/// "⏎ open"): small, quiet, on one line, never squeezed
pub struct KeyHint {
    at: BuiltAt,
    base: Div,
    text: SharedString,
    children: Vec<AnyElement>,
}

impl KeyHint {
    pub fn new(text: impl Into<SharedString>) -> Self {
        Self { at: BuiltAt::here(), base: div(), text: text.into(), children: Vec::new() }
    }

    fn look_style(look: &KeyHintLook) -> StyleRefinement {
        let mut s = Refinement::default().flex_none().whitespace_nowrap();
        if let Some(size) = look.text.value() {
            s = s.text_size(px(size));
        }
        if let Some(fg) = look.fg.value() {
            s = s.text_color(fg);
        }
        s.0
    }
}

impl RenderOnce for KeyHint {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let at = self.at;
        at.render(move || {
            let look = KeyHintLook::resolve(&cx.kiln_theme());
            let KeyHint { mut base, text, children, at: _ } = self;
            under(Self::look_style(&look), base.style());
            base.child(text).children(children)
        })
    }
}

impl IntoElement for KeyHint {
    type Element = ViewElement<Self>;

    #[track_caller]
    fn into_element(self) -> Self::Element {
        ViewElement::new(self)
    }
}

impl Styled for KeyHint {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl ParentElement for KeyHint {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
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
    fn the_knob_sits_right_when_on() {
        let t = Theme::dark();
        let look = ToggleLook::from_tokens(&t);
        let (w, k, i) = (look.track_w.value().unwrap(), look.knob.value().unwrap(), look.inset.value().unwrap());
        assert_eq!(look.knob_left(false), i);
        assert_eq!(look.knob_left(true), w - k - i);
        assert_eq!(look.track_h, Slot::Set(k + 2. * i), "the knob fills the track's height less its inset");
        let on = Toggle::track_style(&look, true);
        let off = Toggle::track_style(&look, false);
        assert_eq!(on.background, Some(t.palette.accent.into()));
        assert_eq!(off.background, Some(t.palette.control_off.into()));
    }

    #[test]
    fn an_app_look_falls_back_to_tokens_where_it_says_token() {
        let mut t = Theme::dark();
        t.set_look(ToggleLook { knob_color: Slot::Token, ..ToggleLook::INHERIT });
        let r = ToggleLook::resolve(&t);
        assert_eq!(r.knob_color, Slot::Set(t.palette.fg));
        assert_eq!(r.track_w, Slot::Inherit);
        t.set_look(KeyHintLook { text: Slot::Set(9.), fg: Slot::Token });
        assert_eq!(KeyHintLook::resolve(&t), KeyHintLook { text: Slot::Set(9.), fg: Slot::Set(t.palette.fg_subtle) });
    }

    #[test]
    fn the_switch_lays_out_from_the_look() {
        let _zoom = crate::zoom::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::zoom::set_zoom(1.0);
        type Probe = Rc<Cell<Bounds<Pixels>>>;
        let (track, knob): (Probe, Probe) = Default::default();
        let (t2, k2) = (track.clone(), knob.clone());

        struct View(Probe, Probe);
        impl gpui_kit::Render for View {
            fn render(&mut self, _: &mut Window, _: &mut gpui_kit::Context<Self>) -> impl IntoElement {
                let probe = |cell: Probe| canvas(move |b, _, _| cell.set(b), |_, _, _, _| {}).absolute().top_0().left_0().size_full();
                let mut on = Toggle::new("t", true);
                // Probes inside the track (the component has no children of its own)
                on.base = on.base.child(probe(self.0.clone()));
                div().child(on).child(div().relative().size(gpui_kit::px(16.)).child(probe(self.1.clone())))
            }
        }

        let mut cx = TestAppContext::single();
        cx.update(|cx| {
            let mut t = Theme::new(Appearance::Dark, Palette::neutral_dark());
            t.set_look(ToggleLook { track_w: Slot::Set(30.), knob_color: Slot::Set(hsla(0., 0., 1., 1.)), ..ToggleLook::from_tokens(&t) });
            install(t, cx);
        });
        let (_view, vcx) = cx.add_window_view(|_, _| View(t2, k2));
        vcx.run_until_parked();
        let track = track.get();
        assert_eq!(track.size.width, gpui_kit::px(30.), "the look's width");
        assert_eq!(track.size.height, gpui_kit::px(20.));
        assert_eq!(knob.get().origin.y, track.origin.y + track.size.height, "the track doesn't grow");
    }
}
