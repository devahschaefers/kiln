//! Sync from hand-written responses shaped exactly like Spotify's (all data synthetic)

use markify_library::api::*;
use markify_library::*;
use std::collections::HashMap;

/// Serves fixture files by path; anything else is a 404
struct StaticApi(HashMap<&'static str, &'static str>);

impl WebApi for StaticApi {
    fn get(&self, path: &str) -> SourceResult<Vec<u8>> {
        let route = path.split('?').next().unwrap();
        self.0
            .get(route)
            .map(|b| b.as_bytes().to_vec())
            .ok_or(SourceError::NotFound)
    }
}

fn api() -> StaticApi {
    StaticApi(HashMap::from([
        ("/me", include_str!("fixtures/me.json")),
        ("/me/tracks", include_str!("fixtures/me_tracks.json")),
        ("/me/albums", include_str!("fixtures/me_albums.json")),
        ("/me/playlists", include_str!("fixtures/me_playlists.json")),
        (
            "/playlists/3ddddddddddddddddddddd1/items",
            include_str!("fixtures/playlist_items_classic.json"),
        ),
        (
            "/playlists/3ddddddddddddddddddddd2/items",
            include_str!("fixtures/playlist_items_2026.json"),
        ),
        ("/me/following", include_str!("fixtures/following.json")),
        (
            "/me/player/recently-played",
            include_str!("fixtures/recently_played.json"),
        ),
    ]))
}

const NOW: Millis = 1_764_892_800_000;

fn synced() -> (Library, SyncReport) {
    let mut lib = Library::open_in_memory().unwrap();
    let opts = SyncOptions {
        now: Some(NOW),
        ..Default::default()
    };
    let report = lib.sync(&WebApiSource(api()), &opts, &mut |_| {}).unwrap();
    (lib, report)
}

#[test]
fn fixtures_parse() {
    let tracks: Paging<SavedTrack> =
        serde_json::from_str(include_str!("fixtures/me_tracks.json")).unwrap();
    assert_eq!(tracks.total, 4);
    assert!(tracks.items[3].track.is_none());
    assert_eq!(
        tracks.items[1]
            .track
            .as_ref()
            .unwrap()
            .linked_from
            .as_ref()
            .unwrap()
            .uri
            .as_deref(),
        Some("spotify:track:2cccccccccccccccccccc9")
    );
    let pls: Paging<SimplifiedPlaylist> =
        serde_json::from_str(include_str!("fixtures/me_playlists.json")).unwrap();
    assert!(pls.items[0].images.is_empty(), "null images read as empty");
    assert_eq!(pls.items[0].total(), 5);
    assert_eq!(pls.items[1].total(), 1, "2026 `items` count");
    let items: Paging<PlaylistItem> =
        serde_json::from_str(include_str!("fixtures/playlist_items_classic.json")).unwrap();
    assert!(items.items[1].content().is_none());
    assert!(!items.items[2].content().unwrap().is_music(), "episode");
    let local = items.items[3].content().unwrap();
    assert!(local.is_music() && local.is_local && local.id.is_none());
    let items: Paging<PlaylistItem> =
        serde_json::from_str(include_str!("fixtures/playlist_items_2026.json")).unwrap();
    assert_eq!(items.items[0].content().unwrap().name, "Static Summer");
    let f: FollowedArtists = serde_json::from_str(include_str!("fixtures/following.json")).unwrap();
    assert_eq!(f.artists.items.len(), 2);
    assert_eq!(f.artists.total, Some(2));
    let rp: CursorPaging<PlayHistory> =
        serde_json::from_str(include_str!("fixtures/recently_played.json")).unwrap();
    assert_eq!(rp.items.len(), 3);
    assert!(rp.items[2].context.is_none());
    let albums: Paging<SavedAlbum> =
        serde_json::from_str(include_str!("fixtures/me_albums.json")).unwrap();
    assert_eq!(
        albums.items[0]
            .album
            .as_ref()
            .unwrap()
            .tracks
            .as_ref()
            .unwrap()
            .items
            .len(),
        2
    );
}

#[test]
fn liked_songs_from_fixtures() {
    let (lib, report) = synced();
    assert_eq!(lib.liked_count().unwrap(), 3, "the null track is skipped");
    assert_eq!(report.liked_added, 3);
    let liked = lib
        .liked_songs(LikedSort::DateAdded, SortDir::Desc, 0, 50)
        .unwrap();
    let names: Vec<&str> = liked.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["Ísjaki", "Don't Stop the Signal", "Lantern Song"]);
    let isjaki = &liked[0];
    assert_eq!(
        isjaki.liked_at,
        time::parse_timestamp("2025-11-30T21:04:11Z")
    );
    let album = isjaki.album.as_ref().unwrap();
    assert_eq!(album.name, "Glacier Hymns");
    let widths: Vec<u32> = album.images.iter().map(|i| i.width).collect();
    assert_eq!(widths, [640, 300, 64], "largest first");
    let signal = &liked[1];
    assert_eq!(signal.artist_names(), "XO/YZ, Daisy Vane");
    assert!(signal.explicit);
    let lantern = &liked[2];
    assert!(!lantern.playable);
    assert_eq!((lantern.disc_number, lantern.track_number), (2, 4));
    // The relinked original counts as liked too
    let liked_set = lib
        .liked_uris(&[
            "spotify:track:2cccccccccccccccccccc9",
            "spotify:track:2ccccccccccccccccccccc5",
        ])
        .unwrap();
    assert!(liked_set.contains("spotify:track:2cccccccccccccccccccc9"));
    assert!(!liked_set.contains("spotify:track:2ccccccccccccccccccccc5"));
}

