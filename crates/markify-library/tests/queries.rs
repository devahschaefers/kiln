//! The UI's queries, and the database file itself (migrations, WAL, reopening)

mod common;

use common::*;
use markify_library::fake::{synthetic, FakeSpotify, SyntheticSpec};
use markify_library::*;
use std::collections::HashSet;

fn synced(tracks: usize, seed: u64) -> (FakeSpotify, Library) {
    // 40 playlists: some of each kind (owned, followed, Daily Mixes, editorial)
    let api = FakeSpotify::new(synthetic(&SyntheticSpec {
        playlists: 40,
        ..small_spec(tracks, seed)
    }));
    let mut lib = Library::open_in_memory().unwrap();
    sync(&mut lib, &api, NOW);
    (api, lib)
}

#[test]
fn liked_songs_sort_and_page() {
    let (_, lib) = synced(900, 31);
    let n = lib.liked_count().unwrap() as usize;
    for sort in [
        LikedSort::DateAdded,
        LikedSort::Title,
        LikedSort::Artist,
        LikedSort::Album,
    ] {
        let asc = lib.liked_songs(sort, SortDir::Asc, 0, 100_000).unwrap();
        let desc = lib.liked_songs(sort, SortDir::Desc, 0, 100_000).unwrap();
        assert_eq!(asc.len(), n);
        let mut reversed = desc.clone();
        reversed.reverse();
        assert_eq!(asc, reversed, "{sort:?}: descending is the exact reverse");
        let key = |t: &TrackRow| -> String {
            match sort {
                LikedSort::DateAdded => format!("{:020}", t.liked_at.unwrap()),
                LikedSort::Title => fold(&t.name),
                LikedSort::Artist => fold(&t.artists[0].name),
                LikedSort::Album => fold(&t.album.as_ref().unwrap().name),
            }
        };
        assert!(
            asc.windows(2).all(|w| key(&w[0]) <= key(&w[1])),
            "{sort:?} ascending"
        );
        // Pages stitch together without gaps or repeats
        let mut paged = Vec::new();
        let mut offset = 0;
        loop {
            let page = lib.liked_songs(sort, SortDir::Desc, offset, 37).unwrap();
            if page.is_empty() {
                break;
            }
            offset += page.len() as u32;
            paged.extend(page);
        }
        assert_eq!(paged, desc, "{sort:?} paging");
    }
    // Within an album, artist order follows the record
    let by_artist = lib
        .liked_songs(LikedSort::Artist, SortDir::Asc, 0, 100_000)
        .unwrap();
    for w in by_artist.windows(2) {
        if w[0].album == w[1].album && w[0].artists[0] == w[1].artists[0] {
            assert!((w[0].disc_number, w[0].track_number) <= (w[1].disc_number, w[1].track_number));
        }
    }
    // Liked Songs as a playlist
    let page = lib.playlist_page(LIKED_SONGS, 10).unwrap().unwrap();
    assert_eq!(page.playlist.total_tracks as usize, n);
    assert_eq!(page.playlist.kind, PlaylistKind::LikedSongs);
    assert_eq!(
        page.tracks,
        lib.liked_songs(LikedSort::DateAdded, SortDir::Desc, 0, 10)
            .unwrap()
    );
}

#[test]
fn home_sections() {
    let (api, mut lib) = synced(900, 32);
    let home = lib.home(50).unwrap();

    // Your playlists: the owner's and followed ones, most recently changed first
    assert!(!home.your_playlists.is_empty());
    assert!(home
        .your_playlists
        .iter()
        .all(|p| matches!(p.kind, PlaylistKind::Own | PlaylistKind::Followed)));
    let times: Vec<Millis> = home
        .your_playlists
        .iter()
        .map(|p| p.modified_at.unwrap())
        .collect();
    assert!(times.windows(2).all(|w| w[0] >= w[1]), "{times:?}");

    // Made for you: personalized only, never editorial
    assert!(!home.made_for_you.is_empty());
    assert!(home
        .made_for_you
        .iter()
        .all(|p| p.kind == PlaylistKind::Personalized));
    assert!(home
        .made_for_you
        .iter()
        .any(|p| p.name.starts_with("Daily Mix")));
    let editorial = lib
        .library_playlists()
        .unwrap()
        .into_iter()
        .filter(|p| p.kind == PlaylistKind::Editorial)
        .count();
    assert!(
        editorial > 0,
        "the synthetic library has editorial playlists"
    );

    // Jump back in: one card per context, newest first, nothing editorial
    let uris: Vec<&str> = home.jump_back_in.iter().map(|e| e.item.uri()).collect();
    assert_eq!(uris.len(), uris.iter().collect::<HashSet<_>>().len());
    let at: Vec<Millis> = home.jump_back_in.iter().map(|e| e.at.unwrap()).collect();
    assert!(at.windows(2).all(|w| w[0] >= w[1]));
    assert!(home
        .jump_back_in
        .iter()
        .all(|e| !matches!(&e.item, HomeItem::Playlist(p) if p.kind == PlaylistKind::Editorial)));

    // Recently added after the first sync: only saved albums (playlists and artists start out "old")
    assert!(home
        .recently_added
        .iter()
        .all(|e| matches!(e.item, HomeItem::Album(_))));
    let pid = {
        let mut l = api.lib();
        let t = l.tracks.keys().next().unwrap().clone();
        let pid = l.add_playlist("Fresh Finds Of Mine", "owner", "The Owner");
        l.playlist_mut(&pid).push(&t, NOW + 500, "owner");
        pid
    };
    sync(&mut lib, &api, NOW + 1000);
    let recent = lib.recently_added(5).unwrap();
    assert_eq!(recent[0].item.uri(), format!("spotify:playlist:{pid}"));
    assert_eq!(recent[0].at, Some(NOW + 1000));
    assert_eq!(
        lib.your_playlists(1).unwrap()[0].name,
        "Fresh Finds Of Mine"
    );
}

