//! A text caret you can see: two points wide, as tall as the field's text,
//! in the accent blue.
//!
//! gpui-base's single-line input draws a one-pixel caret in the base theme's
//! foreground, at 85% of the line height. On hearth's near-black ground that
//! is a dark-grey hairline, and its width is a constant, so it can't be
//! restyled. [`Caret`] hides that caret and paints its own over it, at the
//! position the input laid out this frame.
//!
//! It blinks like a macOS field: solid on focus and while you type or move,
//! then on/off at the base theme's [`CursorBlink`] interval. A steady policy
//! (or an idle timeout that has passed) keeps it solid, which is also how
//! screenshot runs freeze it.
//!
//! ```ignore
//! let caret = Caret::new(&input, cx);
//! div().text_size(px(16.)).child(Input::new(&input)).child(caret.clone())
//! ```
//!
//! The caret takes its height from the text style where it is placed, so put
//! it next to the [`Input`](gpui_kit::base::input::Input), inside the element
//! that sets the field's text size.

use crate::theme::*;
use gpui_kit::base::Theme;
use gpui_kit::base::input::{CursorBlink, InputEditorStyle, InputEvent, InputState};
use gpui_kit::*;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// The caret's width in points, before zoom
pub const CARET_WIDTH: f32 = 2.;

static ANY_WINDOW: AtomicBool = AtomicBool::new(false);

/// Draw focused carets in windows that aren't the active one too. For
/// screenshot runs: a window on a bare X server (no window manager) is never
/// activated, and macOS-style fields hide their caret in inactive windows.
pub fn show_in_inactive_windows(show: bool) {
    ANY_WINDOW.store(show, Ordering::Relaxed);
}

pub struct Caret {
    input: Entity<InputState>,
    /// When the caret last had a reason to show solid (focus, an edit, a
    /// move). `None` while the field doesn't have the keyboard.
    activity: Option<Instant>,
    /// What the field held at the last check, to tell edits and moves from
    /// the field's other notifications
    seen: (SharedString, Range<usize>),
    _timer: Task<()>,
    _subs: [Subscription; 2],
}

impl Caret {
    pub fn new<V: 'static>(input: &Entity<InputState>, cx: &mut Context<V>) -> Entity<Caret> {
        // Hide the input's own hairline. A fully transparent caret means
        // "unset" to gpui-base (it falls back to the foreground), so this one
        // is merely invisible.
        input.update(cx, |state, _| {
            state.set_editor_style(InputEditorStyle { caret: hsla(0., 0., 0., f32::MIN_POSITIVE), ..Default::default() })
        });
        let input = input.clone();
        cx.new(|cx| {
            let events = cx.subscribe(&input, |this: &mut Caret, _, ev: &InputEvent, cx| match ev {
                InputEvent::Focus => this.wake(cx),
                InputEvent::Blur => {
                    this.activity = None;
                    this._timer = Task::ready(());
                    cx.notify();
                }
                _ => {}
            });
            // Edits and moves reach us as the input's notifications
            let changes = cx.observe(&input, |this: &mut Caret, input, cx| {
                let state = input.read(cx);
                let now = (state.value(), state.selected_range());
                if now != this.seen {
                    this.seen = now;
                    if this.activity.is_some() {
                        this.wake(cx);
                    }
                }
            });
            let seen = {
                let state = input.read(cx);
                (state.value(), state.selected_range())
            };
            Caret { input, activity: None, seen, _timer: Task::ready(()), _subs: [events, changes] }
        })
    }

    /// Show solid from now, then blink
    fn wake(&mut self, cx: &mut Context<Self>) {
        self.activity = Some(Instant::now());
        cx.notify();
    }
}

/// Whether the caret shows `since` after the last activity, and how long
/// until that changes (`None`: it won't).
///
/// After activity the caret holds solid for one interval, then alternates
/// hidden and shown phases of the same length. A steady policy, or an idle
/// timeout that has run out, keeps it shown.
pub fn blink_phase(policy: CursorBlink, since: Duration) -> (bool, Option<Duration>) {
    let Some(interval) = policy.interval() else { return (true, None) };
    let idle_left = match policy.idle_timeout() {
        Some(timeout) if since >= timeout => return (true, None),
        Some(timeout) => Some(timeout - since),
        None => None,
    };
    let (shown, next) = if since < interval {
        (true, interval - since)
    } else {
        let into = since - interval;
        let phase = into.as_nanos() / interval.as_nanos();
        let left = interval - Duration::from_nanos((into.as_nanos() % interval.as_nanos()) as u64);
        (phase % 2 == 1, left)
    };
    (shown, Some(idle_left.map_or(next, |idle| next.min(idle))))
}