#[test]
fn albums_playlists_artists_plays_from_fixtures() {
    let (lib, report) = synced();

    let page = lib
        .album("spotify:album:1bbbbbbbbbbbbbbbbbbbb3")
        .unwrap()
        .unwrap();
    assert!(page.complete);
    assert_eq!(page.album.label.as_deref(), Some("Fake Records"));
    assert_eq!(page.album.year, Some(2019));
    assert!(page.album.saved_at.is_some());
    let names: Vec<&str> = page.tracks.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(
        names,
        ["Paper Boats", "Lantern Song"],
        "disc and track order"
    );

    let pls = lib.library_playlists().unwrap();
    assert_eq!(pls.len(), 3);
    assert_eq!(pls[0].name, "Night Drive");
    assert_eq!(pls[0].kind, PlaylistKind::Own);
    assert!(pls[0].owned);
    assert_eq!(pls[0].description, "Late drives & XO/YZ");
    assert!(pls[0].images.is_empty());
    assert_eq!(pls[1].kind, PlaylistKind::Followed);
    assert_eq!(pls[2].kind, PlaylistKind::Personalized);

    let night = lib
        .playlist_tracks("spotify:playlist:3ddddddddddddddddddddd1", 0, 100)
        .unwrap();
    let rows: Vec<(u32, &str, bool)> = night
        .iter()
        .map(|t| (t.position.unwrap(), t.name.as_str(), t.is_local))
        .collect();
    assert_eq!(
        rows,
        [
            (0, "Highway Signal", false),
            (3, "Demo Tape", true),
            (4, "Ísjaki", false)
        ],
        "no episode, no null"
    );
    assert_eq!(night[2].added_by.as_deref(), Some("afriend"));
    assert!(night[1].album.is_none(), "local files have no album");

    let summer = lib
        .playlist_page("spotify:playlist:3ddddddddddddddddddddd2", 10)
        .unwrap()
        .unwrap();
    assert!(summer.complete);
    assert_eq!(summer.tracks[0].name, "Static Summer");

    // Spotify wouldn't serve the mix's items: a warning, not a failure, and not retried
    assert!(
        report.warnings.iter().any(|w| w.contains("Daily Mix 1")),
        "{:?}",
        report.warnings
    );
    let mfy = lib.made_for_you(10).unwrap();
    assert_eq!(mfy.len(), 1);
    assert_eq!(mfy[0].name, "Daily Mix 1");

    let followed = lib.followed_artists().unwrap();
    let names: Vec<&str> = followed.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["Daisy Vane", "Motörvane"]);
    assert_eq!(followed[0].genres, ["dream pop", "indie"]);
    assert_eq!(followed[0].followers, Some(123_456));

    let daisy = lib
        .artist("spotify:artist:0aaaaaaaaaaaaaaaaaaaa3")
        .unwrap()
        .unwrap();
    let tracks: Vec<&str> = daisy.tracks.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(
        tracks[..2],
        ["Don't Stop the Signal", "Lantern Song"],
        "liked first, newest like first"
    );
    assert!(tracks.contains(&"Paper Boats") && tracks.contains(&"Static Summer"));
    let albums: Vec<&str> = daisy.albums.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(albums, ["Paper Lanterns", "Summer Static"], "saved first");
    assert_eq!(
        daisy
            .appears_on
            .iter()
            .map(|a| a.name.as_str())
            .collect::<Vec<_>>(),
        ["Highway Signal"]
    );

    let plays = lib.recently_played(10).unwrap();
    assert_eq!(plays.len(), 3);
    assert_eq!(
        plays[0].played_at,
        time::parse_timestamp("2025-12-04T22:15:03.512Z").unwrap()
    );
    assert_eq!(plays[1].context_uri.as_deref(), Some(LIKED_SONGS));
    let jump: Vec<String> = lib
        .jump_back_in(10)
        .unwrap()
        .into_iter()
        .map(|e| e.item.uri().to_string())
        .collect();
    assert_eq!(
        jump,
        [
            "spotify:playlist:3ddddddddddddddddddddd1",
            LIKED_SONGS,
            "spotify:album:1bbbbbbbbbbbbbbbbbbbb2"
        ]
    );
}

#[test]
fn search_over_fixtures() {
    let (lib, _) = synced();
    let r = lib.search("isjaki", &SearchOptions::default()).unwrap();
    assert_eq!(r.tracks[0].item.name, "Ísjaki");
    assert_eq!(r.tracks[0].matched, MatchKind::Exact);
    let r = lib.search("xoyz", &SearchOptions::default()).unwrap();
    assert_eq!(r.artists[0].item.name, "XO/YZ");
    assert_eq!(r.order[0], SearchKind::Artist);
    let r = lib.search("Motorvane", &SearchOptions::default()).unwrap();
    assert_eq!(r.artists[0].item.name, "Motörvane");
    let r = lib.search("dont stop", &SearchOptions::default()).unwrap();
    assert_eq!(r.tracks[0].item.name, "Don't Stop the Signal");
    let r = lib.search("night", &SearchOptions::default()).unwrap();
    assert_eq!(r.playlists[0].item.name, "Night Drive");
}

#[test]
fn resync_of_unchanged_fixtures_fetches_no_items() {
    let (mut lib, first) = synced();
    assert_eq!(first.playlists_fetched, 2);
    let opts = SyncOptions {
        now: Some(NOW + 60_000),
        ..Default::default()
    };
    let second = lib.sync(&WebApiSource(api()), &opts, &mut |_| {}).unwrap();
    assert_eq!(second.playlists_fetched, 0);
    assert_eq!(second.playlists_unchanged, 3);
    assert_eq!(second.liked_added + second.liked_removed, 0);
    assert!(second.full_scans.is_empty(), "{:?}", second.full_scans);
    assert_eq!(second.plays_added, 0);
}
