//! Markify's queue edits as Spotify's: the queue panel's rows are the
//! playable entries of the cluster's `next_tracks` (queued ones first,
//! then the context's, then autoplay), and every edit is a new
//! `next_tracks` for `set_queue`. Delimiters and hidden entries stay where
//! they are. The rules follow Markify's own queue (`crate::queue`): a song
//! dropped among the queued ones becomes queued; a queued song moved into
//! the album or playlist joins it.

use super::cluster::{Entry, Provider};

/// The edits, with row indices as the panel shows them
#[derive(Clone, Debug, PartialEq)]
pub enum Edit {
    Remove(Vec<usize>),
    Move { from: usize, to: usize },
    /// Queue these songs at row `at` of "Next in queue" (clamped to its end)
    Insert { uris: Vec<String>, at: usize },
    /// Lift these rows and queue them, in order, at `to` (counted after
    /// they're lifted; `usize::MAX`: the end of the queued songs)
    MoveToQueued { from: Vec<usize>, to: usize },
    /// Drop everything queued by hand
    ClearQueued,
}

/// Where each panel row sits in `next`: the playable entries, at most `limit`
pub fn rows(next: &[Entry], limit: usize) -> Vec<usize> {
    next.iter().enumerate().filter(|(_, e)| e.is_playable_item()).map(|(i, _)| i).take(limit).collect()
}

/// How many rows are queued by hand (Spotify keeps them first)
pub fn queued(next: &[Entry]) -> usize {
    next.iter().filter(|e| e.is_playable_item()).take_while(|e| e.provider == Provider::Queue).count()
}

/// Rows that can be edited: everything before autoplay
pub fn editable(next: &[Entry], limit: usize) -> usize {
    rows(next, limit).iter().take_while(|&&i| next[i].provider != Provider::Autoplay).count()
}

/// A song queued by hand, as `set_queue` sends a new one (the player gives
/// it a uid)
pub fn queued_entry(uri: &str) -> Entry {
    let mut e = Entry { uri: uri.into(), provider: Provider::Queue, ..Default::default() };
    e.metadata.insert("is_queued".into(), "true".into());
    e
}

fn as_queued(mut e: Entry) -> Entry {
    e.provider = Provider::Queue;
    e.metadata.insert("is_queued".into(), "true".into());
    e
}

fn as_context(mut e: Entry) -> Entry {
    if e.provider == Provider::Queue {
        e.provider = Provider::Context;
        e.metadata.remove("is_queued");
    }
    e
}

/// `next` after `edit` (row indices past `limit` or into autoplay are ignored)
pub fn apply(next: &[Entry], edit: &Edit, limit: usize) -> Vec<Entry> {
    let mut out = next.to_vec();
    let reach = editable(next, limit);
    let pos = |rows: &[usize], r: usize| rows.get(r).copied();
    match edit {
        Edit::Remove(indices) => {
            let rows = rows(next, limit);
            let mut at: Vec<usize> = indices.iter().filter(|&&r| r < reach).filter_map(|&r| pos(&rows, r)).collect();
            at.sort_unstable();
            at.dedup();
            for i in at.into_iter().rev() {
                out.remove(i);
            }
        }
        Edit::Move { from, to } => {
            if from == to || *from >= reach {
                return out;
            }
            let m = queued(next);
            let from_queued = *from < m;
            let Some(i) = pos(&rows(next, limit), *from) else { return out };
            let e = out.remove(i);
            let m = queued(&out);
            if *to < m || (*to == m && from_queued) {
                let at = insert_point(&out, *to, limit);
                out.insert(at, as_queued(e));
            } else {
                let at = insert_point(&out, *to, limit).min(context_end(&out));
                out.insert(at.max(queued_end(&out)), as_context(e));
            }
        }
        Edit::Insert { uris, at } => {
            let m = queued(&out);
            let at = insert_point(&out, (*at).min(m), limit);
            for (k, u) in uris.iter().enumerate() {
                out.insert(at + k, queued_entry(u));
            }
        }
        Edit::MoveToQueued { from, to } => {
            let rows = rows(next, limit);
            let mut at: Vec<usize> = from.iter().filter(|&&r| r < reach).filter_map(|&r| pos(&rows, r)).collect();
            at.sort_unstable();
            at.dedup();
            let mut lifted: Vec<Entry> = at.iter().rev().map(|&i| out.remove(i)).collect();
            lifted.reverse();
            let m = queued(&out);
            let start = insert_point(&out, (*to).min(m), limit);
            for (k, e) in lifted.into_iter().enumerate() {
                out.insert(start + k, as_queued(e));
            }
        }
        Edit::ClearQueued => out.retain(|e| e.provider != Provider::Queue),
    }
    out
}

