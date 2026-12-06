//! The play queue: a context (an album, a playlist, search results) played in
//! order or shuffled, with tracks the owner queued by hand ahead of it.

use crate::fixture::Rng;
use crate::model::Track;
use std::collections::VecDeque;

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

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Queue {
    /// Where the context came from (an album or playlist URI), if anywhere
    pub context_uri: Option<String>,
    context: Vec<Track>,
    /// Indices into `context` in play order
    order: Vec<usize>,
    /// Position in `order` of the context's current track
    pos: usize,
    /// Queued by hand: played next, before the context resumes
    manual: VecDeque<Track>,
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

    /// Play `tracks` from `index` (shuffled after it, when shuffle is on)
    pub fn start(&mut self, context_uri: Option<String>, tracks: Vec<Track>, index: usize) -> Option<&Track> {
        self.context_uri = context_uri;
        self.context = tracks;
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

    /// Undo put this snapshot back: take shuffle and repeat from the queue
    /// it replaces (`live`). When the edit left the context's rows as they
    /// were, the live play order comes too, so the songs shown don't
    /// reshuffle; an edit to the context's rows gets them back in a fresh
    /// order instead.
    pub fn keep_modes_of(&mut self, live: &Queue) {
        self.repeat = live.repeat;
        let rows = |q: &Queue| {
            let mut o = q.order.clone();
            o.sort_unstable();
            o
        };
        if self.context == live.context && self.pos < self.order.len() && rows(self) == rows(live) {
            self.order = live.order.clone();
            self.pos = live.pos;
            self.seed = live.seed;
            self.shuffle = live.shuffle;
        } else if self.shuffle != live.shuffle {
            self.set_shuffle(live.shuffle);
        }
    }

    /// Queue a track by hand, after any others queued by hand
    pub fn enqueue(&mut self, track: Track) {
        self.manual.push_back(track);
    }

    /// "Add to queue": these go to the back of the hand-made queue, in order
    pub fn add_to_queue(&mut self, tracks: Vec<Track>) {
        self.manual.extend(tracks);
    }

    /// "Play next": these go to the very front, in order
    pub fn play_next(&mut self, tracks: Vec<Track>) {
        for t in tracks.into_iter().rev() {
            self.manual.push_front(t);
        }
    }

    /// How many entries [`Self::upcoming`] can address without wrapping
    /// How many of [`Self::upcoming`]'s entries edits reach: the rest are
    /// repeat's wrap back to the start, which can be played but not moved
    pub fn upcoming_len(&self) -> usize {
        self.manual.len() + self.order.len().saturating_sub(self.pos + 1)
    }

    /// Take out the `i`th upcoming track (as [`Self::upcoming`] lists them)
    pub fn remove(&mut self, i: usize) -> Option<Track> {
        let m = self.manual.len();
        if i < m {
            return self.manual.remove(i);
        }
        let j = self.pos + 1 + (i - m);
        if j < self.order.len() {
            let ix = self.order.remove(j);
            return self.context.get(ix).cloned();
        }
        None
    }

    /// Take out several upcoming tracks (indices as [`Self::upcoming`] lists them)
    pub fn remove_many(&mut self, mut indices: Vec<usize>) {
        indices.sort_unstable();
        indices.dedup();
        for i in indices.into_iter().rev() {
            self.remove(i);
        }
    }

    /// Queue `tracks` by hand at `at` in the hand-made queue (clamped to
    /// its end), in order: a drop between two queued songs
    pub fn insert_manual(&mut self, at: usize, tracks: Vec<Track>) {
        let at = at.min(self.manual.len());
        for (k, t) in tracks.into_iter().enumerate() {
            self.manual.insert(at + k, t);
        }
    }

    /// Lift several upcoming tracks out (indices as [`Self::upcoming`] lists
    /// them) and put them, in their order, at `to` in the hand-made queue
    /// (clamped to its end, counted after they're lifted). Songs from the
    /// album or playlist join the hand-made queue, so Clear takes them too.
    pub fn move_many_to_manual(&mut self, mut from: Vec<usize>, to: usize) {
        from.sort_unstable();
        from.dedup();
        let mut lifted: Vec<Track> = from.into_iter().rev().filter_map(|i| self.remove(i)).collect();
        lifted.reverse();
        self.insert_manual(to, lifted);
    }

    /// Move the upcoming track at `from` so it ends up at `to` (both as
    /// [`Self::upcoming`] lists them)
    pub fn move_upcoming(&mut self, from: usize, to: usize) {
        if from == to || from >= self.upcoming_len() {
            return;
        }
        let from_manual = from < self.manual.len();
        let Some(track) = self.remove(from) else { return };
        let m = self.manual.len();
        if to < m || (to == m && from_manual) {
            self.manual.insert(to, track);
            return;
        }
        // Into the context's order (the track joins the context if it came
        // from the hand-made queue)
        self.context.push(track);
        let j = (self.pos + 1 + (to - m)).min(self.order.len());
        self.order.insert(j, self.context.len() - 1);
    }

    /// "Clear": everything queued by hand, and the rest of the context
    pub fn clear_upcoming(&mut self) {
        self.manual.clear();
        self.order.truncate(self.pos + 1);
    }

    /// "Clear" on "Next in queue": only what was queued by hand; the album
    /// or playlist plays on
    pub fn clear_manual(&mut self) {
        self.manual.clear();
    }

    /// Move on. `auto` is true when the last track ended by itself (repeat-one
    /// replays it then; a press of Next skips anyway). `None` at the end.
    pub fn advance(&mut self, auto: bool) -> Option<&Track> {
        if auto && self.repeat == Repeat::One && self.current.is_some() {
            return self.current.as_ref();
        }
        if let Some(t) = self.manual.pop_front() {
            self.current = Some(t);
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
        let mut out: Vec<Track> = self.manual.iter().take(limit).cloned().collect();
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
        let (shuffle, repeat, seed) = (self.shuffle, self.repeat, self.seed);
        *self = Queue { shuffle, repeat, seed, ..Default::default() };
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
                album: AlbumRef { uri: String::new(), name: String::new(), art: Art::None, artists: Vec::new() },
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

    fn names(q: &Queue) -> Vec<String> {
        q.upcoming(100).into_iter().map(|t| t.name).collect()
    }

    #[test]
    fn front_and_back() {
        let mut q = Queue::new(1);
        q.start(None, tracks(3), 0);
        let extra = tracks(12);
        q.add_to_queue(vec![extra[10].clone()]);
        q.play_next(vec![extra[8].clone(), extra[9].clone()]);
        q.add_to_queue(vec![extra[11].clone()]);
        assert_eq!(names(&q), vec!["T8", "T9", "T10", "T11", "T1", "T2"]);
        assert_eq!(q.manual_len(), 4);
    }

    #[test]
    fn remove_move_and_clear() {
        let mut q = Queue::new(1);
        q.start(None, tracks(5), 0);
        let extra = tracks(12);
        q.add_to_queue(vec![extra[10].clone(), extra[11].clone()]);
        // [T10 T11 | T1 T2 T3 T4]
        assert_eq!(q.remove(1).map(|t| t.name), Some("T11".into()));
        assert_eq!(q.remove(2).map(|t| t.name), Some("T2".into()));
        assert_eq!(names(&q), vec!["T10", "T1", "T3", "T4"]);
        // A context track to the front becomes next
        q.move_upcoming(3, 0);
        assert_eq!(names(&q), vec!["T4", "T10", "T1", "T3"]);
        // Within the context
        q.move_upcoming(3, 2);
        assert_eq!(names(&q), vec!["T4", "T10", "T3", "T1"]);
        // A hand-queued track down into the context
        q.move_upcoming(0, 3);
        assert_eq!(names(&q), vec!["T10", "T3", "T1", "T4"]);
        q.remove_many(vec![0, 2]);
        assert_eq!(names(&q), vec!["T3", "T4"]);
        q.clear_upcoming();
        assert!(q.upcoming(10).is_empty());
        assert_eq!(name(q.current()), Some("T0".into()));
        assert_eq!(q.advance(true), None);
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

    #[test]
    fn several_moves_and_a_mid_queue_insert_keep_order() {
        let mut q = Queue::new(1);
        q.start(None, tracks(6), 0);
        q.add_to_queue(vec![tracks(9)[7].clone(), tracks(9)[8].clone()]);
        let names = |q: &Queue| q.upcoming(10).iter().map(|t| t.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&q), ["T7", "T8", "T1", "T2", "T3", "T4", "T5"]);
        // A drop between T7 and T8
        q.insert_manual(1, vec![tracks(1)[0].clone()]);
        assert_eq!(names(&q), ["T7", "T0", "T8", "T1", "T2", "T3", "T4", "T5"]);
        // ⇧↩ on T7 and T2: to the end of "Next in queue", in their order
        q.move_many_to_manual(vec![4, 0], usize::MAX);
        assert_eq!(names(&q), ["T0", "T8", "T7", "T2", "T1", "T3", "T4", "T5"]);
        assert_eq!(q.manual_len(), 4, "T2 joined the hand-made queue");
        // ⌥↩ on T1 and T5: to the very front, in their order
        q.move_many_to_manual(vec![7, 4], 0);
        assert_eq!(names(&q), ["T1", "T5", "T0", "T8", "T7", "T2", "T3", "T4"]);
        q.clear_manual();
        assert_eq!(names(&q), ["T3", "T4"]);
    }
}
