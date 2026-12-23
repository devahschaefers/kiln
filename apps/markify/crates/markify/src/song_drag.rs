//! Songs dragged over the window: where they'd land among a playlist's own
//! rows, closed sidebar folders that open under them, and the page and the
//! sidebar scrolling when they're held near an edge.
//!
//! What a drag is over follows from where the pointer is and how far the
//! lists are scrolled, looked at on a clock: a list scrolling under a
//! pointer that rests sends no mouse events.

use crate::app::*;
use crate::folders::{FolderPath, ListRow};
use crate::interact::*;
use crate::views::root::{SIDEBAR_GAP, SIDEBAR_PITCH};
use gpui_kit::*;
use hearth::theme::TRACK_ROW;
use kiln_ui::windowing::rows_height;
use markify_core::{Playlist, Track};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// How long songs wait over a closed folder before it opens
const OPENS: Duration = Duration::from_millis(500);
const TICK: Duration = Duration::from_millis(16);
/// How near a list's edge scrolls it, and how fast at the edge itself (a tick)
const EDGE: f32 = 44.;
const FASTEST: f32 = 14.;
/// How much of the page's top its scrolled bar covers, and of its bottom
/// the fade dims: no songs land where the line wouldn't show
const UNDER_BAR: f32 = 52.;
const FADED: f32 = 14.;

/// The rows a drag picked up from an editable playlist's own page: dropped
/// there, they move
#[derive(Clone)]
pub struct DragRows {
    pub on: Rc<Playlist>,
    pub rows: Rc<[usize]>,
}

impl DraggedTracks {
    /// The songs for another playlist: all of them, also those that can't
    /// be played (and so aren't queued)
    pub fn to_add(&self) -> Vec<Track> {
        match &self.1 {
            Some(from) => from.rows.iter().filter_map(|&i| from.on.tracks.get(i).cloned()).collect(),
            None => self.0.to_vec(),
        }
    }
}

pub struct SongDrag {
    at: Point<Pixels>,
    from: Option<DragRows>,
    /// The closed folder it's over, and since when
    folder: Option<(FolderPath, Instant)>,
}

/// How far a list scrolls this tick with a drag held at `y` in a view from
/// `top` to `bottom`: down is positive, nothing away from the edges
fn edge_scroll(y: f32, top: f32, bottom: f32, edge: f32) -> f32 {
    let edge = edge.min((bottom - top) / 3.);
    let push = |into: f32| (into / edge).clamp(0., 1.) * FASTEST;
    if edge <= 0. {
        0.
    } else if y < top + edge {
        -push(top + edge - y)
    } else {
        push(y - (bottom - edge))
    }
}

/// The gap `y` is nearest to of those in sight (`seen`, from top to
/// bottom), all down from the first of `n` rows `pitch` apart; none well
/// above them (the page's header)
fn gap_at(y: f32, pitch: f32, n: usize, seen: (f32, f32)) -> Option<usize> {
    let first = (seen.0 / pitch).ceil().max(0.);
    let last = (seen.1 / pitch).floor().max(first);
    (y >= -pitch).then(|| ((y / pitch).round().clamp(first, last) as usize).min(n))
}

/// Scroll by `dy` within the list's ends; whether it moved
fn scroll_by(list: &ScrollHandle, dy: f32) -> bool {
    let mut to = list.offset();
    let was = to.y;
    to.y = (to.y - px(dy)).clamp(-list.max_offset().y, px(0.));
    if to.y == was {
        return false;
    }
    list.set_offset(to);
    true
}

