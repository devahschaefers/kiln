//! The owner's playlists, managed from the app: made, renamed, described,
//! given a cover, deleted, their songs moved around.
//!
//! Every change to a playlist (adding and removing songs too, `edits.rs`)
//! shows at once and joins one queue, sent one at a time in the order made:
//! two on their way at once could land in either order. One that Spotify
//! refuses is put back and says why; when later changes were already made
//! on top of it, the library and the page are read again instead, once the
//! queue is empty.

use crate::app::*;
use crate::art::Decoded;
use crate::edits::{done_note, Change};
use gpui_kit::*;
use markify_core::source::{moved, PlaylistEdit, PlaylistRow};
use markify_core::*;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::time::Duration;

/// A playlist being made has a URI of the app's own until Spotify names it
const BEING_MADE: &str = "markify:new-playlist:";

/// How long ⌥↑ / ⌥↓ rest before the move is sent: a run of presses is one
/// change to the playlist, not one each
const MOVE_SETTLES: Duration = Duration::from_millis(500);

pub fn being_made(uri: &str) -> bool {
    uri.starts_with(BEING_MADE)
}

type StartWrite = Box<dyn FnOnce(&mut MarkifyApp, &mut Context<MarkifyApp>)>;

/// The changes to playlists on their way
#[derive(Default)]
pub struct Writes {
    waiting: VecDeque<StartWrite>,
    running: bool,
    /// Each playlist's changes: on their way, and finished so far
    on: HashMap<String, (usize, u64)>,
    finished: u64,
    /// What's shown may be wrong: read it again once the queue is empty
    pub reread: bool,
    moving: Option<Moving>,
    moves: u64,
    made: u64,
    /// Signing out: nothing more is sent, nor any answer listened to
    closed: bool,
}

impl Writes {
    /// Drop what hasn't been sent, and take no more (signing out)
    pub fn close(&mut self) {
        *self = Writes { closed: true, ..Default::default() };
    }

    /// Something is on its way (or about to be)
    pub fn busy(&self) -> bool {
        self.running || !self.waiting.is_empty() || self.moving.is_some()
    }

    /// Changes finished so far: a read that began at another count may have
    /// missed one
    pub fn finished(&self) -> u64 {
        self.finished
    }

    /// As `busy` and `finished`, for one playlist
    pub fn on(&self, playlist: &str) -> (bool, u64) {
        self.on.get(playlist).map_or((false, 0), |&(under_way, finished)| (under_way > 0, finished))
    }
}

/// Some of a list's rows, lifted out and set down together among the rest
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Lift {
    n: usize,
    /// Their indices, in order
    rows: Vec<usize>,
    /// How many of the other rows are above them now
    above: usize,
}

impl Lift {
    /// `rows` of a list of `n`, set down in the gap above row `gap` (`n`:
    /// below the last)
    pub fn to_gap(n: usize, rows: &[usize], gap: usize) -> Lift {
        let rows = Self::tidy(n, rows);
        let gap = gap.min(n);
        let above = gap - rows.iter().filter(|&&i| i < gap).count();
        Lift { n, rows, above }
    }

    /// `rows` taken `delta` rows up or down. Scattered rows come together:
    /// at the first of them going up, at the last going down
    pub fn step(n: usize, rows: &[usize], delta: i32) -> Lift {
        let rows = Self::tidy(n, rows);
        let first = rows.first().copied().unwrap_or(0);
        let last = rows.last().map_or(0, |&l| l + 1 - rows.len());
        let mut lift = Lift { n, above: if delta < 0 { first } else { last }, rows };
        lift.nudge(delta);
        lift
    }

    fn tidy(n: usize, rows: &[usize]) -> Vec<usize> {
        let mut rows: Vec<usize> = rows.iter().copied().filter(|&i| i < n).collect();
        rows.sort_unstable();
        rows.dedup();
        rows
    }