/// One entry of "next", by identity: its uid, or (a song just queued that
/// the player hasn't given a uid yet) its URI and which uid-less copy of
/// that URI it is
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    Uid(String),
    New { uri: String, nth: usize },
}

/// Every entry's key, in order
pub fn keys(next: &[Entry]) -> Vec<Key> {
    let mut seen: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    next.iter()
        .map(|e| {
            if e.uid.is_empty() {
                let n = seen.entry(e.uri.as_str()).or_insert(0);
                *n += 1;
                Key::New { uri: e.uri.clone(), nth: *n - 1 }
            } else {
                Key::Uid(e.uid.clone())
            }
        })
        .collect()
}

/// Where an edit lands among the rows, by identity
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum At {
    Front,
    /// The end of the region (the queued songs, or the album or playlist)
    End,
    Before(Key),
}

/// A panel edit by identity, so it means the same songs after "next"
/// changes under it (an edit before it lands, the phone moving on, a song
/// queued from elsewhere)
#[derive(Clone, Debug, PartialEq)]
pub enum KeyedEdit {
    Remove(Vec<Key>),
    Move { key: Key, to: At },
    Insert { uris: Vec<String>, at: At },
    MoveToQueued { keys: Vec<Key>, to: At },
    ClearQueued,
    /// "Next" as it was (undo)
    Replace(Vec<Entry>),
}

/// Row `r`'s key in `next`
fn row_key(next: &[Entry], r: usize, limit: usize) -> Option<Key> {
    let rows = rows(next, limit);
    let keys = keys(next);
    rows.get(r).map(|&i| keys[i].clone())
}

/// Row of `key` in `next`
fn key_row(next: &[Entry], key: &Key, limit: usize) -> Option<usize> {
    let keys = keys(next);
    rows(next, limit).iter().position(|&i| keys[i] == *key)
}

fn without(next: &[Entry], gone: &[Key]) -> Vec<Entry> {
    next.iter().zip(keys(next)).filter(|(_, k)| !gone.contains(k)).map(|(e, _)| e.clone()).collect()
}

impl KeyedEdit {
    /// The panel's row edit, as made against `next` (what the panel showed)
    pub fn from_rows(next: &[Entry], edit: &Edit, limit: usize) -> KeyedEdit {
        let keyed = |rows: &[usize]| rows.iter().filter_map(|&r| row_key(next, r, limit)).collect::<Vec<_>>();
        // A queued spot: the front, the end of the queued songs, or before a row
        let queued_at = |list: &[Entry], at: usize| {
            let m = queued(list);
            if at == 0 {
                At::Front
            } else if at >= m {
                At::End
            } else {
                row_key(list, at, limit).map(At::Before).unwrap_or(At::End)
            }
        };
        match edit {
            Edit::Remove(rows) => KeyedEdit::Remove(keyed(rows)),
            Edit::Move { from, to } => {
                let Some(key) = row_key(next, *from, limit) else { return KeyedEdit::Remove(vec![]) };
                let rest = without(next, std::slice::from_ref(&key));
                let to = row_key(&rest, *to, limit).map(At::Before).unwrap_or(At::End);
                KeyedEdit::Move { key, to }
            }
            Edit::Insert { uris, at } => KeyedEdit::Insert { uris: uris.clone(), at: queued_at(next, *at) },
            Edit::MoveToQueued { from, to } => {
                let keys = keyed(from);
                let rest = without(next, &keys);
                KeyedEdit::MoveToQueued { to: queued_at(&rest, *to), keys }
            }
            Edit::ClearQueued => KeyedEdit::ClearQueued,
        }
    }

