//! The play queue: a context (an album, a playlist, search results) played in
//! order or shuffled, with tracks the owner queued by hand ahead of it.
//!
//! Editing what's up next: [`Queue::play_now`], [`Queue::play_next`] (the
//! front of the hand-made queue), [`Queue::add_to_end`] (its back),
//! [`Queue::move_upcoming`], [`Queue::remove_upcoming`] and
//! [`Queue::clear_manual`]. Every edit is logged with its inverse, so
//! [`Queue::undo`] takes back the latest one even after playback has moved
//! on (whatever it touched that's still upcoming is put back). Positions are
//! indices into [`Queue::upcoming`]: the hand-queued tracks first, then the
//! context.

use crate::fixture::Rng;
use crate::model::Track;
use std::collections::VecDeque;
use std::sync::Arc;

/// How many edits [`Queue::undo`] can take back
const UNDO_DEPTH: usize = 100;

/// A track queued by hand; `id` tells two queued copies apart
#[derive(Clone, Debug)]
struct Queued {
    id: u64,
    track: Track,
}

/// How to take an edit back
#[derive(Clone, Debug)]
enum Inverse {
    /// Remove these hand-queued entries again
    Added(Vec<u64>),
    /// Put a hand-queued entry back at `at`
    RemovedManual { entry: Queued, at: usize },
    /// Put context track `index` back at `at` in the play order
    RemovedContext { index: usize, at: usize },
    /// Move a hand-queued entry back to `from`
    MovedManual { id: u64, from: usize },
    /// A context track was moved into the hand-made queue as `id`
    Promoted { id: u64, index: usize, at: usize },
    /// Move context track `index` back to `from` in the play order
    MovedContext { index: usize, from: usize },
    /// Put these back at the front of the hand-made queue
    Cleared(Vec<Queued>),
    /// A jump ahead: put the dropped hand-queued entries back in front, and
    /// the skipped context tracks (play-order positions `at..`) back after
    /// the current track
    Jumped { dropped: Vec<Queued>, skipped: Vec<usize>, at: usize },
    /// Several edits as one, taken back last first
    Many(Vec<Inverse>),
}

impl Inverse {
    /// Touches only the hand-made queue (so it survives a new context)
    fn manual_only(&self) -> bool {
        match self {
            Inverse::Added(_) | Inverse::RemovedManual { .. } | Inverse::MovedManual { .. } | Inverse::Cleared(_) => {
                true
            }
            Inverse::Jumped { skipped, .. } => skipped.is_empty(),
            Inverse::Many(all) => all.iter().all(Inverse::manual_only),
            Inverse::RemovedContext { .. } | Inverse::Promoted { .. } | Inverse::MovedContext { .. } => false,
        }
    }
}