    pub fn nudge(&mut self, delta: i32) {
        let others = (self.n - self.rows.len()) as i64;
        self.above = (self.above as i64 + i64::from(delta)).clamp(0, others) as usize;
    }

    /// The row they're set down before, by its old index (`n`: the end)
    pub fn before(&self) -> usize {
        (0..self.n).filter(|i| self.rows.binary_search(i).is_err()).nth(self.above).unwrap_or(self.n)
    }

    /// Every old index in its new place
    pub fn order(&self) -> Vec<usize> {
        moved(self.n, &self.rows, self.before())
    }

    /// Where they are now
    pub fn at(&self) -> std::ops::Range<usize> {
        self.above..self.above + self.rows.len()
    }

    /// They're back where they started
    pub fn is_still(&self) -> bool {
        self.rows.iter().copied().eq(self.at())
    }
}

/// Songs moved on the page and not sent yet
struct Moving {
    base: Rc<Playlist>,
    lift: Lift,
    /// The page as it shows them
    shown: Rc<Playlist>,
    seq: u64,
}

/// A picture chosen as a cover: what's sent, and how it's drawn until
/// Spotify's own copy is
pub struct NewCover {
    jpeg: Vec<u8>,
    pub art: Art,
    sizes: Vec<(u32, Decoded)>,
}

impl NewCover {
    /// Read and square a picture (off the main thread)
    pub fn read(path: &std::path::Path) -> anyhow::Result<NewCover> {
        static READ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let jpeg = markify_core::artwork::cover_jpeg(&std::fs::read(path)?)?;
        let picture = image::load_from_memory(&jpeg)?.to_rgba8();
        let n = READ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Ok(NewCover { jpeg, art: Art::Urls(vec![(format!("markify:cover:{n}"), 0)]), sizes: crate::art::every_size(&picture) })
    }
}

impl MarkifyApp {
    /// Queue a change to `playlist`: `send` runs off the main thread once
    /// every change made before it is through, then `done` gets its answer
    pub(crate) fn write_playlist<T: Send + 'static>(
        &mut self,
        playlist: &str,
        send: impl FnOnce(&dyn Source) -> anyhow::Result<T> + Send + 'static,
        done: impl FnOnce(&mut Self, anyhow::Result<T>, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.send_move(cx);
        if self.writes.closed {
            return;
        }
        let uri = playlist.to_string();
        self.writes.on.entry(uri.clone()).or_default().0 += 1;
        self.writes.waiting.push_back(Box::new(move |this, cx| {
            let source = this.source.clone();
            let sent = cx.background_executor().spawn(async move { send(source.as_ref()) });
            this.push_task(cx.spawn(async move |this, cx| {
                let answer = sent.await;
                this.update(cx, |this, cx| {
                    if this.writes.closed {
                        return;
                    }
                    if let Some((under_way, finished)) = this.writes.on.get_mut(&uri) {
                        *under_way -= 1;
                        *finished += 1;
                    }
                    this.writes.finished += 1;
                    this.writes.running = false;
                    done(this, answer, cx);
                    this.next_write(cx);
                    cx.notify();
                })
                .ok();
            }));
        }));
        self.next_write(cx);
    }

    fn next_write(&mut self, cx: &mut Context<Self>) {
        if self.writes.running {
            return;
        }
        if let Some(start) = self.writes.waiting.pop_front() {
            self.writes.running = true;
            start(self, cx);
        } else {
            self.reread_if_due(cx);
        }
    }

    /// Read the library and an open playlist again, now or once the
    /// changes on their way are through
    pub(crate) fn reread(&mut self, cx: &mut Context<Self>) {
        self.writes.reread = true;
        self.reread_if_due(cx);
    }

    fn reread_if_due(&mut self, cx: &mut Context<Self>) {
        if self.writes.reread && !self.writes.busy() {
            self.writes.reread = false;
            self.load_library(cx);
            if matches!(self.route, Route::Playlist(_)) {
                self.reload_page(cx);
            }
        }
    }

