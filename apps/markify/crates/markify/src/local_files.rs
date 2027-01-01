//! The owner's own music files in the app. Local Files is the first of the
//! library's playlists (the app puts it there, so it's listed whatever
//! Spotify answers), which gives it the sidebar, the Library page, ⌘K and
//! the keys of any other. Its page can also choose the folder and read it
//! again. Songs of it that are in Spotify's playlists play where they are.

use crate::app::*;
use crate::interact::MenuEntry;
use crate::views::pages::{query_words, word_match};
use crate::views::states::message;
use gpui_kit::*;
use hearth::widgets::*;
use hearth::zoom::px;
use markify_core::local_files::library::local_files_playlist;
use markify_core::local_files::{is_local, Absence, FolderProblem, LOCAL_FILES};
use markify_core::{Playlist, SearchResults, Track};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

/// How many of Library Search's songs are kept for files when the library's
/// own matches would fill the list
const FILES_FOUND: usize = 3;

/// `path` with the home folder as `~`
fn shown_path(path: &Path) -> String {
    let home = kiln_core::dirs::home();
    match home.as_deref().and_then(|home| path.strip_prefix(home).ok()) {
        Some(inside) => format!("~/{}", inside.display()),
        None => path.display().to_string(),
    }
}

/// How well a song answers a search: in its name (0), or with its artists
/// and album (1)
fn song_match(words: &[String], t: &Track) -> Option<u8> {
    word_match(words, &t.name, &format!("{} {}", t.artist_names(), t.album.name))
}

/// The library's matches (`found`) and the folder's (`files`) as one list of
/// at most `limit`: files lead where they match better than the library's
/// best does, and follow otherwise
fn with_files(words: &[String], found: Vec<Track>, mut files: Vec<Track>, limit: usize) -> Vec<Track> {
    files.sort_by_key(|t| song_match(words, t));
    let best = found.first().map(|t| song_match(words, t).unwrap_or(u8::MAX));
    let leads = |t: &Track| best.is_none_or(|best| song_match(words, t).is_some_and(|rank| rank < best));
    let room = limit.saturating_sub(found.len()).max(FILES_FOUND);
    files.truncate(room);
    let (first, last): (Vec<Track>, Vec<Track>) = files.into_iter().partition(leads);
    let kept = limit.saturating_sub(first.len() + last.len());
    first.into_iter().chain(found.into_iter().take(kept)).chain(last).collect()
}

impl Library {
    /// Where the owner's playlists from Spotify begin, after Local Files
    pub fn first_of_spotifys(&self) -> usize {
        self.playlists.first().is_some_and(|p| p.uri == LOCAL_FILES) as usize
    }
}

/// Why a song can't be played: on its row, and in the row's tooltip
pub(crate) struct WhyUnavailable {
    pub short: &'static str,
    pub in_full: &'static str,
}

/// Finds a playlist by its URI
type StoredPlaylists = Arc<dyn Fn(&str) -> Option<Playlist> + Send + Sync>;

impl MarkifyApp {
    /// Read the folder, and keep what shows it up to date from now on
    pub(crate) fn follow_local_files(&mut self, cx: &mut Context<Self>) {
        let Some(songs) = self.local_songs.clone() else { return };
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<()>();
        songs.on_change(move || {
            let _ = tx.unbounded_send(());
        });
        self.push_task(cx.spawn(async move |this, cx| {
            use futures::StreamExt;
            while rx.next().await.is_some() {
                while rx.try_recv().is_ok() {}
                if this.update(cx, |this, cx| this.local_files_changed(cx)).is_err() {
                    break;
                }
            }
        }));
        self.list_local_files();
        songs.read_in_background();
    }

    /// Local Files, first among the library's playlists
    pub(crate) fn list_local_files(&mut self) {
        let Some(songs) = &self.local_songs else { return };
        let listed = Playlist { tracks: Vec::new(), ..local_files_playlist(songs) };
        self.library.playlists.retain(|p| p.uri != LOCAL_FILES);
        self.library.playlists.insert(0, listed);
    }

