//! Links inside a line of text: "Artist A, Artist B" where each name opens
//! its own page. The line is still one piece of text, so it truncates with an
//! ellipsis exactly as plain text does; only the linked ranges react to the
//! pointer.

use crate::theme::*;
use crate::zoom::px;
use gpui_kit::*;
use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;

/// Follows the link at this index (into the ranges given)
pub type OnLink = Rc<dyn Fn(usize, &mut Window, &mut App) + 'static>;

/// The pointer moved from one link to another (or onto or off the links):
/// the indices before and after, each `None` off the links
pub type OnHoverLink = Rc<dyn Fn(Option<usize>, Option<usize>, &mut Window, &mut App) + 'static>;

/// `text` with `links` in it: under the pointer a link underlines, brightens
/// to `hover` and shows the hand; clicking it calls `on_link` with its index
/// and the click goes no further (the row under it neither selects nor
/// plays). Everything else is plain text in the parent's style. A search's
/// matches can be marked as well (INK, semibold), as `marked_text` does.
pub struct LinkText {
    id: ElementId,
    text: SharedString,
    links: Vec<Range<usize>>,
    marks: Vec<Range<usize>>,
    hover: u32,
    on_link: Option<OnLink>,
    on_hover_link: Option<OnHoverLink>,
    styled: Option<StyledText>,
}

pub fn link_text(id: impl Into<ElementId>, text: impl Into<SharedString>) -> LinkText {
    LinkText { id: id.into(), text: text.into(), links: Vec::new(), marks: Vec::new(), hover: BODY, on_link: None, on_hover_link: None, styled: None }
}

impl LinkText {
    /// The byte ranges that are links, and what clicking one does
    pub fn links(mut self, links: Vec<Range<usize>>, on_link: OnLink) -> Self {
        self.links = links;
        self.on_link = Some(on_link);
        self
    }

    /// Told when the pointer moves onto, off or between the links (a page
    /// can get ready before the click)
    pub fn on_hover_link(mut self, on_hover: OnHoverLink) -> Self {
        self.on_hover_link = Some(on_hover);
        self
    }

    /// A search's matches, marked in INK, semibold
    pub fn marks(mut self, marks: Vec<Range<usize>>) -> Self {
        self.marks = marks;
        self
    }

    /// The color a link brightens to under the pointer (BODY by default)
    pub fn hover(mut self, color: u32) -> Self {
        self.hover = color;
        self
    }
}

/// Which link the pointer is over, and which one a press began on
#[derive(Default)]
struct LinkState {
    hovered: Rc<Cell<Option<usize>>>,
    pressed: Rc<Cell<Option<usize>>>,
}

