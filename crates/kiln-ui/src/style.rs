//! Style plumbing every component shares: collecting refinements, laying a
//! look's [`Paint`] onto them, and merging state styles in call order.

use crate::theme::Paint;
use gpui_kit::{Refineable, StyleRefinement, Styled};

/// Collects a `StyleRefinement` through `Styled`'s methods
#[derive(Default)]
pub(crate) struct Refinement(pub(crate) StyleRefinement);

impl Styled for Refinement {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.0
    }
}

/// Merge `f` over a state style collected so far (wrapper, then call site)
pub(crate) fn merge(state: &mut Option<Box<StyleRefinement>>, f: impl FnOnce(StyleRefinement) -> StyleRefinement) {
    let current = state.take().map(|s| *s).unwrap_or_default();
    *state = Some(Box::new(f(current)));
}

/// A paint's background, text and border colours (the icon is the
/// component's to place)
pub(crate) fn paint(mut s: Refinement, paint: Paint) -> Refinement {
    if let Some(bg) = paint.bg.value() {
        s = s.bg(bg);
    }
    if let Some(fg) = paint.fg.value() {
        s = s.text_color(fg);
    }
    if let Some(border) = paint.border.value() {
        s = s.border_color(border);
    }
    s
}

/// A state's style: the look's paint, then wrapper and call-site refinements
pub(crate) fn state_style(look: Paint, user: Option<Box<StyleRefinement>>) -> StyleRefinement {
    let mut s = paint(Refinement::default(), look).0;
    if let Some(user) = user {
        s.refine(&user);
    }
    s
}

/// The look's resting style with the call site's laid over it, written back
/// into the element's style (so call sites beat wrappers beat the look)
pub(crate) fn under(look: StyleRefinement, element: &mut StyleRefinement) {
    let mut style = look;
    style.refine(element);
    *element = style;
}