    /// The folder was read, or is about to be: what's on screen follows,
    /// with nothing asked of Spotify
    pub(crate) fn local_files_changed(&mut self, cx: &mut Context<Self>) {
        let Some(songs) = self.local_songs.clone() else { return };
        cx.notify();
        if songs.contents().reading {
            return;
        }
        self.list_local_files();
        songs.resolve_all(&mut self.library.liked);
        songs.resolve_all(&mut self.library.recent);
        let picked = self.picked_uris();
        if let Page::Playlist(page) = &mut self.page {
            if page.uri == LOCAL_FILES {
                *page = Rc::new(local_files_playlist(&songs));
                self.repick(picked);
            } else if page.tracks.iter().any(|t| is_local(&t.uri)) {
                songs.resolve_all(&mut Rc::make_mut(page).tracks);
            }
        }
        if !self.lib_search.query.is_empty() {
            self.run_library_search(self.lib_search.query.clone(), cx);
        }
    }

    /// Whether a song is a file on this Mac (Spotify's playback isn't needed
    /// for it)
    pub(crate) fn plays_from_file(&self, track: &Track) -> bool {
        self.local_songs.as_ref().is_some_and(|songs| songs.file(&track.uri).is_some())
    }

    /// [`MarkifyApp::can_play`], for one song: a file always can
    pub(crate) fn can_play_song(&mut self, track: Option<&Track>, cx: &mut Context<Self>) -> bool {
        track.is_some_and(|t| self.plays_from_file(t)) || self.can_play(cx)
    }

    /// Why a song's row is grey
    pub(crate) fn why_unavailable(&self, track: &Track) -> WhyUnavailable {
        let songs = self.local_songs.as_ref().filter(|songs| songs.contents().read);
        let (short, in_full) = match songs.and_then(|songs| songs.absence(&track.uri)) {
            Some(Absence::Missing) => ("No file", "Not in your Local Files folder"),
            Some(Absence::Ambiguous) => ("Several files match", "Several files in your Local Files folder match"),
            None if is_local(&track.uri) => ("Not available", "A file on a computer"),
            None => ("Not available", "Not available in your country"),
        };
        WhyUnavailable { short, in_full }
    }

    /// A playlist as the mirror has it, for when Spotify can't be asked
    pub(crate) fn stored_playlists(&self) -> StoredPlaylists {
        let mirror = self.mirror.as_ref().map(|m| m.source.clone());
        let songs = self.local_songs.clone();
        Arc::new(move |uri| {
            let mut playlist = mirror.as_ref()?.stored_playlist(uri)?;
            if let Some(songs) = &songs {
                songs.resolve_all(&mut playlist.tracks);
            }
            Some(playlist)
        })
    }

    /// Library Search's answer with the folder's songs, and Local Files
    /// itself, in it
    pub(crate) fn with_local_matches(&self, query: &str, mut found: SearchResults) -> SearchResults {
        let Some(songs) = &self.local_songs else { return found };
        let words = query_words(query);
        songs.resolve_all(&mut found.tracks);
        // One that's in a playlist too shows once
        let listed: Vec<PathBuf> = found.tracks.iter().filter_map(|t| songs.file(&t.uri)).collect();
        let files = songs.contents().tracks;
        let files = files.iter().filter(|t| song_match(&words, t).is_some() && !songs.file(&t.uri).is_some_and(|f| listed.contains(&f)));
        found.tracks = with_files(&words, std::mem::take(&mut found.tracks), files.cloned().collect(), LIB_SEARCH_SONGS);
        let list = self.library.playlists.first().filter(|p| p.uri == LOCAL_FILES && word_match(&words, &p.name, "").is_some());
        if let Some(list) = list.filter(|_| found.playlists.iter().all(|p| p.uri != LOCAL_FILES)) {
            found.playlists.insert(0, list.clone());
        }
        found
    }