impl Render for Caret {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.input.focus_handle(cx).is_focused(window);
        if !focused {
            self.activity = None;
        } else if self.activity.is_none() {
            // Focused before we heard about it (or before we existed)
            self.activity = Some(Instant::now());
        }
        let shown = match self.activity {
            Some(at) => {
                let policy = cx.try_global::<Theme>().map(|t| t.cursor_blink).unwrap_or_default();
                let (shown, next) = blink_phase(policy, at.elapsed());
                self._timer = match next {
                    Some(delay) => cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(delay).await;
                        this.update(cx, |_, cx| cx.notify()).ok();
                    }),
                    None => Task::ready(()),
                };
                shown
            }
            None => {
                self._timer = Task::ready(());
                false
            }
        };
        let input = self.input.clone();
        // Zero-size and out of the flow: it paints over the input, wherever
        // the input put its caret this frame
        canvas(
            |_, _, _| {},
            move |_, _, window, cx| {
                if !shown || !(window.is_window_active() || ANY_WINDOW.load(Ordering::Relaxed)) {
                    return;
                }
                let state = input.read(cx);
                // macOS shows no caret over a selection
                if !state.selected_range().is_empty() {
                    return;
                }
                let Some(geometry) = state.prepaint_caret_geometry() else { return };
                let line = geometry.cursor_bounds();
                let height = window.text_style().font_size.to_pixels(window.rem_size()).min(geometry.line_height());
                let width = crate::px(CARET_WIDTH);
                // Beside the glyph boundary rather than on it, so it never
                // covers a letter: after the one before it, or at the very
                // start (where the placeholder sits too) before the first.
                // Centred on the line.
                let boundary = line.left() + line.size.width / 2.;
                let left = if state.cursor() == 0 { boundary - width } else { boundary };
                let origin = point(left, line.center().y - height / 2.);
                window.paint_quad(fill(snap(Bounds::new(origin, size(width, height)), window.scale_factor()), c(ACCENT)));
            },
        )
        .absolute()
        .size_0()
    }
}

/// Whole device pixels, so the caret is crisp and keeps its width wherever
/// the text puts it
fn snap(bounds: Bounds<Pixels>, scale: f32) -> Bounds<Pixels> {
    let edge = |v: Pixels| px((f32::from(v) * scale).round() / scale);
    let left = edge(bounds.left());
    let top = edge(bounds.top());
    let right = edge(bounds.right()).max(left + px(1. / scale));
    let bottom = edge(bounds.bottom());
    Bounds::from_corners(point(left, top), point(right, bottom))
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI's `test` attribute would shadow the standard one
    use super::{blink_phase, CursorBlink};
    use std::time::Duration;

    const MS: fn(u64) -> Duration = Duration::from_millis;

    #[test]
    fn solid_while_typing_then_blinks() {
        let policy = CursorBlink::blinking(MS(500));
        assert_eq!(blink_phase(policy, MS(0)), (true, Some(MS(500))));
        assert_eq!(blink_phase(policy, MS(200)), (true, Some(MS(300))));
        assert_eq!(blink_phase(policy, MS(500)), (false, Some(MS(500))));
        assert_eq!(blink_phase(policy, MS(900)), (false, Some(MS(100))));
        assert_eq!(blink_phase(policy, MS(1000)), (true, Some(MS(500))));
        assert_eq!(blink_phase(policy, MS(1500)), (false, Some(MS(500))));
    }

    #[test]
    fn steady_policy_never_hides() {
        assert_eq!(blink_phase(CursorBlink::steady(), MS(750)), (true, None));
    }

    #[test]
    fn idle_timeout_settles_shown() {
        let policy = CursorBlink::blinking(MS(500)).with_idle_timeout(MS(1200));
        assert_eq!(blink_phase(policy, MS(1100)), (true, Some(MS(100))));
        assert_eq!(blink_phase(policy, MS(1200)), (true, None));
        assert_eq!(blink_phase(policy, MS(5000)), (true, None));
    }
}