    /// Spotify refused a change: say so. `restored`: what's shown is what
    /// it was before; if not (or later changes were made on top), it's all
    /// read again.
    pub(crate) fn write_refused(&mut self, what: String, error: &anyhow::Error, restored: bool, cx: &mut Context<Self>) {
        log::warn!("{what}: {error:#}");
        let why = crate::session::Problem::classify(error).in_sentence();
        self.show_toast(format!("{what}: {why}"), false, cx);
        if !restored || !self.writes.waiting.is_empty() {
            self.writes.reread = true;
        }
    }

    /// A playlist as it's shown now
    pub fn shown_playlist(&self, uri: &str) -> Option<&Playlist> {
        self.library.playlists.iter().find(|p| p.uri == uri).or(match &self.page {
            Page::Playlist(p) if p.uri == uri => Some(p),
            _ => None,
        })
    }

    /// Change how a playlist shows, wherever it does
    fn reshow(&mut self, uri: &str, change: impl Fn(&mut Playlist)) {
        if let Some(p) = self.library.playlists.iter_mut().find(|p| p.uri == uri) {
            change(p);
        }
        if let Page::Playlist(p) = &mut self.page {
            if p.uri == uri {
                change(Rc::make_mut(p));
            }
        }
        // ⌘K's Recent
        if let Some((name, art)) = self.shown_playlist(uri).map(|p| (p.name.clone(), p.art.clone())) {
            if let Some(v) = self.visited.iter_mut().find(|v| matches!(&v.0, Route::Playlist(u) if u == uri)) {
                (v.1, v.3) = (name, art);
            }
        }
    }

    /// Make a playlist, first in the library, and open it; or with `songs`
    /// in it, where the owner stays on their page
    pub fn create_playlist(&mut self, name: String, description: String, songs: Vec<Track>, cx: &mut Context<Self>) {
        if !self.writes_allowed(cx) {
            return;
        }
        self.writes.made += 1;
        let temp = format!("{BEING_MADE}{}", self.writes.made);
        let art = songs.first().map(|t| t.album.art.clone()).unwrap_or_default();
        self.library.playlists.insert(0, Playlist {
            uri: temp.clone(),
            name: name.clone(),
            description: description.clone(),
            owner: self.library.user.as_ref().map_or_else(|| "You".into(), |u| u.name.clone()),
            track_count: songs.len() as u32,
            art: art.clone(),
            ..Default::default()
        });
        if songs.is_empty() {
            self.navigate(Route::Playlist(temp.clone()), cx);
        }
        cx.notify();
        let (asked, sent) = (name.clone(), songs.clone());
        self.write_playlist(
            &temp.clone(),
            move |s| {
                let made = s.create_playlist(&asked, &description)?;
                let added = if sent.is_empty() { Ok(()) } else { s.add_to_playlist(&made.uri, &sent) };
                Ok((made, added))
            },
            move |this, answer, cx| {
                let at = this.library.playlists.iter().position(|p| p.uri == temp);
                match answer {
                    Ok((mut made, added)) => {
                        if added.is_ok() {
                            made.track_count = songs.len() as u32;
                            if made.art.is_none() {
                                made.art = art;
                            }
                        }
                        let uri = made.uri.clone();
                        match at {
                            Some(i) => this.library.playlists[i] = made.clone(),
                            None => this.library.playlists.insert(0, made.clone()),
                        }
                        for r in this.history.iter_mut().chain(&mut this.forward) {
                            if *r == Route::Playlist(temp.clone()) {
                                *r = Route::Playlist(uri.clone());
                            }
                        }
                        if this.route == Route::Playlist(temp.clone()) {
                            this.route = Route::Playlist(uri);
                            this.page = Page::Playlist(Rc::new(made.clone()));
                        }
                        match added {
                            Ok(()) if songs.is_empty() => {}
                            Ok(()) => this.show_toast(done_note(Change::Add, &songs, &made.name), false, cx),
                            Err(e) => this.write_refused(format!("Made “{}”, but couldn't add {} to it", made.name, crate::edits::songs(&songs)), &e, true, cx),
                        }
                    }
                    Err(e) => {
                        if let Some(i) = at {
                            this.library.playlists.remove(i);
                        }
                        this.leave_playlist(&temp, cx);
                        this.write_refused(format!("Couldn't create “{name}”"), &e, true, cx);
                    }
                }
            },
            cx,
        );
    }

