//! Motion helpers: an element that rises into place as it fades in
//! ([`Appear`]), and one that breathes slowly while it waits ([`Breathe`]).
//! Their timing and travel are looks, so each app sets its own.
//!
//! ```ignore
//! Appear::new(("toast-in", seq), toast)      // rises and fades in once per id
//! Breathe::new("page-ghost", ghosts)         // a loading placeholder, pulsing
//! ```

use crate::theme::{Look, Slot, Theme, ThemeExt};
use crate::zoom::{px, BuiltAt};
use gpui_kit::{
    div, Animation, AnimationExt, App, ElementId, IntoElement, ParentElement, RenderOnce, Styled, ViewElement, Window,
};
use std::time::Duration;

/// An easing curve: GPUI's, named, so a look can hold and compare one
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Easing {
    /// Constant speed
    Linear,
    /// Slow, fast, slow
    EaseInOut,
    /// Fast, then settling gently (GPUI's `ease_out_quint`)
    EaseOutQuint,
    /// `EaseInOut` there and back again (GPUI's `bounce(ease_in_out)`)
    BounceInOut,
}

impl Easing {
    /// Progress in 0..=1, eased
    pub fn apply(self, t: f32) -> f32 {
        match self {
            Easing::Linear => gpui_kit::linear(t),
            Easing::EaseInOut => gpui_kit::ease_in_out(t),
            Easing::EaseOutQuint => gpui_kit::ease_out_quint()(t),
            Easing::BounceInOut => gpui_kit::bounce(gpui_kit::ease_in_out)(t),
        }
    }
}

/// How [`Appear`] moves
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AppearLook {
    pub duration_ms: Slot<u32>,
    /// How far below its place it starts, in unzoomed points
    pub rise: Slot<f32>,
    pub easing: Slot<Easing>,
}

impl AppearLook {
    /// The installed look, with every `Token` resolved
    pub fn resolve(theme: &Theme) -> AppearLook {
        let l = theme.look::<AppearLook>();
        let t = AppearLook::from_tokens(theme);
        AppearLook { duration_ms: l.duration_ms.or_token(t.duration_ms), rise: l.rise.or_token(t.rise), easing: l.easing.or_token(t.easing) }
    }
}

impl Look for AppearLook {
    fn from_tokens(t: &Theme) -> Self {
        AppearLook {
            duration_ms: Slot::Set(t.motion.normal_ms),
            rise: Slot::Set(t.space.sm),
            easing: Slot::Set(Easing::EaseOutQuint),
        }
    }
}

/// How [`Breathe`] pulses
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BreatheLook {
    /// One breath, in and out
    pub period_ms: Slot<u32>,
    /// The opacity it breathes between
    pub low: Slot<f32>,
    pub high: Slot<f32>,
    pub easing: Slot<Easing>,
}

impl BreatheLook {
    /// The installed look, with every `Token` resolved
    pub fn resolve(theme: &Theme) -> BreatheLook {
        let l = theme.look::<BreatheLook>();
        let t = BreatheLook::from_tokens(theme);
        BreatheLook {
            period_ms: l.period_ms.or_token(t.period_ms),
            low: l.low.or_token(t.low),
            high: l.high.or_token(t.high),
            easing: l.easing.or_token(t.easing),
        }
    }

    /// The opacity at `t` of a breath (after easing)
    fn opacity(low: f32, high: f32, t: f32) -> f32 {
        low + (high - low) * t
    }
}

impl Look for BreatheLook {
    fn from_tokens(t: &Theme) -> Self {
        BreatheLook {
            period_ms: Slot::Set(t.motion.normal_ms * 6),
            low: Slot::Set(0.6),
            high: Slot::Set(1.),
            easing: Slot::Set(Easing::BounceInOut),
        }
    }
}

/// An element that rises into place as it fades in, once per `id` (a new
/// id, say for each new toast, plays it again). The element is laid out
/// where it rests; it is drawn lower (`relative` + `top`) while it rises.
pub struct Appear<E> {
    at: BuiltAt,
    id: ElementId,
    element: E,
}

impl<E: IntoElement + Styled + 'static> Appear<E> {
    pub fn new(id: impl Into<ElementId>, element: E) -> Self {
        Self { at: BuiltAt::here(), id: id.into(), element }
    }
}