#[test]
fn recorded_plays_show_up_at_once_and_merge_with_spotify_history() {
    let (api, mut lib) = synced(600, 33);
    let saved = lib.saved_albums(AlbumSort::DateAdded, 0, 1).unwrap()[0].clone();
    let track = lib.album(&saved.uri).unwrap().unwrap().tracks[0].clone();
    let at = NOW + 3_600_000;
    assert!(lib.record_play(&track.uri, at, Some(&saved.uri)).unwrap());
    assert!(!lib
        .record_play("spotify:track:notinthelibrary", at, None)
        .unwrap());
    let jump = lib.jump_back_in(3).unwrap();
    assert_eq!(jump[0].item.uri(), saved.uri);
    assert_eq!(jump[0].at, Some(at));
    let plays_before = lib.stats().unwrap().plays;
    // Spotify reports the same play a little later: it replaces ours
    let id = track.uri.rsplit(':').next().unwrap().to_string();
    api.lib().play(&id, at + 5_000, Some((&saved.uri, "album")));
    sync(&mut lib, &api, at + 60_000);
    assert_eq!(lib.stats().unwrap().plays, plays_before);
    assert_eq!(lib.recently_played(1).unwrap()[0].played_at, at + 5_000);
}

#[test]
fn artist_pages() {
    let (_, lib) = synced(900, 34);
    for artist in lib.followed_artists().unwrap().iter().take(10) {
        let page = lib.artist(&artist.uri).unwrap().unwrap();
        assert!(page.artist.followed);
        assert!(page
            .tracks
            .iter()
            .all(|t| t.artists.iter().any(|a| a.uri == artist.uri)));
        assert!(page
            .albums
            .iter()
            .all(|a| a.artists.iter().any(|x| x.uri == artist.uri)));
        assert!(page
            .appears_on
            .iter()
            .all(|a| !a.artists.iter().any(|x| x.uri == artist.uri)));
        let liked: Vec<bool> = page.tracks.iter().map(|t| t.liked_at.is_some()).collect();
        assert!(liked.windows(2).all(|w| w[0] >= w[1]), "liked tracks first");
        let saved: Vec<bool> = page.albums.iter().map(|a| a.saved_at.is_some()).collect();
        assert!(saved.windows(2).all(|w| w[0] >= w[1]), "saved albums first");
    }
    assert!(lib.artist("spotify:artist:nobody").unwrap().is_none());
    assert!(lib.album("spotify:album:nothing").unwrap().is_none());
    assert!(lib
        .playlist_page("spotify:playlist:nothing", 10)
        .unwrap()
        .is_none());
}

#[test]
fn database_file_migrates_once_and_reopens() {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let path = dir.path().join("nested").join("library.sqlite3");
    let api = fake(300, 35);
    {
        let mut lib = Library::open(&path).unwrap();
        assert_eq!(lib.schema_version().unwrap(), SCHEMA_VERSION);
        sync(&mut lib, &api, NOW);
    }
    let reader = Library::open(&path).unwrap();
    let writer = Library::open(&path).unwrap();
    assert_eq!(reader.schema_version().unwrap(), SCHEMA_VERSION);
    assert_mirrors(&reader, &api);
    assert_mirrors(&writer, &api);
    {
        let raw = rusqlite::Connection::open(&path).unwrap();
        let mode: String = raw
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))
            .unwrap();
        assert_eq!(mode, "wal");
        let n: i64 = raw
            .query_row("SELECT COUNT(*) FROM schema_migrations", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, SCHEMA_VERSION);
        raw.execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES (99, 0)",
            [],
        )
        .unwrap();
    }
    match Library::open(&path) {
        Err(Error::SchemaTooNew {
            found: 99,
            supported,
        }) => assert_eq!(supported, SCHEMA_VERSION),
        other => panic!("expected SchemaTooNew, got {:?}", other.map(|_| ())),
    }
}

#[test]
fn clear_forgets_everything() {
    let (_, lib) = synced(300, 36);
    lib.clear().unwrap();
    assert_eq!(lib.stats().unwrap(), LibraryStats::default());
    assert!(lib
        .search("a", &SearchOptions::default())
        .unwrap()
        .is_empty());
    assert!(lib.owner_id().unwrap().is_none());
}
