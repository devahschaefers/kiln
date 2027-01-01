//! The owner's library, changed from the app: songs saved to Liked Songs
//! and taken out (the bar's heart, ⌘S, the song menus), added to their own
//! playlists and taken out of them. Each change shows at once (the heart,
//! Liked Songs and its count, a playlist's rows and count), then goes to
//! the source off the main thread. A toast says it's done once the source
//! took it; one that fails is put back and says why. (Making, naming,
//! ordering and deleting playlists is `playlist_edits.rs`.)

use crate::app::*;
use crate::interact::*;
use gpui_kit::*;
use markify_core::source::PlaylistRow;
use markify_core::{Playlist, Track, LIKED_SONGS};
use std::rc::Rc;

/// "“Song”" for one song, "3 songs" for more
pub(crate) fn songs(tracks: &[Track]) -> String {
    match tracks {
        [one] => format!("“{}”", one.name),
        many => format!("{} songs", many.len()),
    }
}

/// The toast once a change landed
pub(crate) fn done_note(what: Change, tracks: &[Track], playlist: &str) -> String {
    let n = tracks.len();
    let many = |verb: &str, to: &str| if n == 1 { format!("{verb} {to} {playlist}") } else { format!("{verb} {n} songs {to} {playlist}") };
    match what {
        Change::Like => many("Added", "to"),
        Change::Unlike => many("Removed", "from"),
        Change::Add => many("Added", "to"),
        Change::Remove => many("Removed", "from"),
    }
}

/// What didn't happen
pub(crate) fn failed(what: Change, tracks: &[Track], playlist: &str) -> String {
    match what {
        Change::Like => format!("Couldn't save {} to {playlist}", songs(tracks)),
        Change::Unlike => format!("Couldn't remove {} from {playlist}", songs(tracks)),
        Change::Add => format!("Couldn't add {} to {playlist}", songs(tracks)),
        Change::Remove => format!("Couldn't remove {} from {playlist}", songs(tracks)),
    }
}