#[derive(Clone, Debug)]
struct Edit {
    label: String,
    inverse: Inverse,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Repeat {
    #[default]
    Off,
    /// The whole context, from the top
    All,
    /// The current track
    One,
}

impl Repeat {
    pub fn cycle(self) -> Self {
        match self {
            Repeat::Off => Repeat::All,
            Repeat::All => Repeat::One,
            Repeat::One => Repeat::Off,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Queue {
    /// Where the context came from (an album or playlist URI), if anywhere
    pub context_uri: Option<String>,
    /// Shared: an edit never copies a long playlist
    context: Arc<Vec<Track>>,
    /// Indices into `context` in play order
    order: Vec<usize>,
    /// Position in `order` of the context's current track
    pos: usize,
    /// Queued by hand: played next, before the context resumes
    manual: VecDeque<Queued>,
    next_id: u64,
    /// Newest last
    edits: Vec<Edit>,
    current: Option<Track>,
    pub shuffle: bool,
    pub repeat: Repeat,
    seed: u64,
}

impl Queue {
    pub fn new(seed: u64) -> Self {
        Queue { seed, ..Default::default() }
    }

    pub fn current(&self) -> Option<&Track> {
        self.current.as_ref()
    }

    /// Play `tracks` from `index` (shuffled after it, when shuffle is on).
    /// Tracks queued by hand stay queued; edits to the old context can't
    /// be undone any more.
    pub fn start(&mut self, context_uri: Option<String>, tracks: Vec<Track>, index: usize) -> Option<&Track> {
        self.context_uri = context_uri;
        self.context = Arc::new(tracks);
        self.edits.retain(|e| e.inverse.manual_only());
        let index = index.min(self.context.len().saturating_sub(1));
        self.order = (0..self.context.len()).collect();
        self.pos = index;
        if self.shuffle {
            self.reshuffle(index);
        }
        self.current = self.context.get(index).cloned();
        self.current.as_ref()
    }

    /// Put `first` at the head of the order and shuffle the rest behind it
    fn reshuffle(&mut self, first: usize) {
        self.seed = self.seed.wrapping_add(1);
        let mut rng = Rng::new(self.seed);
        let mut rest: Vec<usize> = (0..self.context.len()).filter(|&i| i != first).collect();
        for i in (1..rest.len()).rev() {
            rest.swap(i, rng.below(i + 1));
        }
        self.order = std::iter::once(first).chain(rest).filter(|&i| i < self.context.len()).collect();
        self.pos = 0;
    }

    pub fn set_shuffle(&mut self, on: bool) {
        if on == self.shuffle {
            return;
        }
        self.shuffle = on;
        let at = self.order.get(self.pos).copied().unwrap_or(0);
        if on {
            self.reshuffle(at);
        } else {
            self.order = (0..self.context.len()).collect();
            self.pos = at;
        }
    }

    /// Queue a track by hand, after any others queued by hand
    pub fn enqueue(&mut self, track: Track) {
        self.add_to_end(vec![track]);
    }

    fn queued(&mut self, track: Track) -> Queued {
        self.next_id += 1;
        Queued { id: self.next_id, track }
    }

    fn log(&mut self, label: String, inverse: Inverse) {
        self.edits.push(Edit { label, inverse });
        if self.edits.len() > UNDO_DEPTH {
            self.edits.remove(0);
        }
    }

    fn label(what: &str, tracks: &[Track]) -> String {
        match tracks {
            [one] => format!("{what} “{}”", one.name),
            many => format!("{what} {} tracks", many.len()),
        }
    }

    /// Add to the back of the hand-made queue (in order)
    pub fn add_to_end(&mut self, tracks: Vec<Track>) {
        if tracks.is_empty() {
            return;
        }
        let label = Self::label("Add", &tracks);
        let entries: Vec<Queued> = tracks.into_iter().map(|t| self.queued(t)).collect();
        let ids = entries.iter().map(|e| e.id).collect();
        self.manual.extend(entries);
        self.log(label, Inverse::Added(ids));
    }

    /// Play right after the current track, ahead of everything queued
    pub fn play_next(&mut self, tracks: Vec<Track>) {
        if tracks.is_empty() {
            return;
        }
        let label = Self::label("Play next", &tracks);
        let entries: Vec<Queued> = tracks.into_iter().map(|t| self.queued(t)).collect();
        let ids = entries.iter().map(|e| e.id).collect();
        for e in entries.into_iter().rev() {
            self.manual.push_front(e);
        }
        self.log(label, Inverse::Added(ids));
    }

    /// Play the first now and the rest right after it; the context picks
    /// up where it was afterwards. Changes the current track, so it's not
    /// an undoable edit (Previous goes back in the context).
    pub fn play_now(&mut self, tracks: Vec<Track>) -> Option<&Track> {
        if tracks.is_empty() {
            return self.current.as_ref();
        }
        let entries: Vec<Queued> = tracks.into_iter().map(|t| self.queued(t)).collect();
        for e in entries.into_iter().rev() {
            self.manual.push_front(e);
        }
        let first = self.manual.pop_front().map(|e| e.track);
        self.current = first;
        self.current.as_ref()
    }

    /// The play-order position of the context track at `index` in
    /// [`Self::upcoming`] (`None` for hand-queued tracks, and for tracks
    /// only upcoming because repeat wraps around)
    fn order_slot(&self, index: usize) -> Option<usize> {
        let k = index.checked_sub(self.manual.len())?;
        let at = self.pos + 1 + k;
        (at < self.order.len()).then_some(at)
    }

    /// Move the upcoming track at `from` to `to` (indices into
    /// [`Self::upcoming`]). A context track moved into the hand-made part
    /// becomes queued by hand; a hand-queued one stays in the hand-made
    /// part. False when nothing moved.
    pub fn move_upcoming(&mut self, from: usize, to: usize) -> bool {
        let m = self.manual.len();
        if from == to {
            return false;
        }
        if from < m {
            let to = to.min(m - 1);
            if to == from {
                return false;
            }
            let entry = self.manual.remove(from).expect("checked");
            let label = format!("Move “{}”", entry.track.name);
            let id = entry.id;
            self.manual.insert(to, entry);
            self.log(label, Inverse::MovedManual { id, from });
            return true;
        }
        let Some(at) = self.order_slot(from) else { return false };
        let index = self.order[at];
        let label = format!("Move “{}”", self.context[index].name);
        if to <= m {
            // Into the hand-made queue
            self.order.remove(at);
            let entry = self.queued(self.context[index].clone());
            let id = entry.id;
            self.manual.insert(to, entry);
            self.log(label, Inverse::Promoted { id, index, at });
            return true;
        }
        let Some(dest) = self.order_slot(to) else { return false };
        self.order.remove(at);
        self.order.insert(dest, index);
        self.log(label, Inverse::MovedContext { index, from: at });
        true
    }

    /// Take the upcoming track at `index` out (a context track is skipped
    /// this time round, not removed from its playlist)
    pub fn remove_upcoming(&mut self, index: usize) -> Option<Track> {
        if index < self.manual.len() {
            let entry = self.manual.remove(index)?;
            let track = entry.track.clone();
            self.log(format!("Remove “{}”", track.name), Inverse::RemovedManual { entry, at: index });
            return Some(track);
        }
        let at = self.order_slot(index)?;
        let i = self.order.remove(at);
        let track = self.context[i].clone();
        self.log(format!("Remove “{}”", track.name), Inverse::RemovedContext { index: i, at });
        Some(track)
    }

    /// Take several upcoming tracks out as one edit (indices into
    /// [`Self::upcoming`], any order; repeats and wrapped context tracks are
    /// ignored). Returns what was removed, in queue order.
    pub fn remove_upcoming_many(&mut self, indices: &[usize]) -> Vec<Track> {
        let mut indices = indices.to_vec();
        indices.sort_unstable();
        indices.dedup();
        let mut removed = Vec::new();
        let mut inverses = Vec::new();
        // From the back, so the indices still to go stay valid
        for &index in indices.iter().rev() {
            if index < self.manual.len() {
                let entry = self.manual.remove(index).expect("checked");
                removed.push(entry.track.clone());
                inverses.push(Inverse::RemovedManual { entry, at: index });
            } else if let Some(at) = self.order_slot(index) {
                let i = self.order.remove(at);
                removed.push(self.context[i].clone());
                inverses.push(Inverse::RemovedContext { index: i, at });
            }
        }
        removed.reverse();
        match removed.len() {
            0 => {}
            1 => {
                let label = format!("Remove “{}”", removed[0].name);
                self.log(label, inverses.pop().expect("one"));
            }
            n => self.log(format!("Remove {n} tracks"), Inverse::Many(inverses)),
        }
        removed
    }

    /// Play the upcoming track at `index` now, dropping the ones before it
    /// the way Next would. Undo puts the dropped tracks back after the
    /// current one (it doesn't change what's playing). `None` when there's
    /// no such track (or it's only upcoming because repeat wraps around).
    pub fn jump(&mut self, index: usize) -> Option<&Track> {
        let m = self.manual.len();
        let (dropped, skipped, at, track) = if index < m {
            let dropped: Vec<Queued> = self.manual.drain(..index).collect();
            let entry = self.manual.pop_front().expect("checked");
            (dropped, Vec::new(), self.pos + 1, entry.track)
        } else {
            let slot = self.order_slot(index)?;
            let dropped: Vec<Queued> = self.manual.drain(..).collect();
            let at = self.pos + 1;
            let skipped = self.order[at..slot].to_vec();
            self.pos = slot;
            (dropped, skipped, at, self.context[self.order[slot]].clone())
        };
        if !dropped.is_empty() || !skipped.is_empty() {
            let label = format!("Skip to “{}”", track.name);
            self.log(label, Inverse::Jumped { dropped, skipped, at });
        }
        self.current = Some(track);
        self.current.as_ref()
    }

    /// Empty the hand-made queue (the context plays on)
    pub fn clear_manual(&mut self) {
        if self.manual.is_empty() {
            return;
        }
        let entries: Vec<Queued> = self.manual.drain(..).collect();
        self.log(format!("Clear {} queued", entries.len()), Inverse::Cleared(entries));
    }

    /// What [`Self::undo`] would take back
    pub fn undo_label(&self) -> Option<&str> {
        self.edits.last().map(|e| e.label.as_str())
    }

    /// Take back the latest edit; returns what it was
    pub fn undo(&mut self) -> Option<String> {
        let edit = self.edits.pop()?;
        self.apply(edit.inverse);
        Some(edit.label)
    }

    fn apply(&mut self, inverse: Inverse) {
        let manual_at = |q: &Queue, id: u64| q.manual.iter().position(|e| e.id == id);
        // Context positions must stay ahead of the current track
        let upcoming_at = |q: &Queue, at: usize| at.clamp(q.pos + 1, q.order.len().max(q.pos + 1)).min(q.order.len());
        match inverse {
            Inverse::Added(ids) => self.manual.retain(|e| !ids.contains(&e.id)),
            Inverse::RemovedManual { entry, at } => {
                let at = at.min(self.manual.len());
                self.manual.insert(at, entry);
            }
            Inverse::RemovedContext { index, at } => {
                let at = upcoming_at(self, at);
                self.order.insert(at, index);
            }
            Inverse::MovedManual { id, from } => {
                if let Some(now) = manual_at(self, id) {
                    let entry = self.manual.remove(now).expect("found");
                    self.manual.insert(from.min(self.manual.len()), entry);
                }
            }
            Inverse::Promoted { id, index, at } => {
                // Only if it hasn't been played (or removed) since
                if let Some(now) = manual_at(self, id) {
                    self.manual.remove(now);
                    let at = upcoming_at(self, at);
                    self.order.insert(at, index);
                }
            }
            Inverse::MovedContext { index, from } => {
                let upcoming = self.pos + 1..self.order.len();
                if let Some(now) = self.order[upcoming.clone()].iter().position(|&i| i == index).map(|p| p + upcoming.start) {
                    self.order.remove(now);
                    let at = upcoming_at(self, from);
                    self.order.insert(at, index);
                }
            }
            Inverse::Cleared(entries) => {
                for e in entries.into_iter().rev() {
                    self.manual.push_front(e);
                }
            }
            Inverse::Jumped { dropped, skipped, at } => {
                for e in dropped.into_iter().rev() {
                    self.manual.push_front(e);
                }
                let n = skipped.len();
                // Only while they're still where the jump left them (behind
                // the current track; a shuffle toggle reorders everything)
                if n > 0 && at + n <= self.pos && self.order[at..at + n] == skipped[..] {
                    self.order.drain(at..at + n);
                    self.pos -= n;
                    let next = self.pos + 1;
                    self.order.splice(next..next, skipped);
                }
            }
            Inverse::Many(inverses) => {
                for inverse in inverses.into_iter().rev() {
                    self.apply(inverse);
                }
            }
        }
    }

    /// Move on. `auto` is true when the last track ended by itself (repeat-one
    /// replays it then; a press of Next skips anyway). `None` at the end.
    pub fn advance(&mut self, auto: bool) -> Option<&Track> {
        if auto && self.repeat == Repeat::One && self.current.is_some() {
            return self.current.as_ref();
        }
        if let Some(e) = self.manual.pop_front() {
            self.current = Some(e.track);
            return self.current.as_ref();
        }
        if self.pos + 1 < self.order.len() {
            self.pos += 1;
        } else if self.repeat != Repeat::Off && !self.order.is_empty() {
            self.pos = 0;
        } else {
            self.current = None;
            return None;
        }
        self.current = self.context.get(self.order[self.pos]).cloned();
        self.current.as_ref()
    }

    /// Back one in the context (the first track stays first)
    pub fn back(&mut self) -> Option<&Track> {
        if self.pos > 0 {
            self.pos -= 1;
        } else if self.repeat == Repeat::All && !self.order.is_empty() {
            self.pos = self.order.len() - 1;
        }
        self.current = self.order.get(self.pos).and_then(|&i| self.context.get(i)).cloned();
        self.current.as_ref()
    }

    /// What plays next, in order: tracks queued by hand, then the context
    pub fn upcoming(&self, limit: usize) -> Vec<Track> {
        let mut out: Vec<Track> = self.manual.iter().take(limit).map(|e| e.track.clone()).collect();
        let mut i = self.pos + 1;
        let mut wrapped = false;
        while out.len() < limit && !self.order.is_empty() {
            if i >= self.order.len() {
                if self.repeat == Repeat::Off || wrapped {
                    break;
                }
                i = 0;
                wrapped = true;
            }
            if wrapped && i >= self.pos {
                break;
            }
            out.push(self.context[self.order[i]].clone());
            i += 1;
        }
        out
    }

    /// How many were queued by hand (the first entries of [`Self::upcoming`])
    pub fn manual_len(&self) -> usize {
        self.manual.len()
    }

    /// The next track, for preloading
    pub fn peek_next(&self) -> Option<Track> {
        if self.repeat == Repeat::One {
            return self.current.clone();
        }
        self.upcoming(1).into_iter().next()
    }

    pub fn clear(&mut self) {
        let (shuffle, repeat, seed, next_id) = (self.shuffle, self.repeat, self.seed, self.next_id);
        *self = Queue { shuffle, repeat, seed, next_id, ..Default::default() };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{AlbumRef, Art};

    fn tracks(n: usize) -> Vec<Track> {
        (0..n)
            .map(|i| Track {
                uri: format!("spotify:track:{i}"),
                name: format!("T{i}"),
                artists: vec![],
                album: AlbumRef { uri: String::new(), name: String::new(), art: Art::None },
                duration_ms: 1000,
                explicit: false,
                track_number: i as u32 + 1,
                disc_number: 1,
                playable: true,
            })
            .collect()
    }

    fn name(t: Option<&Track>) -> Option<String> {
        t.map(|t| t.name.clone())
    }

    #[test]
    fn plays_in_order_and_stops_at_the_end() {
        let mut q = Queue::new(1);
        assert_eq!(name(q.start(None, tracks(3), 1)), Some("T1".into()));
        assert_eq!(q.upcoming(10).len(), 1);
        assert_eq!(name(q.advance(true)), Some("T2".into()));
        assert_eq!(q.advance(true), None);
        assert!(q.current().is_none());
    }

    #[test]
    fn back_stays_at_the_top() {
        let mut q = Queue::new(1);
        q.start(None, tracks(3), 1);
        assert_eq!(name(q.back()), Some("T0".into()));
        assert_eq!(name(q.back()), Some("T0".into()));
    }

    #[test]
    fn repeat_modes() {
        let mut q = Queue::new(1);
        q.start(None, tracks(2), 1);
        q.repeat = Repeat::One;
        assert_eq!(name(q.advance(true)), Some("T1".into()));
        // Next skips even on repeat-one; repeat-one wraps like repeat-all
        assert_eq!(name(q.advance(false)), Some("T0".into()));
        q.repeat = Repeat::All;
        q.advance(false);
        assert_eq!(name(q.advance(true)), Some("T0".into()));
        assert_eq!(q.upcoming(5).iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), vec!["T1"]);
        assert_eq!(Repeat::Off.cycle().cycle().cycle(), Repeat::Off);
    }

    #[test]
    fn manual_queue_goes_first() {
        let mut q = Queue::new(1);
        q.start(None, tracks(3), 0);
        let extra = tracks(10).pop().unwrap();
        q.enqueue(extra);
        assert_eq!(q.manual_len(), 1);
        let up: Vec<_> = q.upcoming(10).into_iter().map(|t| t.name).collect();
        assert_eq!(up, vec!["T9", "T1", "T2"]);
        assert_eq!(name(q.advance(false)), Some("T9".into()));
        // The context resumes where it was
        assert_eq!(name(q.advance(false)), Some("T1".into()));
    }

    #[test]
    fn shuffle_keeps_the_current_track_and_covers_everything() {
        let mut q = Queue::new(7);
        q.shuffle = true;
        q.start(None, tracks(20), 5);
        assert_eq!(name(q.current()), Some("T5".into()));
        let mut seen: Vec<String> = q.upcoming(100).into_iter().map(|t| t.name).collect();
        assert_eq!(seen.len(), 19);
        assert!(!seen.contains(&"T5".to_string()));
        seen.sort();
        seen.dedup();
        assert_eq!(seen.len(), 19);
        // Not just the original order
        let in_order: Vec<String> = (6..20).map(|i| format!("T{i}")).collect();
        assert_ne!(q.upcoming(14).into_iter().map(|t| t.name).collect::<Vec<_>>(), in_order);
        // Turning it off resumes the album order after the current track
        q.set_shuffle(false);
        assert_eq!(name(q.current()), Some("T5".into()));
        assert_eq!(q.upcoming(1)[0].name, "T6");
    }

    fn up(q: &Queue) -> Vec<String> {
        q.upcoming(100).into_iter().map(|t| t.name).collect()
    }

    fn extra(names: &[&str]) -> Vec<Track> {
        let mut t = tracks(names.len());
        for (t, n) in t.iter_mut().zip(names) {
            t.name = n.to_string();
            t.uri = format!("spotify:track:{n}");
        }
        t
    }

    #[test]
    fn play_next_goes_in_front_and_add_goes_behind() {
        let mut q = Queue::new(1);
        q.start(None, tracks(3), 0);
        q.add_to_end(extra(&["A", "B"]));
        q.play_next(extra(&["X", "Y"]));
        assert_eq!(up(&q), ["X", "Y", "A", "B", "T1", "T2"]);
        assert_eq!(q.manual_len(), 4);
        assert_eq!(q.undo_label(), Some("Play next 2 tracks"));
        assert_eq!(q.undo().as_deref(), Some("Play next 2 tracks"));
        assert_eq!(up(&q), ["A", "B", "T1", "T2"]);
        assert_eq!(q.undo().as_deref(), Some("Add 2 tracks"));
        assert_eq!(up(&q), ["T1", "T2"]);
        assert_eq!(q.undo(), None);
    }

    #[test]
    fn play_now_keeps_the_context_place() {
        let mut q = Queue::new(1);
        q.start(None, tracks(4), 1);
        q.enqueue(extra(&["A"]).remove(0));
        assert_eq!(name(q.play_now(extra(&["X", "Y"]))), Some("X".into()));
        assert_eq!(up(&q), ["Y", "A", "T2", "T3"]);
        q.advance(false);
        q.advance(false);
        assert_eq!(name(q.advance(false)), Some("T2".into()));
    }

    #[test]
    fn reorder_within_and_into_the_manual_queue() {
        let mut q = Queue::new(1);
        q.start(None, tracks(5), 0);
        q.add_to_end(extra(&["A", "B", "C"]));
        assert!(q.move_upcoming(2, 0));
        assert_eq!(up(&q), ["C", "A", "B", "T1", "T2", "T3", "T4"]);
        // A hand-queued track can't be moved down into the context
        assert!(q.move_upcoming(0, 6));
        assert_eq!(up(&q), ["A", "B", "C", "T1", "T2", "T3", "T4"]);
        // A context track moved up becomes queued by hand
        assert!(q.move_upcoming(5, 1));
        assert_eq!(up(&q), ["A", "T3", "B", "C", "T1", "T2", "T4"]);
        assert_eq!(q.manual_len(), 4);
        // Within the context
        assert!(q.move_upcoming(6, 4));
        assert_eq!(up(&q), ["A", "T3", "B", "C", "T4", "T1", "T2"]);
        assert!(!q.move_upcoming(3, 3));
        assert!(!q.move_upcoming(40, 0));
        // Undo, newest first, back to the start
        q.undo();
        assert_eq!(up(&q), ["A", "T3", "B", "C", "T1", "T2", "T4"]);
        q.undo();
        assert_eq!(up(&q), ["A", "B", "C", "T1", "T2", "T3", "T4"]);
        q.undo();
        q.undo();
        assert_eq!(up(&q), ["A", "B", "C", "T1", "T2", "T3", "T4"]);
    }

    #[test]
    fn remove_and_clear_undo() {
        let mut q = Queue::new(1);
        q.start(None, tracks(4), 0);
        q.add_to_end(extra(&["A", "B"]));
        assert_eq!(q.remove_upcoming(0).map(|t| t.name), Some("A".into()));
        assert_eq!(q.remove_upcoming(2).map(|t| t.name), Some("T2".into()));
        assert_eq!(up(&q), ["B", "T1", "T3"]);
        assert!(q.remove_upcoming(9).is_none());
        q.clear_manual();
        assert_eq!(up(&q), ["T1", "T3"]);
        assert_eq!(q.undo_label(), Some("Clear 1 queued"));
        q.undo();
        assert_eq!(up(&q), ["B", "T1", "T3"]);
        q.undo();
        assert_eq!(up(&q), ["B", "T1", "T2", "T3"]);
        q.undo();
        assert_eq!(up(&q), ["A", "B", "T1", "T2", "T3"]);
    }

    #[test]
    fn undo_after_playback_moved_on() {
        let mut q = Queue::new(1);
        q.start(None, tracks(6), 0);
        // Skip T1, then play past where it was: undo puts it next, not behind
        q.remove_upcoming(0);
        q.advance(false);
        q.advance(false);
        assert_eq!(name(q.current()), Some("T3".into()));
        q.undo();
        assert_eq!(up(&q), ["T1", "T4", "T5"]);
        // An added track that already played isn't brought back
        q.enqueue(extra(&["A"]).remove(0));
        q.advance(false);
        assert_eq!(name(q.current()), Some("A".into()));
        q.undo();
        assert_eq!(up(&q), ["T1", "T4", "T5"]);
    }

    #[test]
    fn a_new_context_keeps_the_manual_queue_and_its_undo() {
        let mut q = Queue::new(1);
        q.start(None, tracks(3), 0);
        q.remove_upcoming(0);
        q.enqueue(extra(&["A"]).remove(0));
        q.start(None, tracks(2), 0);
        assert_eq!(up(&q), ["A", "T1"]);
        assert_eq!(q.undo().as_deref(), Some("Add “A”"));
        // The context edit went with the old context
        assert_eq!(q.undo(), None);
        assert_eq!(up(&q), ["T1"]);
    }

    #[test]
    fn undo_depth_is_capped() {
        let mut q = Queue::new(1);
        for _ in 0..UNDO_DEPTH + 10 {
            q.enqueue(extra(&["A"]).remove(0));
        }
        let mut n = 0;
        while q.undo().is_some() {
            n += 1;
        }
        assert_eq!(n, UNDO_DEPTH);
        assert_eq!(q.manual_len(), 10);
    }

    #[test]
    fn remove_many_is_one_edit() {
        let mut q = Queue::new(1);
        q.start(None, tracks(5), 0);
        q.add_to_end(extra(&["A", "B", "C"]));
        let gone: Vec<String> = q.remove_upcoming_many(&[5, 0, 2, 2, 99]).into_iter().map(|t| t.name).collect();
        assert_eq!(gone, ["A", "C", "T3"]);
        assert_eq!(up(&q), ["B", "T1", "T2", "T4"]);
        assert_eq!(q.undo_label(), Some("Remove 3 tracks"));
        q.undo();
        assert_eq!(up(&q), ["A", "B", "C", "T1", "T2", "T3", "T4"]);
        assert_eq!(q.undo_label(), Some("Add 3 tracks"));
        // One track reads like a single remove; none logs nothing
        q.remove_upcoming_many(&[1]);
        assert_eq!(q.undo_label(), Some("Remove “B”"));
        q.remove_upcoming_many(&[]);
        assert_eq!(q.undo_label(), Some("Remove “B”"));
    }

    #[test]
    fn jump_into_the_manual_queue_and_undo() {
        let mut q = Queue::new(1);
        q.start(None, tracks(3), 0);
        q.add_to_end(extra(&["A", "B", "C"]));
        assert_eq!(name(q.jump(2)), Some("C".into()));
        assert_eq!(up(&q), ["T1", "T2"]);
        assert_eq!(q.undo().as_deref(), Some("Skip to “C”"));
        assert_eq!(name(q.current()), Some("C".into()), "undo doesn't change what's playing");
        assert_eq!(up(&q), ["A", "B", "T1", "T2"]);
        // The next one in line: nothing skipped, nothing to undo
        let before = q.undo_label().map(str::to_string);
        assert_eq!(name(q.jump(0)), Some("A".into()));
        assert_eq!(q.undo_label().map(str::to_string), before);
    }

    #[test]
    fn jump_into_the_context_and_undo() {
        let mut q = Queue::new(1);
        q.start(None, tracks(6), 0);
        q.enqueue(extra(&["A"]).remove(0));
        assert_eq!(name(q.jump(3)), Some("T3".into()));
        assert_eq!(up(&q), ["T4", "T5"]);
        q.undo();
        assert_eq!(name(q.current()), Some("T3".into()));
        assert_eq!(up(&q), ["A", "T1", "T2", "T4", "T5"]);
        q.advance(false);
        assert_eq!(name(q.advance(false)), Some("T1".into()));
        assert!(q.jump(40).is_none());
    }

    #[test]
    fn undo_a_jump_after_playing_on() {
        let mut q = Queue::new(1);
        q.start(None, tracks(6), 0);
        q.jump(2);
        q.advance(true);
        assert_eq!(name(q.current()), Some("T4".into()));
        q.undo();
        assert_eq!(up(&q), ["T1", "T2", "T5"]);
        // Shuffle reordered everything: the skipped tracks aren't put back
        let mut q = Queue::new(1);
        q.start(None, tracks(6), 0);
        q.jump(2);
        q.set_shuffle(true);
        let before = up(&q);
        q.undo();
        assert_eq!(up(&q), before);
    }
}