impl<E: IntoElement + Styled + 'static> RenderOnce for Appear<E> {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let at = self.at;
        at.render(move || {
            let look = AppearLook::resolve(&cx.kiln_theme());
            let mut animation = Animation::new(Duration::from_millis(look.duration_ms.value().unwrap_or(0) as u64));
            if let Some(easing) = look.easing.value() {
                animation = animation.with_easing(move |t| easing.apply(t));
            }
            let rise = look.rise.value().unwrap_or(0.);
            self.element.with_animation(self.id, animation, move |e, t| e.relative().top(px(rise * (1. - t))).opacity(t))
        })
    }
}

impl<E: IntoElement + Styled + 'static> IntoElement for Appear<E> {
    type Element = ViewElement<Self>;

    #[track_caller]
    fn into_element(self) -> Self::Element {
        ViewElement::new(self)
    }
}

/// An element that breathes (its opacity rising and falling) for as long as
/// it's shown: a loading placeholder. It sits in a plain wrapper `div`, so
/// one animation covers the whole block.
pub struct Breathe<E> {
    at: BuiltAt,
    id: ElementId,
    element: E,
}

impl<E: IntoElement + 'static> Breathe<E> {
    pub fn new(id: impl Into<ElementId>, element: E) -> Self {
        Self { at: BuiltAt::here(), id: id.into(), element }
    }
}

impl<E: IntoElement + 'static> RenderOnce for Breathe<E> {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let at = self.at;
        at.render(move || {
            let look = BreatheLook::resolve(&cx.kiln_theme());
            let mut animation = Animation::new(Duration::from_millis(look.period_ms.value().unwrap_or(0) as u64)).repeat();
            if let Some(easing) = look.easing.value() {
                animation = animation.with_easing(move |t| easing.apply(t));
            }
            let (low, high) = (look.low.value().unwrap_or(1.), look.high.value().unwrap_or(1.));
            div().child(self.element).with_animation(self.id, animation, move |d, t| d.opacity(BreatheLook::opacity(low, high, t)))
        })
    }
}

impl<E: IntoElement + 'static> IntoElement for Breathe<E> {
    type Element = ViewElement<Self>;

    #[track_caller]
    fn into_element(self) -> Self::Element {
        ViewElement::new(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_curves_are_gpuis() {
        for i in 0..=100 {
            let t = i as f32 / 100.;
            assert_eq!(Easing::EaseOutQuint.apply(t), gpui_kit::ease_out_quint()(t));
            assert_eq!(Easing::BounceInOut.apply(t), gpui_kit::bounce(gpui_kit::ease_in_out)(t));
            assert_eq!(Easing::EaseInOut.apply(t), gpui_kit::ease_in_out(t));
            assert_eq!(Easing::Linear.apply(t), t);
        }
    }

    #[test]
    fn a_breath_spans_low_to_high() {
        assert_eq!(BreatheLook::opacity(0.55, 1., 0.), 0.55);
        assert_eq!(BreatheLook::opacity(0.55, 1., 1.), 1.);
        // The same numbers as writing the span out (0.55 + 0.45 * t)
        for i in 0..=100 {
            let t = i as f32 / 100.;
            assert_eq!(BreatheLook::opacity(0.55, 1., t), 0.55 + 0.45 * t, "t = {t}");
        }
    }

    #[test]
    fn looks_fall_back_to_the_motion_tokens() {
        let mut t = Theme::dark();
        t.motion.normal_ms = 250;
        assert_eq!(AppearLook::resolve(&t).duration_ms, Slot::Set(250));
        t.set_look(AppearLook { duration_ms: Slot::Set(180), rise: Slot::Token, easing: Slot::Inherit });
        let r = AppearLook::resolve(&t);
        assert_eq!((r.duration_ms, r.rise, r.easing), (Slot::Set(180), Slot::Set(t.space.sm), Slot::Inherit));
        t.set_look(BreatheLook { low: Slot::Set(0.5), ..BreatheLook::from_tokens(&t) });
        assert_eq!(BreatheLook::resolve(&t).low, Slot::Set(0.5));
    }
}