    /// Go nowhere near a playlist that's gone: off its page, and out of the
    /// ways back to it
    fn leave_playlist(&mut self, uri: &str, cx: &mut Context<Self>) {
        let gone = Route::Playlist(uri.to_string());
        self.history.retain(|r| *r != gone);
        self.forward.retain(|r| *r != gone);
        self.visited.retain(|v| v.0 != gone);
        if self.route == gone {
            if self.history.is_empty() {
                self.navigate(Route::Library(LibraryTab::Playlists), cx);
                self.history.clear();
            } else {
                self.go_back(cx);
                self.forward.clear();
            }
        }
    }

    /// Rename or describe one of the owner's own playlists
    pub fn edit_playlist(&mut self, uri: &str, edit: PlaylistEdit, cx: &mut Context<Self>) {
        let Some(before) = self.shown_playlist(uri).filter(|p| p.owned).cloned() else { return };
        let edit = PlaylistEdit {
            name: edit.name.filter(|n| *n != before.name),
            description: edit.description.filter(|d| *d != before.description),
        };
        if edit == PlaylistEdit::default() || !self.writes_allowed(cx) {
            return;
        }
        let now = edit.clone();
        self.reshow(uri, |p| {
            p.name = now.name.clone().unwrap_or_else(|| p.name.clone());
            p.description = now.description.clone().unwrap_or_else(|| p.description.clone());
        });
        cx.notify();
        let (uri, sent) = (uri.to_string(), edit.clone());
        self.write_playlist(
            &uri.clone(),
            {
                let uri = uri.clone();
                move |s| s.edit_playlist(&uri, &sent)
            },
            move |this, answer, cx| {
                let Err(e) = answer else { return };
                this.reshow(&uri, |p| {
                    // Unless it was changed again since
                    if edit.name.as_ref() == Some(&p.name) {
                        p.name = before.name.clone();
                    }
                    if edit.description.as_ref() == Some(&p.description) {
                        p.description = before.description.clone();
                    }
                });
                let what = if edit.name.is_some() { format!("Couldn't rename “{}”", before.name) } else { format!("Couldn't change the description of “{}”", before.name) };
                this.write_refused(what, &e, true, cx);
            },
            cx,
        );
    }

    /// Draw `cover` from memory, at every size
    pub fn hold_cover(&mut self, cover: &NewCover) {
        self.art.hold(&cover.art, &cover.sizes);
    }

    /// Give one of the owner's own playlists a cover
    pub fn set_playlist_cover(&mut self, uri: &str, cover: NewCover, cx: &mut Context<Self>) {
        let Some(before) = self.shown_playlist(uri).filter(|p| p.owned).cloned() else { return };
        if !self.writes_allowed(cx) {
            return;
        }
        self.hold_cover(&cover);
        let NewCover { jpeg, art: held, sizes } = cover;
        self.reshow(uri, |p| p.art = held.clone());
        cx.notify();
        let uri = uri.to_string();
        self.write_playlist(
            &uri.clone(),
            {
                let uri = uri.clone();
                move |s| s.set_playlist_cover(&uri, &jpeg)
            },
            move |this, answer, cx| {
                let art = match &answer {
                    Ok(art) => {
                        // The same picture, without asking Spotify for it back
                        this.art.hold(art, &sizes);
                        art.clone()
                    }
                    Err(_) => before.art.clone(),
                };
                this.reshow(&uri, |p| {
                    if p.art == held {
                        p.art = art.clone();
                    }
                });
                if let Err(e) = answer {
                    this.write_refused(format!("Couldn't change the cover of “{}”", before.name), &e, true, cx);
                }
            },
            cx,
        );
    }

