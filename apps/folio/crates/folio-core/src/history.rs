//! Back and forward through the places the reader jumped from (⌘[ and ⌘], the mouse's side
//! buttons), like a browser: a jump (a link, an outline entry, a thumbnail, Go to Page) records
//! where the reader was; going back returns there and makes the place left a step forward.
//! Scrolling is not a jump: it records nothing, but going back from a scrolled-to place still
//! returns to the last place jumped from.

use crate::layout::Anchor;

/// Two places closer than this (in pages) count as the same place
const SAME: f64 = 0.25;

#[derive(Clone, Debug)]
pub struct History {
    back: Vec<Anchor>,
    forward: Vec<Anchor>,
    cap: usize,
}

impl Default for History {
    fn default() -> Self {
        History::new(100)
    }
}

fn same(a: Anchor, b: Anchor) -> bool {
    ((a.page as f64 + a.frac) - (b.page as f64 + b.frac)).abs() < SAME
}

impl History {
    /// Keeps at most `cap` places back (the oldest go first)
    pub fn new(cap: usize) -> History {
        History { back: Vec::new(), forward: Vec::new(), cap: cap.max(1) }
    }

    /// The reader is about to jump from `from` to `to`: remember `from`, and forget the places
    /// forward (a new branch). A jump to where the reader already is records nothing.
    pub fn jump(&mut self, from: Anchor, to: Anchor) {
        if same(from, to) {
            return;
        }
        self.forward.clear();
        if self.back.last().is_some_and(|&b| same(b, from)) {
            return;
        }
        self.back.push(from);
        if self.back.len() > self.cap {
            self.back.remove(0);
        }
    }

    /// Where to go back to from `here`, if anywhere (`here` becomes a step forward). A place the
    /// reader is already at is skipped.
    pub fn back(&mut self, here: Anchor) -> Option<Anchor> {
        while let Some(to) = self.back.pop() {
            if !same(to, here) {
                self.forward.push(here);
                return Some(to);
            }
        }
        None
    }

    /// Where to go forward to from `here`, if anywhere (`here` becomes a step back)
    pub fn forward(&mut self, here: Anchor) -> Option<Anchor> {
        while let Some(to) = self.forward.pop() {
            if !same(to, here) {
                self.back.push(here);
                return Some(to);
            }
        }
        None
    }

    pub fn can_go_back(&self) -> bool {
        !self.back.is_empty()
    }

    pub fn can_go_forward(&self) -> bool {
        !self.forward.is_empty()
    }

    pub fn clear(&mut self) {
        self.back.clear();
        self.forward.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(page: usize) -> Anchor {
        Anchor { page, frac: 0. }
    }

    #[test]
    fn back_returns_to_where_the_jump_began_and_forward_undoes_it() {
        let mut h = History::default();
        h.jump(at(1), at(40));
        h.jump(at(40), at(7));
        assert_eq!(h.back(at(7)), Some(at(40)));
        assert_eq!(h.back(at(40)), Some(at(1)));
        assert_eq!(h.back(at(1)), None);
        assert_eq!(h.forward(at(1)), Some(at(40)));
        assert_eq!(h.forward(at(40)), Some(at(7)));
        assert_eq!(h.forward(at(7)), None);
    }

    #[test]
    fn going_back_from_where_the_reader_scrolled_to_remembers_that_place_forward() {
        let mut h = History::default();
        h.jump(at(1), at(40));
        // Scrolled on from 40 to 45: back goes to 1, and forward comes back to 45
        assert_eq!(h.back(at(45)), Some(at(1)));
        assert_eq!(h.forward(at(1)), Some(at(45)));
    }

    #[test]
    fn a_new_jump_forgets_the_places_forward() {
        let mut h = History::default();
        h.jump(at(1), at(40));
        assert_eq!(h.back(at(40)), Some(at(1)));
        assert!(h.can_go_forward());
        h.jump(at(1), at(9));
        assert!(!h.can_go_forward());
        assert_eq!(h.back(at(9)), Some(at(1)));
    }

    #[test]
    fn the_same_place_is_not_remembered_twice() {
        let mut h = History::default();
        // A jump to where the reader is
        h.jump(at(3), Anchor { page: 3, frac: 0.1 });
        assert!(!h.can_go_back());
        // Two jumps from the same place
        h.jump(at(3), at(10));
        h.jump(Anchor { page: 3, frac: 0.05 }, at(12));
        assert_eq!(h.back(at(12)), Some(at(3)));
        assert!(!h.can_go_back());
    }

    #[test]
    fn back_skips_a_place_the_reader_is_already_at() {
        let mut h = History::default();
        h.jump(at(1), at(20));
        h.jump(at(20), at(30));
        // The reader scrolled from 30 back up to 20 by hand
        assert_eq!(h.back(at(20)), Some(at(1)));
    }

    #[test]
    fn the_oldest_places_go_past_the_cap() {
        let mut h = History::new(3);
        for p in 0..10 {
            h.jump(at(p * 10), at(p * 10 + 5));
        }
        assert_eq!(h.back(at(95)), Some(at(90)));
        assert_eq!(h.back(at(90)), Some(at(80)));
        assert_eq!(h.back(at(80)), Some(at(70)));
        assert_eq!(h.back(at(70)), None);
    }
}