impl IntoElement for LinkText {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for LinkText {
    type RequestLayoutState = ();
    type PrepaintState = Hitbox;

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let hovered = match id {
            Some(id) if !self.links.is_empty() => window.with_element_state::<LinkState, _>(id, |state, _| {
                let state = state.unwrap_or_default();
                (state.hovered.get(), state)
            }),
            _ => None,
        };
        let hovered = hovered.and_then(|i| self.links.get(i).cloned());
        let mut styled = StyledText::new(self.text.clone());
        if hovered.is_some() || !self.marks.is_empty() {
            let mark = HighlightStyle { color: Some(c(INK).into()), font_weight: Some(FontWeight::SEMIBOLD), ..Default::default() };
            let link = HighlightStyle {
                color: Some(c(self.hover).into()),
                underline: Some(UnderlineStyle { thickness: px(1.), color: None, wavy: false }),
                ..Default::default()
            };
            let marks = self.marks.iter().map(|r| (r.clone(), mark));
            styled = styled.with_highlights(combine_highlights(marks, hovered.map(|r| (r, link))).collect::<Vec<_>>());
        }
        let layout = styled.request_layout(None, inspector_id, window, cx).0;
        self.styled = Some(styled);
        (layout, ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Hitbox {
        if let Some(styled) = self.styled.as_mut() {
            styled.prepaint(None, inspector_id, bounds, state, window, cx);
        }
        window.insert_hitbox(bounds, HitboxBehavior::Normal)
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut Self::RequestLayoutState,
        hitbox: &mut Hitbox,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(mut styled) = self.styled.take() else { return };
        if let (Some(id), Some(on_link), false) = (id, self.on_link.take(), self.links.is_empty()) {
            let layout = styled.layout().clone();
            let links = std::mem::take(&mut self.links);
            let link_at = Rc::new(move |pos: Point<Pixels>| layout.index_for_position(pos).ok().and_then(|ix| link_index(&links, ix)));
            let view = window.current_view();
            let on_hover = self.on_hover_link.take();
            window.with_element_state::<LinkState, _>(id, |state, window| {
                let state = state.unwrap_or_default();
                let under = if hitbox.is_hovered(window) { link_at(window.mouse_position()) } else { None };
                if under.is_some() {
                    window.set_cursor_style(CursorStyle::PointingHand, hitbox);
                }
                // The text moved under a still pointer (a scroll): the
                // underline follows on the next frame, not the next move
                if state.hovered.replace(under) != under {
                    window.request_animation_frame();
                }
                window.on_mouse_event({
                    let (hitbox, hovered, link_at) = (hitbox.clone(), state.hovered.clone(), link_at.clone());
                    move |ev: &MouseMoveEvent, phase, window, cx| {
                        if phase != DispatchPhase::Bubble {
                            return;
                        }
                        let now = if hitbox.is_hovered(window) { link_at(ev.position) } else { None };
                        let before = hovered.replace(now);
                        if before != now {
                            cx.notify(view);
                            if let Some(on_hover) = &on_hover {
                                on_hover(before, now, window, cx);
                            }
                        }
                    }
                });
                window.on_mouse_event({
                    let (hitbox, pressed, link_at) = (hitbox.clone(), state.pressed.clone(), link_at.clone());
                    move |ev: &MouseDownEvent, phase, window, cx| {
                        if phase != DispatchPhase::Bubble || ev.button != MouseButton::Left || !hitbox.is_hovered(window) {
                            return;
                        }
                        if let Some(i) = link_at(ev.position) {
                            // The row under the link never sees the press:
                            // no selection, no drag, no double-click to play
                            pressed.set(Some(i));
                            cx.stop_propagation();
                        }
                    }
                });
                window.on_mouse_event({
                    let (hitbox, pressed) = (hitbox.clone(), state.pressed.clone());
                    move |ev: &MouseUpEvent, phase, window, cx| {
                        if phase != DispatchPhase::Bubble || ev.button != MouseButton::Left {
                            return;
                        }
                        let Some(i) = pressed.take() else { return };
                        if hitbox.is_hovered(window) && link_at(ev.position) == Some(i) {
                            cx.stop_propagation();
                            on_link(i, window, cx);
                        }
                    }
                });
                ((), state)
            });
        }
        styled.paint(None, inspector_id, bounds, state, &mut (), window, cx);
    }
}

/// Which of `links` holds the byte at `ix`
pub fn link_index(links: &[Range<usize>], ix: usize) -> Option<usize> {
    links.iter().position(|r| r.contains(&ix))
}

#[cfg(test)]
mod tests {
    use super::link_index;

    #[test]
    fn finds_the_link_under_a_byte() {
        // "A, Bee" with both names linked
        let links = vec![0..1, 3..6];
        assert_eq!(link_index(&links, 0), Some(0));
        assert_eq!(link_index(&links, 1), None, "the comma isn't a link");
        assert_eq!(link_index(&links, 2), None);
        assert_eq!(link_index(&links, 3), Some(1));
        assert_eq!(link_index(&links, 5), Some(1));
        assert_eq!(link_index(&links, 6), None);
    }
}