impl MarkifyApp {
    /// Songs are being dragged, and are at `at`
    pub fn songs_dragged(&mut self, at: Point<Pixels>, from: Option<&DragRows>, cx: &mut Context<Self>) {
        cx.notify();
        if let Some(drag) = &mut self.song_drag {
            drag.at = at;
            return;
        }
        self.song_drag = Some(SongDrag { at, from: from.cloned(), folder: None });
        self.push_task(cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(TICK).await;
            if !this.update(cx, |this, cx| this.drag_tick(cx)).unwrap_or(false) {
                break;
            }
        }));
    }

    /// Whether the drag goes on
    fn drag_tick(&mut self, cx: &mut Context<Self>) -> bool {
        if !cx.has_active_drag() {
            self.song_drag = None;
            self.folders.unspring();
            cx.notify();
            return false;
        }
        let Some(drag) = &self.song_drag else { return false };
        let (at, reorders) = (drag.at, drag.from.is_some() && !self.queue_drawer());
        let edge = f32::from(hearth::px(EDGE));
        for (list, on) in [(&self.sidebar_scroll, true), (&self.scroll, reorders)] {
            let view = list.bounds();
            if on && view.contains(&at) && scroll_by(list, edge_scroll(at.y.into(), view.top().into(), view.bottom().into(), edge)) {
                cx.notify();
            }
        }
        let over = self.sidebar_row_at(at).and_then(|i| match self.sidebar_list().into_iter().nth(i.checked_sub(1)?)? {
            ListRow::Folder { path, open: false, .. } => Some(path),
            _ => None,
        });
        let since = self.song_drag.as_mut().map(|d| &mut d.folder);
        if let Some(since) = since {
            match (over, since.as_ref()) {
                (None, _) => *since = None,
                (Some(path), Some((was, at))) if path == *was => {
                    if at.elapsed() >= OPENS {
                        *since = None;
                        self.folders.spring(&path);
                        cx.notify();
                    }
                }
                (Some(path), _) => *since = Some((path, Instant::now())),
            }
        }
        true
    }

    /// The sidebar's row (0 is Liked Songs) at a point of the window
    fn sidebar_row_at(&self, at: Point<Pixels>) -> Option<usize> {
        let view = self.sidebar_scroll.bounds();
        if !view.contains(&at) {
            return None;
        }
        let (zoom, scale) = (self.frame().sidebar_zoom, hearth::zoom::scale());
        let pitch = rows_height(SIDEBAR_PITCH - SIDEBAR_GAP, 1, zoom, scale) + rows_height(SIDEBAR_GAP, 1, zoom, scale);
        Some((f32::from(at.y - view.top() - self.sidebar_scroll.offset().y) / pitch).max(0.) as usize)
    }

    /// Where the dragged songs would land among the page's rows: the gap
    /// above that row, and how far down the page's view it is. None when
    /// they'd stay where they are.
    pub fn drop_gap(&self) -> Option<(usize, Pixels)> {
        let drag = self.song_drag.as_ref()?;
        let from = drag.from.as_ref()?;
        let page = self.editable_page()?;
        let view = self.scroll.bounds();
        if page.uri != from.on.uri || !view.contains(&drag.at) || self.queue_drawer() {
            return None;
        }
        let top = self.scroll.bounds_for_item(self.rows_start)?.top() + self.scroll.offset().y;
        let pitch = rows_height(TRACK_ROW, 1, hearth::zoom::zoom(), hearth::zoom::scale());
        let n = page.tracks.len();
        // Clear of the bar over the page's top and the fade at its bottom
        let seen = (view.top() + hearth::px(UNDER_BAR) - top, view.bottom() - hearth::px(FADED) - top);
        let gap = gap_at((drag.at.y - top).into(), pitch, n, (seen.0.into(), seen.1.into()))?;
        let still = crate::playlist_edits::Lift::to_gap(n, &from.rows, gap).is_still();
        (!still).then(|| (gap, top - view.top() + px(gap as f32 * pitch)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn the_nearest_gap_takes_the_drop() {
        let all = (0., 1000.);
        assert_eq!(gap_at(0., 50., 4, all), Some(0));
        assert_eq!(gap_at(24., 50., 4, all), Some(0));
        assert_eq!(gap_at(26., 50., 4, all), Some(1));
        assert_eq!(gap_at(900., 50., 4, all), Some(4), "below the last row: the end");
        assert_eq!(gap_at(-30., 50., 4, all), Some(0), "just above the first");
        assert_eq!(gap_at(-80., 50., 4, all), None, "over the header");
        assert_eq!(gap_at(430., 50., 20, (120., 440.)), Some(8), "not one past the bottom");
        assert_eq!(gap_at(121., 50., 20, (120., 440.)), Some(3), "nor one under the bar");
        assert_eq!(gap_at(0., 50., 20, (-300., 10.)), Some(0), "only the first in sight");
    }

    #[::core::prelude::v1::test]
    fn a_list_scrolls_faster_nearer_its_edge() {
        assert_eq!(edge_scroll(300., 0., 600., 40.), 0.);
        assert_eq!(edge_scroll(600., 0., 600., 40.), FASTEST);
        assert_eq!(edge_scroll(0., 0., 600., 40.), -FASTEST);
        assert!(edge_scroll(570., 0., 600., 40.) < edge_scroll(590., 0., 600., 40.));
        assert_eq!(edge_scroll(30., 0., 60., 40.), 0., "a short list keeps a middle");
        assert_eq!(edge_scroll(0., 0., 0., 40.), 0.);
    }
}