    /// Ask for the folder the owner's music is in, and read it
    pub(crate) fn choose_local_folder(&mut self, cx: &mut Context<Self>) {
        let Some(songs) = self.local_songs.clone() else { return };
        let chosen = cx.prompt_for_paths(PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some("Choose".into()) });
        self.push_task(cx.spawn(async move |_, _| {
            if let Ok(Ok(Some(paths))) = chosen.await {
                if let Some(folder) = paths.into_iter().next() {
                    songs.choose_folder(folder);
                }
            }
        }));
    }

    pub(crate) fn rescan_local_files(&mut self, cx: &mut Context<Self>) {
        if let Some(songs) = &self.local_songs {
            songs.read_in_background();
            cx.notify();
        }
    }

    /// What can be done with the folder, for Local Files' menus
    pub(crate) fn local_files_entries(&self) -> Vec<MenuEntry> {
        let Some(songs) = &self.local_songs else { return Vec::new() };
        let mut entries = vec![
            MenuEntry::Item("Choose folder…".into(), None, Rc::new(|this, _, cx| this.choose_local_folder(cx))),
            MenuEntry::Item("Rescan".into(), None, Rc::new(|this, _, cx| this.rescan_local_files(cx))),
        ];
        let folder = songs.folder();
        if songs.contents().problem.is_none() {
            entries.push(MenuEntry::Item("Show in Finder".into(), None, Rc::new(move |_, _, cx| cx.reveal_path(&folder))));
        }
        entries
    }

    /// The facts under Local Files' title: where, and then how much
    pub(crate) fn local_folder_facts(&self, count: String) -> (String, Vec<String>) {
        let Some(songs) = &self.local_songs else { return (String::new(), vec![count]) };
        let contents = songs.contents();
        let mut facts = Vec::new();
        if !contents.tracks.is_empty() {
            facts.push(count);
        }
        if contents.reading {
            facts.push("Reading…".into());
        } else if !contents.left_out.is_empty() {
            facts.push(format!("{} can't be played", hearth::music::fmt_count(contents.left_out.len(), "file", "files")));
        }
        (shown_path(&songs.folder()), facts)
    }

    /// Local Files with no songs to show: why, and what to do about it
    pub(crate) fn local_files_state(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let contents = self.local_songs.as_ref()?.contents();
        if !contents.tracks.is_empty() {
            return None;
        }
        if !contents.read {
            return Some(crate::views::states::breathing("local-ghost", self.ghost_rows(true)));
        }
        let (icon, title, detail) = match &contents.problem {
            Some(FolderProblem::NotThere) => ("icons/folder.svg", "Folder not found", String::new()),
            Some(FolderProblem::Unreadable(why)) => ("icons/circle-alert.svg", "Can't read this folder", why.clone()),
            None => ("icons/music.svg", "No music in this folder", String::new()),
        };
        let actions = div()
            .flex()
            .gap(px(8.))
            .child(primary_button("local-choose", "Choose folder…", true, Box::new(cx.listener(|this, _, _, cx| this.choose_local_folder(cx)))))
            .child(outline_button("local-rescan", "Rescan", Box::new(cx.listener(|this, _, _, cx| this.rescan_local_files(cx)))));
        Some(message(icon, title, detail, Some(actions.into_any_element())).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(name: &str, artist: &str) -> Track {
        Track { uri: format!("spotify:track:{name}"), name: name.into(), artists: vec![markify_core::ArtistRef { uri: String::new(), name: artist.into() }], ..blank() }
    }

    fn blank() -> Track {
        Track { uri: String::new(), name: String::new(), artists: vec![], album: Default::default(), duration_ms: 0, explicit: false, track_number: 1, disc_number: 1, playable: true }
    }

    fn names(tracks: &[Track]) -> Vec<&str> {
        tracks.iter().map(|t| t.name.as_str()).collect()
    }

    #[::core::prelude::v1::test]
    fn a_file_leads_a_search_only_when_it_matches_better() {
        let words = query_words("rain");
        let by_artist = vec![song("Morning", "Rain Club"), song("Evening", "Rain Club")];
        let files = vec![song("Other", "Rain Band"), song("Rain Song", "Nora Vale")];
        assert_eq!(names(&with_files(&words, by_artist, files.clone(), 8)), ["Rain Song", "Morning", "Evening", "Other"]);
        let by_name = vec![song("Rain", "A"), song("Rainy Day", "B")];
        assert_eq!(names(&with_files(&words, by_name, files.clone(), 8)), ["Rain", "Rainy Day", "Rain Song", "Other"]);
        assert_eq!(names(&with_files(&words, vec![], files, 8)), ["Rain Song", "Other"]);
    }

    #[::core::prelude::v1::test]
    fn files_are_found_past_a_full_list() {
        let words = query_words("rain");
        let found: Vec<Track> = (0..8).map(|i| song(&format!("Rain {i}"), "A")).collect();
        let files: Vec<Track> = (0..5).map(|i| song(&format!("Rain file {i}"), "B")).collect();
        let list = with_files(&words, found, files, 8);
        assert_eq!(names(&list), ["Rain 0", "Rain 1", "Rain 2", "Rain 3", "Rain 4", "Rain file 0", "Rain file 1", "Rain file 2"]);
    }
}