    /// The row edit this is in `next` now (songs that have gone are left
    /// out). None: nothing it names is there.
    pub fn to_rows(&self, next: &[Entry], limit: usize) -> Option<Edit> {
        let queued_at = |list: &[Entry], at: &At| match at {
            At::Front => 0,
            At::End => usize::MAX,
            At::Before(k) => key_row(list, k, limit).filter(|&r| r < queued(list)).unwrap_or(usize::MAX),
        };
        match self {
            KeyedEdit::Remove(keys) => {
                let rows: Vec<usize> = keys.iter().filter_map(|k| key_row(next, k, limit)).collect();
                (!rows.is_empty()).then_some(Edit::Remove(rows))
            }
            KeyedEdit::Move { key, to } => {
                let from = key_row(next, key, limit)?;
                let rest = without(next, std::slice::from_ref(key));
                let to = match to {
                    At::Before(k) => key_row(&rest, k, limit).unwrap_or(rows(&rest, limit).len()),
                    At::Front => 0,
                    At::End => rows(&rest, limit).len(),
                };
                Some(Edit::Move { from, to })
            }
            KeyedEdit::Insert { uris, at } => Some(Edit::Insert { uris: uris.clone(), at: queued_at(next, at) }),
            KeyedEdit::MoveToQueued { keys, to } => {
                let from: Vec<usize> = keys.iter().filter_map(|k| key_row(next, k, limit)).collect();
                if from.is_empty() {
                    return None;
                }
                let present: Vec<Key> = keys.iter().filter(|k| key_row(next, k, limit).is_some()).cloned().collect();
                let rest = without(next, &present);
                Some(Edit::MoveToQueued { from, to: queued_at(&rest, to) })
            }
            KeyedEdit::ClearQueued => Some(Edit::ClearQueued),
            KeyedEdit::Replace(_) => None,
        }
    }

    /// `next` after this edit
    pub fn apply(&self, next: &[Entry], limit: usize) -> Vec<Entry> {
        match self {
            KeyedEdit::Replace(was) => was.clone(),
            _ => match self.to_rows(next, limit) {
                Some(edit) => apply(next, &edit, limit),
                None => next.to_vec(),
            },
        }
    }

    /// Whether `next` (as Spotify now has it) already shows this edit.
    /// `inserted`: how many of each URI "next" holds once an insert landed.
    pub fn shows_in(&self, next: &[Entry], inserted: &std::collections::HashMap<String, usize>, limit: usize) -> bool {
        match self {
            KeyedEdit::Insert { .. } => inserted.iter().all(|(uri, n)| next.iter().filter(|e| &e.uri == uri).count() >= *n),
            KeyedEdit::Replace(was) => next.iter().map(|e| &e.uri).eq(was.iter().map(|e| &e.uri)),
            _ => self.apply(next, limit) == next,
        }
    }
}

/// Where row `r` would go in `next` (after the last row when past the end)
fn insert_point(next: &[Entry], r: usize, limit: usize) -> usize {
    let rows = rows(next, limit);
    match rows.get(r) {
        Some(&i) => i,
        None => rows.last().map(|&i| i + 1).unwrap_or(0).max(queued_end(next)),
    }
}

/// Just past the queued entries
fn queued_end(next: &[Entry]) -> usize {
    next.iter().take_while(|e| e.provider == Provider::Queue).count()
}

