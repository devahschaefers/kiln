//! Shared test helpers: syncing from the fake API and checking the store mirrors it.
#![allow(dead_code)]

use markify_library::fake::{
    synthetic, FakeClient, FakeContent, FakeSource, FakeSpotify, Rng, SyntheticSpec,
};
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

/// Sync through the core-shaped client (Spotify's own endpoints, as `Live` reads them)
pub fn sync_client(lib: &mut Library, api: &FakeSpotify, now: Millis) -> SyncReport {
    lib.sync_typed(&FakeClient(api), &opts(now), &mut |_| {})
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
    mirrors(lib, api, true)
}

/// The same, except that entries saved in the same second may be in any
/// order (sources without a newest-first order, like Spotify's collection pager)
pub fn assert_mirrors_any_ties(lib: &Library, api: &FakeSpotify) {
    mirrors(lib, api, false)
}

/// Group runs with the same date and sort each by URI
fn tie_sorted(v: &[(String, Millis)]) -> Vec<(String, Millis)> {
    let mut v = v.to_vec();
    v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    v
}

fn mirrors(lib: &Library, api: &FakeSpotify, exact_ties: bool) {
    let remote = api.lib().clone();
    let order = |v: Vec<(String, Millis)>| if exact_ties { v } else { tie_sorted(&v) };

    // Liked Songs, in order, with their dates
    let liked: Vec<(String, Millis)> = lib
        .liked_songs(LikedSort::DateAdded, SortDir::Desc, 0, 1_000_000)
        .unwrap()
        .into_iter()
        .map(|t| (t.uri, t.liked_at.unwrap()))
        .collect();
    let expected: Vec<(String, Millis)> = remote
        .liked
        .iter()
        .map(|(id, at)| (format!("spotify:track:{id}"), *at))
        .collect();
    assert_eq!(liked.len(), expected.len(), "liked count");
    assert_eq!(order(liked), order(expected), "liked order");

    // Saved albums, in order
    let saved: Vec<(String, Millis)> = lib
        .saved_albums(AlbumSort::DateAdded, 0, 100_000)
        .unwrap()
        .into_iter()
        .map(|a| (a.uri, a.saved_at.unwrap()))
        .collect();
    let expected: Vec<(String, Millis)> = remote
        .saved_albums
        .iter()
        .map(|(id, at)| (format!("spotify:album:{id}"), *at))
        .collect();
    assert_eq!(order(saved), order(expected), "saved albums");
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

/// Random edits to the fake library (likes, unlikes, saves, follows, playlist
/// edits, new and removed playlists, plays)
pub fn mutate(api: &FakeSpotify, rng: &mut Rng, now: Millis) {
    let mut l = api.lib();
    let track_ids: Vec<String> = l.tracks.keys().cloned().collect();
    let album_ids: Vec<String> = l.albums.keys().cloned().collect();
    let artist_ids: Vec<String> = l.artists.keys().cloned().collect();
    for k in 0..rng.below(8) {
        let t = rng.pick(&track_ids).clone();
        l.like(&t, now + k as Millis * 1000);
    }
    for _ in 0..rng.below(6) {
        if !l.liked.is_empty() {
            let i = rng.below(l.liked.len());
            let t = l.liked[i].0.clone();
            l.unlike(&t);
        }
    }
    if rng.chance(0.5) {
        let a = rng.pick(&album_ids).clone();
        l.save_album(&a, now);
    }
    if rng.chance(0.4) && !l.saved_albums.is_empty() {
        let i = rng.below(l.saved_albums.len());
        let a = l.saved_albums[i].0.clone();
        l.unsave_album(&a);
    }
    if rng.chance(0.5) {
        let a = rng.pick(&artist_ids).clone();
        l.follow(&a);
    }
    if rng.chance(0.3) && !l.followed.is_empty() {
        let i = rng.below(l.followed.len());
        let a = l.followed[i].clone();
        l.unfollow(&a);
    }
    let n = l.playlists.len();
    for _ in 0..rng.below(3) {
        if n == 0 {
            break;
        }
        let pid = l.playlists[rng.below(n)].id.clone();
        let t = rng.pick(&track_ids).clone();
        let choice = rng.below(5);
        let p = l.playlist_mut(&pid);
        match choice {
            0 => p.push(&t, now, "owner"),
            1 if !p.items.is_empty() => {
                let i = rng.below(p.items.len());
                p.remove(i)
            }
            2 if p.items.len() > 2 => p.swap(0, 1),
            3 => p.push_content(FakeContent::Missing, now, "owner"),
            _ => p.rename(&format!("Renamed {}", rng.below(1000))),
        }
    }
    if rng.chance(0.2) {
        let id = l.add_playlist("Brand New", "owner", "The Owner");
        let t = rng.pick(&track_ids).clone();
        l.playlist_mut(&id).push(&t, now, "owner");
    }
    if rng.chance(0.15) && n > 3 {
        let id = l.playlists[rng.below(n)].id.clone();
        l.remove_playlist(&id);
    }
    for k in 0..rng.below(4) {
        let t = rng.pick(&track_ids).clone();
        l.play(&t, now + k as Millis * 200_000, None);
    }
}
