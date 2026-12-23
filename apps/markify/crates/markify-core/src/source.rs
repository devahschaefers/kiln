//! Where the app's data comes from: the generated fixture library, or the
//! owner's real library through Spotify. Every call blocks; the app makes
//! them off the UI thread.
//!
//! Reads are most of it. The few writes (Liked Songs and the owner's own
//! playlists: [`Source::save_tracks`], [`Source::remove_saved_tracks`],
//! [`Source::add_to_playlist`], [`Source::remove_from_playlist`]) change the
//! owner's library and run only when the owner asks for them in the UI. A
//! source that can't change anything keeps the defaults, which refuse.
//!
//! **Plug point for real data:** implement [`Source`] (the live client, or a
//! local library mirror in front of it) and hand it to the app. Art comes
//! back as [`crate::Art::Urls`]; the app fetches covers through a separate
//! `Fn(&str) -> Result<Vec<u8>>` (see `markify::art::Fetch`).

use crate::model::*;
use anyhow::Result;
use std::collections::HashSet;

/// What a source that can't change the library says to a write
#[derive(Debug)]
pub struct ReadOnly;

impl std::fmt::Display for ReadOnly {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("this library can't be changed here")
    }
}

impl std::error::Error for ReadOnly {}

/// One row of a playlist, to take out: its song, and which of that song's
/// rows it is (0 for the first time the song appears in the playlist's
/// tracks as the source listed them). A playlist may hold a song twice;
/// counting rows of the same song, not all rows, keeps the right one even
/// when the source leaves items out (podcast episodes) or the list moved.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PlaylistRow {
    pub uri: String,
    pub nth: usize,
}

impl PlaylistRow {
    /// The rows at `indices` of `tracks` (indices past the end are skipped)
    pub fn of(tracks: &[Track], indices: &[usize]) -> Vec<PlaylistRow> {
        let mut out: Vec<PlaylistRow> = indices
            .iter()
            .filter_map(|&i| {
                let uri = &tracks.get(i)?.uri;
                let nth = tracks[..i].iter().filter(|t| &t.uri == uri).count();
                Some(PlaylistRow { uri: uri.clone(), nth })
            })
            .collect();
        out.sort_by(|a, b| (&a.uri, a.nth).cmp(&(&b.uri, b.nth)));
        out.dedup();
        out
    }

    /// Where `rows` sit in `items` (a playlist's item URIs in order, as
    /// stored): their indices, highest first, so taking them out one by
    /// one never moves the next. Errs on a row that isn't there (the
    /// playlist changed since it was listed).
    pub fn locate<'a>(rows: &[PlaylistRow], items: impl IntoIterator<Item = &'a str>) -> Result<Vec<usize>> {
        let mut seen: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
        let mut wanted: HashSet<(&str, usize)> = rows.iter().map(|r| (r.uri.as_str(), r.nth)).collect();
        let mut found = Vec::new();
        for (i, uri) in items.into_iter().enumerate() {
            let n = seen.entry(uri).or_insert(0);
            if wanted.remove(&(uri, *n)) {
                found.push(i);
            }
            *n += 1;
        }
        if let Some((uri, _)) = wanted.into_iter().next() {
            anyhow::bail!("{uri} isn't in the playlist any more");
        }
        found.sort_unstable_by(|a, b| b.cmp(a));
        Ok(found)
    }

    /// Take `rows` out of `tracks` (what a playlist looks like once they're out)
    pub fn remove_from(rows: &[PlaylistRow], tracks: &mut Vec<Track>) -> Result<()> {
        for i in Self::locate(rows, tracks.iter().map(|t| t.uri.as_str()))? {
            tracks.remove(i);
        }
        Ok(())
    }
}

pub trait Source: Send + Sync {
    fn me(&self) -> Result<User>;
    /// The owner's playlists (summaries, no tracks)
    fn playlists(&self) -> Result<Vec<Playlist>>;
    fn saved_albums(&self) -> Result<Vec<Album>>;
    fn followed_artists(&self) -> Result<Vec<Artist>>;
    /// Recently played tracks, newest first
    fn recently_played(&self) -> Result<Vec<Track>>;
    /// The same, each with the album, playlist or artist it was last
    /// played from, when the source knows
    fn recently_played_from(&self) -> Result<Vec<(Track, Option<String>)>> {
        Ok(self.recently_played()?.into_iter().map(|t| (t, None)).collect())
    }
    /// A playlist with its tracks ([`LIKED_SONGS`] for the saved tracks)
    fn playlist(&self, uri: &str) -> Result<Playlist>;
    fn album(&self, uri: &str) -> Result<Album>;
    fn artist(&self, uri: &str) -> Result<ArtistPage>;
    /// Artists whose listeners also like this one ("Fans also like"); empty
    /// when the source doesn't know. Slower than the artist's page: ask
    /// after it's drawn.
    fn related_artists(&self, _uri: &str) -> Result<Vec<Artist>> {
        Ok(Vec::new())
    }
    fn search(&self, query: &str) -> Result<SearchResults>;
    /// Personalized playlists made for the owner (daily mixes, weekly
    /// discoveries): shown in one quiet section on Home. Never editorial or
    /// promoted playlists.
    fn made_for_you(&self) -> Result<Vec<Playlist>> {
        Ok(Vec::new())
    }
    /// The owner's liked songs, most recently liked first, at most `limit`
    /// of them, and how many there are in all. Feeds the Liked Songs cover
    /// (the latest four covers), its count, and an artist page's "Your liked
    /// songs by …". The default reads the whole Liked Songs playlist; a live
    /// source can stop after `limit`.
    fn liked_preview(&self, limit: usize) -> Result<(usize, Vec<Track>)> {
        let all = self.playlist(crate::model::LIKED_SONGS)?.tracks;
        let count = all.len();
        Ok((count, all.into_iter().take(limit).collect()))
    }
    /// Every liked song's URI (the bar's heart, and whether a menu offers
    /// "Save" or "Remove"). The default reads the whole Liked Songs
    /// playlist; a live source needs only the URIs.
    fn liked_uris(&self) -> Result<HashSet<String>> {
        Ok(self.playlist(crate::model::LIKED_SONGS)?.tracks.into_iter().map(|t| t.uri).collect())
    }

