//! Row selection in a list: a cursor (keyboard focus), an anchor for ranges,
//! and the selected set. Click selects one, ⌘-click toggles, ⇧-click selects
//! a range from the anchor; j/k move the cursor, ⇧j/k extend the range.

use std::collections::BTreeSet;

/// Where `key` sits in a list that changed under a cursor
pub fn position_of<'a>(keys: impl IntoIterator<Item = &'a str>, key: Option<&str>) -> Option<usize> {
    let key = key?;
    keys.into_iter().position(|k| k == key)
}

/// Where `key` is now in a list that may have moved on: the copy nearest
/// `was` (a song can be queued twice), or none if it's gone
pub fn nearest<'a>(keys: impl IntoIterator<Item = &'a str>, key: Option<&str>, was: usize) -> Option<usize> {
    let key = key?;
    keys.into_iter().enumerate().filter(|(_, k)| *k == key).map(|(i, _)| i).min_by_key(|&i| i.abs_diff(was))
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Selection {
    pub cursor: Option<usize>,
    anchor: Option<usize>,
    set: BTreeSet<usize>,
}

impl Selection {
    pub fn contains(&self, i: usize) -> bool {
        self.set.contains(&i)
    }

    pub fn is_empty(&self) -> bool {
        self.set.is_empty()
    }

    pub fn len(&self) -> usize {
        self.set.len()
    }

    pub fn clear(&mut self) {
        *self = Selection::default();
    }

    /// Select only `i`
    pub fn single(&mut self, i: usize) {
        self.set.clear();
        self.set.insert(i);
        self.cursor = Some(i);
        self.anchor = Some(i);
    }

    /// ⌘-click: add or take out `i`
    pub fn toggle(&mut self, i: usize) {
        if !self.set.remove(&i) {
            self.set.insert(i);
        }
        self.cursor = Some(i);
        self.anchor = Some(i);
    }

    /// Picked rows and a cursor found again after their list changed
    /// (rows gone from it are simply not there); nothing left clears it
    pub fn restore(&mut self, rows: Vec<usize>, cursor: Option<usize>) {
        let cursor = cursor.or_else(|| rows.last().copied());
        if cursor.is_none() {
            self.clear();
            return;
        }
        self.set = rows.into_iter().collect();
        if self.set.is_empty() {
            self.set.extend(cursor);
        }
        self.cursor = cursor;
        self.anchor = cursor;
    }

    /// Exactly the rows in `range` (cursor on its last); an empty range
    /// leaves the selection as it was
    pub fn select_range(&mut self, range: std::ops::Range<usize>) {
        if range.is_empty() {
            return;
        }
        self.single(range.start);
        self.extend_to(range.end - 1);
    }

    /// ⇧-click: everything from the anchor to `i`
    pub fn extend_to(&mut self, i: usize) {
        let anchor = self.anchor.unwrap_or(i);
        self.set = (anchor.min(i)..=anchor.max(i)).collect();
        self.anchor = Some(anchor);
        self.cursor = Some(i);
    }

    /// A click with these modifiers
    pub fn click(&mut self, i: usize, shift: bool, cmd: bool) {
        if shift {
            self.extend_to(i);
        } else if cmd {
            self.toggle(i);
        } else {
            self.single(i);
        }
    }

    /// Move the cursor by `delta` in a list of `n` (⇧ extends the range)
    pub fn step(&mut self, delta: i32, n: usize, extend: bool) {
        if n == 0 {
            return;
        }
        let next = match self.cursor {
            None => {
                if delta < 0 {
                    n - 1
                } else {
                    0
                }
            }
            Some(c) => (c as i64 + delta as i64).clamp(0, n as i64 - 1) as usize,
        };
        if extend && self.cursor.is_some() {
            self.extend_to(next);
        } else {
            self.single(next);
        }
    }

    pub fn all(&mut self, n: usize) {
        self.set = (0..n).collect();
        self.anchor = Some(0);
        if self.cursor.is_none() && n > 0 {
            self.cursor = Some(0);
        }
    }

    /// The selected rows, in order (the cursor alone when nothing is selected)
    pub fn indices(&self) -> Vec<usize> {
        if self.set.is_empty() {
            return self.cursor.into_iter().collect();
        }
        self.set.iter().copied().collect()
    }

    /// Keep within a list that now has `n` rows
    pub fn clamp(&mut self, n: usize) {
        self.set.retain(|&i| i < n);
        if self.cursor.is_some_and(|c| c >= n) {
            self.cursor = n.checked_sub(1);
        }
        if self.anchor.is_some_and(|a| a >= n) {
            self.anchor = self.cursor;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Selection;

    #[test]
    fn a_selection_keeps_every_row_still_there() {
        let mut s = Selection::default();
        s.restore(vec![3, 4, 6], Some(6));
        assert_eq!(s.indices(), vec![3, 4, 6]);
        assert_eq!(s.cursor, Some(6));
        s.restore(vec![], Some(2));
        assert_eq!(s.indices(), vec![2]);
        s.restore(vec![], None);
        assert!(s.is_empty() && s.cursor.is_none());
    }

    #[test]
    fn a_cursor_follows_its_song_when_the_list_shifts() {
        use super::position_of;
        // Spotify's songs listed; then the library's land on top of them
        let before = ["s:a", "s:b", "s:c"];
        let after = ["s:mine1", "s:mine2", "s:a", "s:b", "s:c"];
        let at = before.get(1).copied();
        assert_eq!(position_of(after, at), Some(3), "still on s:b, not on whatever is at row 1");
        assert_eq!(position_of(["s:x"], at), None, "gone: no cursor rather than a wrong one");
        assert_eq!(position_of(after, None), None);
    }

    #[::core::prelude::v1::test]
    fn clicks() {
        let mut s = Selection::default();
        s.click(2, false, false);
        assert_eq!(s.indices(), vec![2]);
        s.click(5, true, false);
        assert_eq!(s.indices(), vec![2, 3, 4, 5]);
        s.click(3, false, true);
        assert_eq!(s.indices(), vec![2, 4, 5]);
        // The anchor moved to the ⌘-click
        s.click(1, true, false);
        assert_eq!(s.indices(), vec![1, 2, 3]);
        s.click(7, false, false);
        assert_eq!(s.indices(), vec![7]);
    }

    #[::core::prelude::v1::test]
    fn keyboard() {
        let mut s = Selection::default();
        s.step(1, 10, false);
        assert_eq!(s.cursor, Some(0));
        s.step(1, 10, true);
        s.step(1, 10, true);
        assert_eq!(s.indices(), vec![0, 1, 2]);
        s.step(-1, 10, true);
        assert_eq!(s.indices(), vec![0, 1]);
        s.step(1, 10, false);
        assert_eq!(s.indices(), vec![2]);
        s.step(100, 10, false);
        assert_eq!(s.cursor, Some(9));
        s.step(-1, 0, false);
        assert_eq!(s.cursor, Some(9));
        let mut up = Selection::default();
        up.step(-1, 4, false);
        assert_eq!(up.cursor, Some(3));
    }

    #[::core::prelude::v1::test]
    fn all_and_clamp() {
        let mut s = Selection::default();
        s.all(4);
        assert_eq!(s.len(), 4);
        s.single(3);
        s.clamp(2);
        assert!(s.is_empty());
        assert_eq!(s.cursor, Some(1));
        assert_eq!(s.indices(), vec![1]);
    }

    #[test]
    fn a_menus_song_is_found_where_it_went() {
        use super::nearest;
        // The song at row 2 when the menu opened; the queue moved on by one
        assert_eq!(nearest(["b", "c", "d"], Some("c"), 2), Some(1));
        assert_eq!(nearest(["c", "x", "y", "c"], Some("c"), 2), Some(3), "queued twice: the nearer copy");
        assert_eq!(nearest(["x"], Some("c"), 0), None, "gone: nothing plays");
    }
}