/// The toast when it didn't, with why
pub(crate) fn failed_note(what: Change, tracks: &[Track], playlist: &str, why: &str) -> String {
    format!("{}: {why}", failed(what, tracks, playlist))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Change {
    Like,
    Unlike,
    Add,
    Remove,
}

impl MarkifyApp {
    /// Whether a song is in Liked Songs, as far as the app knows
    pub fn is_liked(&self, uri: &str) -> bool {
        self.library.liked_uris.contains(uri)
    }

    /// Whether a song is in Liked Songs, once that's known
    pub fn liked_state(&self, uri: &str) -> Option<bool> {
        self.library.liked_known.then(|| self.is_liked(uri))
    }

    /// Changes to the library only come from the owner: a development run
    /// (steps or a screenshot) changes the fixture's, never a real account's
    pub(crate) fn writes_allowed(&mut self, cx: &mut Context<Self>) -> bool {
        if self.is_leaving() {
            return false;
        }
        let dev = crate::dev::open_request().is_some() || crate::dev::shot_requested();
        if dev && !crate::session::fixture_requested() {
            log::warn!("[write] refused: a development run changes the library only with MARKIFY_FIXTURE=1");
            self.show_toast("Library changes are off in a development run".into(), false, cx);
            return false;
        }
        true
    }

    /// ⌘S and the bar's heart: the playing song into Liked Songs, or out
    pub fn toggle_like_playing(&mut self, cx: &mut Context<Self>) {
        let Some(t) = self.now.track.clone() else { return };
        // A podcast episode or a local file has no place in Liked Songs
        if !t.uri.starts_with("spotify:track:") {
            return;
        }
        let Some(liked) = self.liked_state(&t.uri) else { return };
        self.set_liked(vec![t], !liked, cx);
    }

    /// Save songs to Liked Songs (`like`), or take them out. Songs already
    /// where they're meant to be are left as they are.
    /// A song whose last change is still on its way is left out: two in
    /// flight could land in either order.
    pub fn set_liked(&mut self, tracks: Vec<Track>, like: bool, cx: &mut Context<Self>) {
        if !self.library.liked_known || !self.writes_allowed(cx) {
            return;
        }
        let liking = &self.library.liking;
        let mut tracks: Vec<Track> = tracks
            .into_iter()
            .filter(|t| t.uri.starts_with("spotify:track:") && self.is_liked(&t.uri) != like && !liking.contains(&t.uri))
            .collect();
        let mut seen = std::collections::HashSet::new();
        tracks.retain(|t| seen.insert(t.uri.clone()));
        if tracks.is_empty() {
            return;
        }
        self.library.liking.extend(tracks.iter().map(|t| t.uri.clone()));
        self.show_liked(&tracks, like);
        cx.notify();
        let source = self.source.clone();
        let sent = tracks.clone();
        let task = cx.background_executor().spawn(async move {
            if like {
                source.save_tracks(&sent)
            } else {
                source.remove_saved_tracks(&sent.iter().map(|t| t.uri.clone()).collect::<Vec<_>>())
            }
        });
        let what = if like { Change::Like } else { Change::Unlike };
        self.push_task(cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                for t in &tracks {
                    this.library.liking.remove(&t.uri);
                }
                match result {
                    Ok(()) => this.show_toast(done_note(what, &tracks, "Liked Songs"), false, cx),
                    Err(e) => {
                        log::warn!("liked songs: {e:#}");
                        this.show_liked(&tracks, !like);
                        let why = crate::session::Problem::classify(&e).in_sentence();
                        this.show_toast(failed_note(what, &tracks, "Liked Songs", &why), false, cx);
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// What the app shows once `tracks` are liked (or not): the heart, the
    /// Liked Songs list and count, and its page when it's on screen
    fn show_liked(&mut self, tracks: &[Track], like: bool) {
        let lib = &mut self.library;
        let uris: std::collections::HashSet<&str> = tracks.iter().map(|t| t.uri.as_str()).collect();
        if like {
            for t in tracks {
                lib.liked_uris.insert(t.uri.clone());
            }
            lib.liked.retain(|t| !uris.contains(t.uri.as_str()));
            lib.liked.splice(0..0, tracks.iter().cloned());
            lib.liked.truncate(LIKED_PREVIEW);
            lib.liked_count += tracks.len();
        } else {
            for t in tracks {
                lib.liked_uris.remove(&t.uri);
            }
            lib.liked.retain(|t| !uris.contains(t.uri.as_str()));
            lib.liked_count = lib.liked_count.saturating_sub(tracks.len());
        }
        let on_page = matches!(&self.page, Page::Playlist(p) if p.uri == LIKED_SONGS);
        if on_page {
            let picked = self.picked_uris();
            if let Page::Playlist(p) = &mut self.page {
                let p = Rc::make_mut(p);
                p.tracks.retain(|t| !uris.contains(t.uri.as_str()));
                if like {
                    p.tracks.splice(0..0, tracks.iter().cloned());
                }
                p.track_count = p.tracks.len() as u32;
            }
            self.repick(picked);
        }
    }

    /// The owner's playlists they can add songs to, in their library order
    pub fn playlist_targets(&self) -> Vec<Playlist> {
        self.library.playlists.iter().filter(|p| p.editable).cloned().collect()
    }

    /// Add songs to the end of one of the owner's playlists
    pub fn add_to_playlist(&mut self, playlist: Playlist, tracks: Vec<Track>, cx: &mut Context<Self>) {
        if !self.writes_allowed(cx) {
            return;
        }
        let tracks: Vec<Track> = tracks.into_iter().filter(|t| t.uri.starts_with("spotify:track:")).collect();
        if tracks.is_empty() {
            return;
        }
        self.show_added(&playlist.uri, &tracks, true);
        cx.notify();
        let (uri, sent) = (playlist.uri.clone(), tracks.clone());
        self.write_playlist(
            &playlist.uri.clone(),
            move |s| s.add_to_playlist(&uri, &sent),
            move |this, answer, cx| match answer {
                Ok(()) => this.write_landed(done_note(Change::Add, &tracks, &playlist.name), cx),
                Err(e) => {
                    this.show_added(&playlist.uri, &tracks, false);
                    this.write_refused(failed(Change::Add, &tracks, &playlist.name), &e, true, cx);
                }
            },
            cx,
        );
    }

    /// Songs dropped on a sidebar playlist
    pub fn drop_on_playlist(&mut self, uri: &str, tracks: Vec<Track>, cx: &mut Context<Self>) {
        if let Some(p) = self.library.playlists.iter().find(|p| p.uri == uri && p.editable).cloned() {
            self.add_to_playlist(p, tracks, cx);
        }
    }

    /// The count in the library (and the page, when it's on screen) once
    /// `tracks` are added to `playlist`, or that add is taken back
    fn show_added(&mut self, playlist: &str, tracks: &[Track], added: bool) {
        let n = tracks.len() as u32;
        if let Some(p) = self.library.playlists.iter_mut().find(|p| p.uri == playlist) {
            p.track_count = if added { p.track_count + n } else { p.track_count.saturating_sub(n) };
        }
        if let Page::Playlist(p) = &mut self.page {
            if p.uri == playlist {
                let p = Rc::make_mut(p);
                if added {
                    p.tracks.extend(tracks.iter().cloned());
                } else {
                    // The last copies of these songs: the ones this add put there
                    for t in tracks.iter().rev() {
                        if let Some(i) = p.tracks.iter().rposition(|x| x.uri == t.uri) {
                            p.tracks.remove(i);
                        }
                    }
                }
                p.track_count = p.tracks.len() as u32;
            }
        }
    }

    /// The playlist on screen, when the owner can take songs out of it
    pub fn editable_page(&self) -> Option<Rc<Playlist>> {
        match &self.page {
            Page::Playlist(p) if p.editable && p.uri != LIKED_SONGS => Some(p.clone()),
            _ => None,
        }
    }

    /// Take the picked rows (`rows`, indices into `on`'s songs) out of the
    /// playlist on screen. Refused if the page changed since the rows were
    /// picked (a sync reloaded it, another remove came back): the rows
    /// could name other songs now.
    pub fn remove_from_playlist(&mut self, on: Rc<Playlist>, rows: Vec<usize>, cx: &mut Context<Self>) {
        let Some(playlist) = self.editable_page() else { return };
        if !Rc::ptr_eq(&playlist, &on) {
            self.show_toast(format!("{} changed. Try again", playlist.name), false, cx);
            return;
        }
        if !self.writes_allowed(cx) {
            return;
        }
        let picked = PlaylistRow::of(&playlist.tracks, &rows);
        if picked.is_empty() {
            return;
        }
        let tracks: Vec<Track> = rows.iter().filter_map(|&i| playlist.tracks.get(i).cloned()).collect();
        // Shown at once: the rows go, the selection with them
        let mut after = (*playlist).clone();
        if PlaylistRow::remove_from(&picked, &mut after.tracks).is_err() {
            return;
        }
        let left = after.tracks.len();
        after.track_count = left as u32;
        self.send_move(cx);
        let after = Rc::new(after);
        self.page = Page::Playlist(after.clone());
        // The keyboard stays where the first row was
        self.sel.clear();
        self.sel.cursor = rows.iter().min().map(|&i| i.min(left.saturating_sub(1))).filter(|_| left > 0);
        let n = picked.len() as u32;
        if let Some(p) = self.library.playlists.iter_mut().find(|p| p.uri == playlist.uri) {
            p.track_count = p.track_count.saturating_sub(n);
        }
        cx.notify();
        let uri = playlist.uri.clone();
        self.write_playlist(
            &playlist.uri.clone(),
            move |s| s.remove_from_playlist(&uri, &picked),
            move |this, answer, cx| match answer {
                Ok(()) => this.write_landed(done_note(Change::Remove, &tracks, &playlist.name), cx),
                Err(e) => {
                    if let Some(p) = this.library.playlists.iter_mut().find(|p| p.uri == playlist.uri) {
                        p.track_count += n;
                    }
                    // The rows come back as they were, if nothing else on
                    // the page changed since
                    let mut restored = true;
                    if let Page::Playlist(p) = &this.page {
                        if Rc::ptr_eq(p, &after) {
                            this.page = Page::Playlist(playlist.clone());
                            this.sel.clear();
                        } else {
                            restored = p.uri != playlist.uri;
                        }
                    }
                    this.write_refused(failed(Change::Remove, &tracks, &playlist.name), &e, restored, cx);
                }
            },
            cx,
        );
    }

    /// The page's picked rows and cursor, by URI (rows move under them)
    pub(crate) fn picked_uris(&self) -> (Vec<String>, Option<String>) {
        let Some((_, tracks)) = self.page_tracks() else { return (Vec::new(), None) };
        let uri = |i: usize| tracks.get(i).map(|t| t.uri.clone());
        (self.sel.indices().into_iter().filter_map(uri).collect(), self.sel.cursor.and_then(uri))
    }

    /// Pick the same songs again after the rows moved
    pub(crate) fn repick(&mut self, (picked, cursor): (Vec<String>, Option<String>)) {
        let Some((_, tracks)) = self.page_tracks() else { return };
        let uris: Vec<&str> = tracks.iter().map(|t| t.uri.as_str()).collect();
        let rows: Vec<usize> = picked.iter().filter_map(|u| crate::selection::position_of(uris.iter().copied(), Some(u))).collect();
        let cursor = crate::selection::position_of(uris.iter().copied(), cursor.as_deref());
        self.sel.restore(rows, cursor);
    }

    /// The menu entries that change the library for `tracks`: Liked Songs
    /// (save, or remove when every one is liked already), "Add to
    /// playlist" with a new one or the owner's, and "Remove from this
    /// playlist" for `rows` of the playlist on screen. `like_key` shows ⌘S
    /// beside the Liked Songs entry (the playing song's menus).
    pub fn save_entries(&self, tracks: &[Track], rows: Option<Vec<usize>>, like_key: bool) -> Vec<MenuEntry> {
        let tracks: Vec<Track> = tracks.iter().filter(|t| t.uri.starts_with("spotify:track:")).cloned().collect();
        if tracks.is_empty() {
            return Vec::new();
        }
        let mut entries = Vec::new();
        // Not before Liked Songs is known: a song already there would move
        if self.library.liked_known {
            let all_liked = tracks.iter().all(|t| self.is_liked(&t.uri));
            let key = like_key.then_some("⌘S");
            let liked = tracks.clone();
            entries.push(if all_liked {
                MenuEntry::Item("Remove from Liked Songs".into(), key, Rc::new(move |this, _, cx| this.set_liked(liked.clone(), false, cx)))
            } else {
                MenuEntry::Item("Save to Liked Songs".into(), key, Rc::new(move |this, _, cx| this.set_liked(liked.clone(), true, cx)))
            });
        }
        let made_of = tracks.clone();
        let mut list = vec![MenuEntry::Item("New playlist".into(), None, Rc::new(move |this, w, cx| this.new_playlist_dialog(made_of.clone(), w, cx)))];
        let targets = self.playlist_targets();
        if !targets.is_empty() {
            list.push(MenuEntry::Separator);
        }
        list.extend(targets.into_iter().map(|p| {
            let songs = tracks.clone();
            MenuEntry::Item(p.name.clone(), None, Rc::new(move |this, _, cx| this.add_to_playlist(p.clone(), songs.clone(), cx)))
        }));
        entries.push(MenuEntry::Submenu("Add to playlist".into(), list));
        if let (Some(rows), Some(on)) = (rows, self.editable_page()) {
            entries.push(MenuEntry::Item(
                "Remove from this playlist".into(),
                None,
                Rc::new(move |this, _, cx| this.remove_from_playlist(on.clone(), rows.clone(), cx)),
            ));
        }
        entries
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(name: &str) -> Track {
        Track {
            uri: format!("spotify:track:{name}"),
            name: name.into(),
            artists: vec![],
            album: Default::default(),
            duration_ms: 0,
            explicit: false,
            track_number: 1,
            disc_number: 1,
            playable: true,
        }
    }

    #[::core::prelude::v1::test]
    fn notes_name_one_song_or_count_them() {
        assert_eq!(done_note(Change::Like, &[t("a")], "Liked Songs"), "Added to Liked Songs");
        assert_eq!(done_note(Change::Unlike, &[t("a"), t("b")], "Liked Songs"), "Removed 2 songs from Liked Songs");
        assert_eq!(done_note(Change::Add, &[t("a"), t("b"), t("c")], "Deep Focus"), "Added 3 songs to Deep Focus");
        assert_eq!(done_note(Change::Remove, &[t("a")], "Deep Focus"), "Removed from Deep Focus");
        assert_eq!(
            failed_note(Change::Like, &[t("Harbor")], "Liked Songs", "you're offline"),
            "Couldn't save “Harbor” to Liked Songs: you're offline"
        );
        assert_eq!(failed_note(Change::Remove, &[t("a"), t("b")], "Mine", "x"), "Couldn't remove 2 songs from Mine: x");
    }
}