    // --- Writes: only when the owner asks, never from tests against Spotify

    /// Add songs to Liked Songs, the first newest. Songs already there move
    /// to the top, as in Spotify's own apps.
    fn save_tracks(&self, _tracks: &[Track]) -> Result<()> {
        Err(ReadOnly.into())
    }
    /// Take songs out of Liked Songs (by URI)
    fn remove_saved_tracks(&self, _uris: &[String]) -> Result<()> {
        Err(ReadOnly.into())
    }
    /// Add songs to the end of one of the owner's playlists
    fn add_to_playlist(&self, _playlist: &str, _tracks: &[Track]) -> Result<()> {
        Err(ReadOnly.into())
    }
    /// Take rows out of one of the owner's playlists
    fn remove_from_playlist(&self, _playlist: &str, _rows: &[PlaylistRow]) -> Result<()> {
        Err(ReadOnly.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(uri: &str) -> Track {
        Track {
            uri: uri.into(),
            name: uri.into(),
            artists: vec![],
            album: AlbumRef::default(),
            duration_ms: 0,
            explicit: false,
            track_number: 0,
            disc_number: 0,
            playable: true,
        }
    }

    #[test]
    fn rows_count_repeats_of_their_own_song() {
        let list = vec![t("a"), t("b"), t("a"), t("c"), t("a")];
        let rows = PlaylistRow::of(&list, &[2, 3, 9]);
        assert_eq!(rows, vec![PlaylistRow { uri: "a".into(), nth: 1 }, PlaylistRow { uri: "c".into(), nth: 0 }]);
        // The stored list has an episode the page never showed: same rows
        let stored = ["a", "spotify:episode:x", "b", "a", "c", "a"];
        assert_eq!(PlaylistRow::locate(&rows, stored).unwrap(), vec![4, 3], "highest first");
        let mut after = list.clone();
        PlaylistRow::remove_from(&rows, &mut after).unwrap();
        assert_eq!(after.iter().map(|t| t.uri.as_str()).collect::<Vec<_>>(), vec!["a", "b", "a"]);
    }

    #[test]
    fn a_row_that_left_the_playlist_is_an_error() {
        let rows = vec![PlaylistRow { uri: "a".into(), nth: 2 }];
        assert!(PlaylistRow::locate(&rows, ["a", "a"]).is_err());
        assert!(PlaylistRow::locate(&[], ["a"]).unwrap().is_empty());
    }

    struct Reads;
    impl Source for Reads {
        fn me(&self) -> Result<User> {
            Ok(User::default())
        }
        fn playlists(&self) -> Result<Vec<Playlist>> {
            Ok(vec![])
        }
        fn saved_albums(&self) -> Result<Vec<Album>> {
            Ok(vec![])
        }
        fn followed_artists(&self) -> Result<Vec<Artist>> {
            Ok(vec![])
        }
        fn recently_played(&self) -> Result<Vec<Track>> {
            Ok(vec![])
        }
        fn playlist(&self, uri: &str) -> Result<Playlist> {
            Ok(Playlist { uri: uri.into(), tracks: vec![t("x"), t("y")], ..Default::default() })
        }
        fn album(&self, _: &str) -> Result<Album> {
            Ok(Album::default())
        }
        fn artist(&self, _: &str) -> Result<ArtistPage> {
            Ok(ArtistPage::default())
        }
        fn search(&self, _: &str) -> Result<SearchResults> {
            Ok(SearchResults::default())
        }
    }

    #[test]
    fn a_read_only_source_refuses_every_write() {
        let s = Reads;
        assert!(s.save_tracks(&[t("x")]).unwrap_err().is::<ReadOnly>());
        assert!(s.remove_saved_tracks(&["x".into()]).unwrap_err().is::<ReadOnly>());
        assert!(s.add_to_playlist("p", &[t("x")]).unwrap_err().is::<ReadOnly>());
        assert!(s.remove_from_playlist("p", &[]).unwrap_err().is::<ReadOnly>());
        assert_eq!(s.liked_uris().unwrap(), ["x".to_string(), "y".to_string()].into_iter().collect());
    }
}