    /// Delete one of the owner's own playlists (the dialog has asked)
    pub fn delete_playlist(&mut self, uri: &str, cx: &mut Context<Self>) {
        let Some(at) = self.library.playlists.iter().position(|p| p.uri == uri && p.owned) else { return };
        if !self.writes_allowed(cx) {
            return;
        }
        let gone = self.library.playlists.remove(at);
        self.leave_playlist(uri, cx);
        cx.notify();
        let uri = uri.to_string();
        self.write_playlist(
            &uri.clone(),
            {
                let uri = uri.clone();
                move |s| s.delete_playlist(&uri)
            },
            move |this, answer, cx| match answer {
                Ok(()) => {
                    for scope in [SearchScope::Spotify, SearchScope::Library] {
                        this.remove_recent(scope, &uri, cx);
                    }
                    this.show_toast(format!("Deleted “{}”", gone.name), false, cx);
                }
                Err(e) => {
                    let what = format!("Couldn't delete “{}”", gone.name);
                    let list = &mut this.library.playlists;
                    if !list.iter().any(|p| p.uri == uri) {
                        list.insert(at.min(list.len()), gone);
                    }
                    this.write_refused(what, &e, true, cx);
                }
            },
            cx,
        );
    }

    /// Songs dropped in the gap above row `gap` of the page they were
    /// dragged from
    pub fn drop_rows(&mut self, on: &Rc<Playlist>, rows: &[usize], gap: usize, cx: &mut Context<Self>) {
        let Some(page) = self.editable_page() else { return };
        if !Rc::ptr_eq(&page, on) {
            self.show_toast(format!("{} changed. Try again", page.name), false, cx);
            return;
        }
        let lift = Lift::to_gap(page.tracks.len(), rows, gap);
        if lift.is_still() || !self.writes_allowed(cx) {
            return;
        }
        self.send_move(cx);
        self.show_move(page, lift, cx);
        self.send_move(cx);
    }