/// Where the context's own entries end (before the delimiter and autoplay)
fn context_end(next: &[Entry]) -> usize {
    next.iter().position(|e| e.provider == Provider::Autoplay || e.uri == "spotify:delimiter").unwrap_or(next.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(uri: &str, provider: Provider) -> Entry {
        let mut e = Entry { uri: format!("spotify:track:{uri}"), uid: format!("u-{uri}"), provider, ..Default::default() };
        if e.provider == Provider::Queue {
            e.metadata.insert("is_queued".into(), "true".into());
        }
        e
    }

    fn delimiter() -> Entry {
        let mut d = Entry { uri: "spotify:delimiter".into(), uid: "delimiter0".into(), ..Default::default() };
        d.metadata.insert("hidden".into(), "true".into());
        d
    }

    /// q1 q2 | c1 c2 c3 | delimiter | x1 (autoplay)
    fn next() -> Vec<Entry> {
        vec![
            e("q1", Provider::Queue),
            e("q2", Provider::Queue),
            e("c1", Provider::Context),
            e("c2", Provider::Context),
            e("c3", Provider::Context),
            delimiter(),
            e("x1", Provider::Autoplay),
        ]
    }

    fn names(next: &[Entry]) -> Vec<String> {
        next.iter()
            .map(|e| {
                let tag = match e.provider {
                    Provider::Queue => "Q",
                    Provider::Autoplay => "A",
                    _ => "",
                };
                format!("{}{tag}", e.uri.rsplit(':').next().unwrap())
            })
            .collect()
    }

    #[test]
    fn rows_skip_the_delimiter_and_know_their_kind() {
        let n = next();
        assert_eq!(rows(&n, 50), [0, 1, 2, 3, 4, 6]);
        assert_eq!(queued(&n), 2);
        assert_eq!(editable(&n, 50), 5, "autoplay isn't editable");
        assert_eq!(rows(&n, 3), [0, 1, 2]);
    }

    #[test]
    fn remove_rows_queued_and_context_but_not_autoplay() {
        let out = apply(&next(), &Edit::Remove(vec![0, 3, 5, 9]), 50);
        assert_eq!(names(&out), ["q2Q", "c1", "c3", "delimiter", "x1A"]);
        assert_eq!(out[0].uid, "u-q2", "kept entries keep their uid");
    }

    #[test]
    fn moves_follow_markifys_queue_rules() {
        // A context song dropped among the queued ones becomes queued
        let out = apply(&next(), &Edit::Move { from: 3, to: 1 }, 50);
        assert_eq!(names(&out), ["q1Q", "c2Q", "q2Q", "c1", "c3", "delimiter", "x1A"]);
        assert_eq!(out[1].metadata.get("is_queued").map(String::as_str), Some("true"));
        // A queued song moved into the album joins it
        let out = apply(&next(), &Edit::Move { from: 0, to: 3 }, 50);
        assert_eq!(names(&out), ["q2Q", "c1", "c2", "q1", "c3", "delimiter", "x1A"]);
        assert!(!out[3].metadata.contains_key("is_queued"));
        // To the end of the queued ones from inside them stays queued
        let out = apply(&next(), &Edit::Move { from: 0, to: 1 }, 50);
        assert_eq!(names(&out), ["q2Q", "q1Q", "c1", "c2", "c3", "delimiter", "x1A"]);
        // Reorder inside the album
        let out = apply(&next(), &Edit::Move { from: 4, to: 2 }, 50);
        assert_eq!(names(&out), ["q1Q", "q2Q", "c3", "c1", "c2", "delimiter", "x1A"]);
        // Past the album's end: before the delimiter, never into autoplay
        let out = apply(&next(), &Edit::Move { from: 2, to: 40 }, 50);
        assert_eq!(names(&out), ["q1Q", "q2Q", "c2", "c3", "c1", "delimiter", "x1A"]);
        // Autoplay rows don't move
        assert_eq!(apply(&next(), &Edit::Move { from: 5, to: 0 }, 50), next());
    }

    #[test]
    fn insert_play_next_add_and_clear() {
        let uris = |v: &[&str]| v.iter().map(|u| format!("spotify:track:{u}")).collect::<Vec<_>>();
        // Play next: the front
        let out = apply(&next(), &Edit::Insert { uris: uris(&["n1", "n2"]), at: 0 }, 50);
        assert_eq!(names(&out), ["n1Q", "n2Q", "q1Q", "q2Q", "c1", "c2", "c3", "delimiter", "x1A"]);
        assert_eq!(out[0].uid, "", "the player gives new entries their uid");
        // Add to the end of the queued ones (past it is clamped)
        let out = apply(&next(), &Edit::Insert { uris: uris(&["n1"]), at: usize::MAX }, 50);
        assert_eq!(names(&out), ["q1Q", "q2Q", "n1Q", "c1", "c2", "c3", "delimiter", "x1A"]);
        // With nothing queued, the front of the album
        let bare: Vec<Entry> = next().into_iter().skip(2).collect();
        let out = apply(&bare, &Edit::Insert { uris: uris(&["n1"]), at: 0 }, 50);
        assert_eq!(names(&out), ["n1Q", "c1", "c2", "c3", "delimiter", "x1A"]);
        // Several rows lifted into the queue in one go
        let out = apply(&next(), &Edit::MoveToQueued { from: vec![4, 0], to: usize::MAX }, 50);
        assert_eq!(names(&out), ["q2Q", "q1Q", "c3Q", "c1", "c2", "delimiter", "x1A"]);
        let out = apply(&next(), &Edit::ClearQueued, 50);
        assert_eq!(names(&out), ["c1", "c2", "c3", "delimiter", "x1A"]);
    }
}
