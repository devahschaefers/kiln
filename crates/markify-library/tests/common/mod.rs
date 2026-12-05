//! Shared test helpers: syncing from the fake API and checking the store mirrors it.
#![allow(dead_code)]

use markify_library::fake::{synthetic, FakeContent, FakeSource, FakeSpotify, SyntheticSpec};
use markify_library::*;

pub const NOW: Millis = 1_764_892_800_000; // 2025-12-05T00:00:00Z

pub fn opts(now: Millis) -> SyncOptions {
    SyncOptions {
        now: Some(now),
        full_rescan_after: None,
        max_retry_wait: std::time::Duration::ZERO,
        ..Default::default()
    }
}

pub fn sync(lib: &mut Library, api: &FakeSpotify, now: Millis) -> SyncReport {
    lib.sync(&FakeSource(api), &opts(now), &mut |_| {})
        .expect("sync")
}

pub fn small_spec(tracks: usize, seed: u64) -> SyntheticSpec {
    SyntheticSpec {
        tracks,
        saved_albums: tracks / 30,
        playlists: 10,
        followed_artists: 20,
        plays: 30,
        seed,
        now: NOW,
        ..Default::default()
    }
}

pub fn fake(tracks: usize, seed: u64) -> FakeSpotify {
    FakeSpotify::new(synthetic(&small_spec(tracks, seed)))
}

/// Requests whose path starts with `prefix`
pub fn count(api: &FakeSpotify, prefix: &str) -> usize {
    api.requests()
        .iter()
        .filter(|r| r.starts_with(prefix))
        .count()
}

/// The store holds exactly what the fake API serves
pub fn assert_mirrors(lib: &Library, api: &FakeSpotify) {
    let remote = api.lib().clone();

    // Liked Songs, in order
    let liked: Vec<String> = lib
        .liked_songs(LikedSort::DateAdded, SortDir::Desc, 0, 1_000_000)
        .unwrap()
        .into_iter()
        .map(|t| t.uri)
        .collect();
    let expected: Vec<String> = remote
        .liked
        .iter()
        .map(|(id, _)| format!("spotify:track:{id}"))
        .collect();
    assert_eq!(liked.len(), expected.len(), "liked count");
    assert_eq!(liked, expected, "liked order");
    for (t, (_, at)) in lib
        .liked_songs(LikedSort::DateAdded, SortDir::Desc, 0, 1_000_000)
        .unwrap()
        .iter()
        .zip(&remote.liked)
    {
        assert_eq!(t.liked_at, Some(*at), "liked_at of {}", t.uri);
    }

    // Saved albums, in order
    let saved: Vec<String> = lib
        .saved_albums(AlbumSort::DateAdded, 0, 100_000)
        .unwrap()
        .into_iter()
        .map(|a| a.uri)
        .collect();
    let expected: Vec<String> = remote
        .saved_albums
        .iter()
        .map(|(id, _)| format!("spotify:album:{id}"))
        .collect();
    assert_eq!(saved, expected, "saved albums");
    for (id, _) in &remote.saved_albums {
        let page = lib
            .album(&format!("spotify:album:{id}"))
            .unwrap()
            .expect("saved album page");
        assert!(page.complete, "saved album complete");
        let want: Vec<String> = remote.albums[id]
            .track_ids
            .iter()
            .map(|t| format!("spotify:track:{t}"))
            .collect();
        let got: Vec<String> = page.tracks.iter().map(|t| t.uri.clone()).collect();
        assert_eq!(got, want, "album tracks");
    }

    // Playlists, sidebar order, names, items
    let pls = lib.library_playlists().unwrap();
    let names: Vec<(String, String)> = pls
        .iter()
        .map(|p| (p.uri.clone(), p.name.clone()))
        .collect();
    let expected: Vec<(String, String)> = remote
        .playlists
        .iter()
        .map(|p| (format!("spotify:playlist:{}", p.id), p.name.clone()))
        .collect();
    assert_eq!(names, expected, "playlists");
    for p in &remote.playlists {
        let uri = format!("spotify:playlist:{}", p.id);
        let tracks = lib.playlist_tracks(&uri, 0, 100_000).unwrap();
        let got: Vec<(u32, String)> = tracks
            .iter()
            .map(|t| (t.position.unwrap(), t.uri.clone()))
            .collect();
        let want: Vec<(u32, String)> = p
            .items
            .iter()
            .enumerate()
            .filter_map(|(i, it)| match &it.content {
                FakeContent::Track(id) => Some((i as u32, format!("spotify:track:{id}"))),
                FakeContent::Local { name, artist } => Some((
                    i as u32,
                    format!(
                        "spotify:local:{}::{}:200",
                        artist.replace(' ', "+"),
                        name.replace(' ', "+")
                    ),
                )),
                _ => None,
            })
            .collect();
        assert_eq!(got, want, "items of {}", p.name);
        let page = lib.playlist_page(&uri, 1).unwrap().unwrap();
        assert!(page.complete, "playlist {} complete", p.name);
        assert_eq!(page.playlist.total_tracks as usize, p.items.len());
    }

    // Followed artists
    let mut got: Vec<String> = lib
        .followed_artists()
        .unwrap()
        .into_iter()
        .map(|a| a.uri)
        .collect();
    let mut want: Vec<String> = remote
        .followed
        .iter()
        .map(|a| format!("spotify:artist:{a}"))
        .collect();
    got.sort();
    want.sort();
    assert_eq!(got, want, "followed artists");
}