    /// ⌥↑ ⌥↓ (⌥⇧ to the ends): the picked songs of the playlist on screen,
    /// or the keyboard's, a row up or down
    pub fn step_rows(&mut self, delta: i32, cx: &mut Context<Self>) {
        let Some(page) = self.editable_page() else { return };
        let rows = if self.sel.is_empty() { self.sel.cursor.into_iter().collect() } else { self.sel.indices() };
        if rows.is_empty() || rows.iter().any(|&i| i >= page.tracks.len()) {
            return;
        }
        // On with the move being made, else a new one
        let going = self.writes.moving.take_if(|m| Rc::ptr_eq(&m.shown, &page) && rows.iter().copied().eq(m.lift.at()));
        let (base, lift) = match going {
            Some(Moving { base, mut lift, .. }) => {
                lift.nudge(delta);
                (base, lift)
            }
            None => {
                let lift = Lift::step(page.tracks.len(), &rows, delta);
                if lift.is_still() || !self.writes_allowed(cx) {
                    return;
                }
                self.send_move(cx);
                (page, lift)
            }
        };
        self.scroll_row = Some(if delta < 0 { lift.at().start } else { lift.at().end - 1 });
        self.show_move(base, lift, cx);
        let seq = self.writes.moves;
        self.push_task(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(MOVE_SETTLES).await;
            this.update(cx, |this, cx| {
                if this.writes.moving.as_ref().is_some_and(|m| m.seq == seq) {
                    this.send_move(cx);
                }
            })
            .ok();
        }));
    }

    fn show_move(&mut self, base: Rc<Playlist>, lift: Lift, cx: &mut Context<Self>) {
        let mut after = (*base).clone();
        after.tracks = lift.order().into_iter().map(|i| base.tracks[i].clone()).collect();
        let shown = Rc::new(after);
        self.page = Page::Playlist(shown.clone());
        self.sel.select_range(lift.at());
        self.writes.moves += 1;
        self.writes.moving = Some(Moving { base, lift, shown, seq: self.writes.moves });
        cx.notify();
    }

    /// Send the move that's been shown, if there is one
    pub(crate) fn send_move(&mut self, cx: &mut Context<Self>) {
        let Some(Moving { base, lift, shown, .. }) = self.writes.moving.take() else { return };
        if lift.is_still() {
            return self.next_write(cx);
        }
        let rows = PlaylistRow::of(&base.tracks, &lift.rows);
        let before = PlaylistRow::of(&base.tracks, &[lift.before()]).pop();
        let uri = base.uri.clone();
        self.write_playlist(
            &uri.clone(),
            move |s| s.move_in_playlist(&uri, &rows, before.as_ref()),
            move |this, answer, cx| {
                let Err(e) = answer else { return };
                // Still on screen as moved: back as it was. Changed since,
                // it's read again.
                let mut restored = true;
                if let Page::Playlist(p) = &this.page {
                    if Rc::ptr_eq(p, &shown) {
                        this.page = Page::Playlist(base.clone());
                        this.sel.clear();
                    } else {
                        restored = p.uri != base.uri;
                    }
                }
                let songs: Vec<Track> = lift.rows.iter().map(|&i| base.tracks[i].clone()).collect();
                this.write_refused(format!("Couldn't move {} in {}", crate::edits::songs(&songs), base.name), &e, restored, cx);
            },
            cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn order(l: Lift) -> Vec<usize> {
        assert_eq!(l.order()[l.at()], l.rows[..], "they are where they say");
        l.order()
    }

    #[::core::prelude::v1::test]
    fn dropped_rows_land_in_the_gap() {
        assert_eq!(order(Lift::to_gap(5, &[3], 1)), [0, 3, 1, 2, 4]);
        assert_eq!(order(Lift::to_gap(5, &[0], 5)), [1, 2, 3, 4, 0]);
        assert_eq!(order(Lift::to_gap(6, &[4, 1], 3)), [0, 2, 1, 4, 3, 5], "a selection comes together");
        assert_eq!(order(Lift::to_gap(6, &[1, 4], 0)), [1, 4, 0, 2, 3, 5]);
    }

    #[::core::prelude::v1::test]
    fn a_drop_beside_itself_moves_nothing() {
        for gap in 1..=3 {
            assert!(Lift::to_gap(5, &[1, 2], gap).is_still(), "gap {gap}");
        }
        assert!(!Lift::to_gap(5, &[1, 2], 0).is_still());
        assert!(!Lift::to_gap(5, &[1, 3], 2).is_still(), "scattered rows still come together");
        assert!(Lift::to_gap(3, &[], 1).is_still());
    }

    #[::core::prelude::v1::test]
    fn steps_add_up_and_stop_at_the_ends() {
        let mut l = Lift::step(5, &[2], -1);
        assert_eq!(order(l.clone()), [0, 2, 1, 3, 4]);
        l.nudge(-1);
        l.nudge(-1);
        assert_eq!(order(l.clone()), [2, 0, 1, 3, 4]);
        l.nudge(2);
        assert!(l.is_still(), "back where it began");
        l.nudge(i32::MAX / 2);
        assert_eq!(order(l.clone()), [0, 1, 3, 4, 2]);
        l.nudge(i32::MIN / 2);
        assert_eq!(order(l), [2, 0, 1, 3, 4]);
        assert!(Lift::step(5, &[0], -1).is_still());
        assert!(Lift::step(5, &[4], 1).is_still());
    }

    #[::core::prelude::v1::test]
    fn scattered_rows_step_together() {
        assert_eq!(order(Lift::step(6, &[2, 4], -1)), [0, 2, 4, 1, 3, 5]);
        assert_eq!(order(Lift::step(6, &[1, 3], 1)), [0, 2, 4, 1, 3, 5]);
        assert_eq!(order(Lift::step(6, &[1, 2], 1)), [0, 3, 1, 2, 4, 5]);
    }
}
