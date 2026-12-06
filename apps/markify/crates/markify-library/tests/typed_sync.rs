//! Sync through a source shaped like Spotify's own endpoints, the ones core's
//! `api::Live` reads: collection pages oldest first with removal markers, a
//! rootlist with revisions, playlist items as bare URIs, metadata lookups by
//! URI, and a "Made for you" feed. `fake::FakeClient` plays that role here.

mod common;

use common::*;
use markify_library::fake::{FakeContent, FakeSpotify, Rng, CLIENT_PAGE};
use markify_library::*;

fn synced(tracks: usize, seed: u64) -> (FakeSpotify, Library) {
    let api = fake(tracks, seed);
    let mut lib = Library::open_in_memory().unwrap();
    sync_client(&mut lib, &api, NOW);
    (api, lib)
}

fn requests(api: &FakeSpotify, prefix: &str) -> Vec<String> {
    api.requests()
        .into_iter()
        .filter(|r| r.starts_with(prefix))
        .collect()
}

fn playlist<'a>(lib: &'a [PlaylistSummary], uri: &str) -> &'a PlaylistSummary {
    lib.iter().find(|p| p.uri == uri).expect("playlist")
}

#[test]
fn first_sync_mirrors_the_library() {
    let api = fake(900, 51);
    let mut lib = Library::open_in_memory().unwrap();
    let r = sync_client(&mut lib, &api, NOW);
    assert_mirrors_any_ties(&lib, &api);

    // Collections come in pages of 300, objects in lookups of 200
    let liked = api.lib().liked.len();
    assert_eq!(
        count(&api, "client:collection liked"),
        liked.div_ceil(CLIENT_PAGE)
    );
    assert!(requests(&api, "client:metadata tracks").iter().all(|r| r
        .rsplit(' ')
        .next()
        .unwrap()
        .parse::<usize>()
        .unwrap()
        <= 200));
    assert!(r.looked_up as usize >= liked);
    assert_eq!(r.playlists_fetched, r.playlists_total);
    // Every playlist is read once, in one call
    assert_eq!(count(&api, "client:playlist "), api.lib().playlists.len());
}

#[test]
fn unchanged_resync_reads_no_playlist_and_looks_nothing_up() {
    let (api, mut lib) = synced(900, 52);
    api.clear_log();
    let r = sync_client(&mut lib, &api, NOW + 60_000);
    assert_eq!(r.playlists_fetched, 0);
    assert_eq!(r.playlists_unchanged, r.playlists_total);
    assert_eq!(r.looked_up, 0, "{:?}", api.requests());
    assert_eq!(count(&api, "client:playlist "), 0);
    assert_eq!(count(&api, "client:metadata"), 0);
    assert_eq!(
        (
            r.liked_added,
            r.liked_removed,
            r.albums_added,
            r.albums_removed
        ),
        (0, 0, 0, 0)
    );
    assert_mirrors_any_ties(&lib, &api);
}

/// The orchestrator's case: one unlike, one playlist with a new revision, the
/// rest unchanged. Only the changed playlist is read; nothing is looked up.
#[test]
fn one_unlike_one_changed_playlist_and_the_rest_unchanged() {
    let (api, mut lib) = synced(900, 53);
    let (gone, changed, unchanged) = {
        let mut l = api.lib();
        let gone = l.liked[5].0.clone();
        l.unlike(&gone);
        let changed = l.playlists[0].id.clone();
        let unchanged = l.playlists[1].id.clone();
        // A track the library already has
        let known = l.liked[0].0.clone();
        l.playlist_mut(&changed).push(&known, NOW + 1000, "owner");
        (gone, changed, unchanged)
    };
    let before = lib
        .playlist_page(&format!("spotify:playlist:{changed}"), 1)
        .unwrap()
        .unwrap()
        .playlist;
    api.clear_log();
    let r = sync_client(&mut lib, &api, NOW + 60_000);

    assert_eq!((r.liked_added, r.liked_removed), (0, 1));
    assert_eq!(r.playlists_fetched, 1);
    assert_eq!(r.playlists_unchanged, r.playlists_total - 1);
    assert_eq!(
        requests(&api, "client:playlist "),
        vec![format!("client:playlist {changed}")]
    );
    assert_eq!(count(&api, &format!("client:playlist {unchanged}")), 0);
    assert_eq!(r.looked_up, 0);
    assert!(lib
        .liked_uris(&[&format!("spotify:track:{gone}")])
        .unwrap()
        .is_empty());
    let after = lib
        .playlist_page(&format!("spotify:playlist:{changed}"), 1)
        .unwrap()
        .unwrap()
        .playlist;
    assert_eq!(after.total_tracks, before.total_tracks + 1);
    assert_ne!(after.snapshot_id, before.snapshot_id);
    assert_mirrors_any_ties(&lib, &api);
}

#[test]
fn a_change_feed_reads_one_page_per_collection() {
    let api = fake(900, 54);
    api.lib().serve_changes = true;
    let mut lib = Library::open_in_memory().unwrap();
    let first = sync_client(&mut lib, &api, NOW);
    assert!(first.delta_reads.is_empty(), "nothing to ask about yet");

    let (gone, new) = {
        let mut l = api.lib();
        let gone = l.liked[3].0.clone();
        l.unlike(&gone);
        let new = l
            .tracks
            .keys()
            .find(|t| !l.liked.iter().any(|(x, _)| x == *t))
            .unwrap()
            .clone();
        l.like(&new, NOW + 5000);
        // Liked, unliked and liked again: one entry, liked
        let again = l.liked[10].0.clone();
        l.unlike(&again);
        l.like(&again, NOW + 6000);
        let a = l.saved_albums[0].0.clone();
        l.unsave_album(&a);
        (gone, new)
    };
    api.clear_log();
    let r = sync_client(&mut lib, &api, NOW + 60_000);
    assert_eq!(
        r.delta_reads,
        // Followed artists are few: always read whole (one page here)
        vec![SyncPhase::LikedSongs, SyncPhase::SavedAlbums]
    );
    assert!(r.full_scans.is_empty(), "{:?}", r.full_scans);
    for set in ["liked", "albums", "artists"] {
        assert_eq!(count(&api, &format!("client:collection {set}")), 1, "{set}");
    }
    assert_eq!((r.liked_removed, r.albums_removed), (1, 1));
    let liked = lib
        .liked_uris(&[
            &format!("spotify:track:{gone}"),
            &format!("spotify:track:{new}"),
        ])
        .unwrap();
    assert_eq!(liked.len(), 1);
    assert!(liked.contains(&format!("spotify:track:{new}")));
    assert_mirrors_any_ties(&lib, &api);

    // A token the source no longer knows: read everything instead
    api.lib().change_log.clear();
    api.lib().change_log.push("spotify:track:reset".into());
    let r = sync_client(&mut lib, &api, NOW + 120_000);
    assert_mirrors_any_ties(&lib, &api);
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
}

#[test]
fn playlist_items_unavailable_local_and_episodes() {
    let api = fake(300, 55);
    let (pid, t) = {
        let mut l = api.lib();
        let t = l.liked[0].0.clone();
        let id = l.add_playlist("Odds and Ends", "owner", "The Owner");
        let p = l.playlist_mut(&id);
        p.push(&t, NOW, "owner");
        p.push_content(FakeContent::Missing, NOW, "owner");
        p.push_content(FakeContent::Episode("An Episode".into()), NOW, "owner");
        p.push_content(
            FakeContent::Local {
                name: "Home Tape".into(),
                artist: "Me Myself".into(),
            },
            NOW,
            "friend",
        );
        p.push(&t, NOW + 1000, "");
        (id, t)
    };
    let mut lib = Library::open_in_memory().unwrap();
    sync_client(&mut lib, &api, NOW);
    let uri = format!("spotify:playlist:{pid}");
    let page = lib.playlist_page(&uri, 100).unwrap().unwrap();
    assert!(page.complete);
    assert_eq!(page.playlist.total_tracks, 5);
    let got: Vec<(u32, &str)> = page
        .tracks
        .iter()
        .map(|t| (t.position.unwrap(), t.uri.as_str()))
        .collect();
    let track = format!("spotify:track:{t}");
    let local = "spotify:local:Me+Myself::Home+Tape:200";
    assert_eq!(
        got,
        vec![(0, track.as_str()), (3, local), (4, track.as_str())]
    );
    let tape = &page.tracks[1];
    assert!(tape.is_local);
    assert_eq!(tape.name, "Home Tape");
    assert_eq!(tape.artists[0].name, "Me Myself");
    assert_eq!(tape.duration_ms, 200_000);
    assert_eq!(tape.added_by.as_deref(), Some("friend"));
    assert_eq!(page.tracks[2].added_by, None);
    assert_eq!(page.tracks[0].added_at, Some(NOW));
    assert!(!lib
        .search("home tape", &SearchOptions::default())
        .unwrap()
        .tracks
        .is_empty());

    // The missing track is asked about again only when its playlist changes
    api.clear_log();
    sync_client(&mut lib, &api, NOW + 60_000);
    assert_eq!(count(&api, "client:metadata"), 0);
}

#[test]
fn relinked_tracks_match_the_uri_that_was_saved() {
    let api = fake(300, 56);
    let (asked, served) = {
        let mut l = api.lib();
        let asked = l.liked[0].0.clone();
        let served = l
            .tracks
            .keys()
            .find(|t| !l.liked.iter().any(|(x, _)| x == *t))
            .unwrap()
            .clone();
        l.relinked.insert(asked.clone(), served.clone());
        (asked, served)
    };
    let mut lib = Library::open_in_memory().unwrap();
    sync_client(&mut lib, &api, NOW);
    let asked_uri = format!("spotify:track:{asked}");
    let served_uri = format!("spotify:track:{served}");
    // The heart shows for both URIs; the row plays as the one Spotify serves
    assert!(lib.liked_uris(&[&asked_uri]).unwrap().contains(&asked_uri));
    let row = &lib
        .liked_songs(LikedSort::DateAdded, SortDir::Desc, 0, 1)
        .unwrap()[0];
    assert_eq!(row.uri, served_uri);
    let liked = api.lib().liked.len() as u32;
    assert_eq!(lib.liked_count().unwrap(), liked);

    // Stable: the relinked entry isn't looked up again or counted twice
    api.clear_log();
    let r = sync_client(&mut lib, &api, NOW + 60_000);
    assert_eq!(r.looked_up, 0);
    assert_eq!((r.liked_added, r.liked_removed), (0, 0));
    assert_eq!(lib.liked_count().unwrap(), liked);
}

#[test]
fn made_for_you_feed_decides_without_guessing_by_name() {
    // Playlist 9 of the synthetic library is "Daily Mix 1", Spotify-owned
    let api = fake(300, 57);
    let (mix, unsaved, daily) = {
        let mut l = api.lib();
        l.serve_made_for_you = true;
        let t = l.liked[0].0.clone();
        // A mix whose name no heuristic knows
        let mix = l.add_playlist("Chill Evening", "spotify", "Spotify");
        l.playlist_mut(&mix).push(&t, NOW, "spotify");
        // A mix that's only in the feed, not in the library
        let mut other = l.make_playlist("Picked For The Week", "spotify", "Spotify");
        other.push(&t, NOW, "spotify");
        let unsaved = other.id.clone();
        l.other_playlists.push(other);
        let daily = l
            .playlists
            .iter()
            .find(|p| p.name == "Daily Mix 1")
            .unwrap()
            .id
            .clone();
        l.made_for_you = vec![mix.clone(), unsaved.clone()];
        (mix, unsaved, daily)
    };
    let mut lib = Library::open_in_memory().unwrap();
    sync_client(&mut lib, &api, NOW);
    let pls = lib.library_playlists().unwrap();
    let uri = |id: &str| format!("spotify:playlist:{id}");
    assert_eq!(playlist(&pls, &uri(&mix)).kind, PlaylistKind::Personalized);
    // The feed doesn't list it, so it's editorial whatever its name says
    assert_eq!(playlist(&pls, &uri(&daily)).kind, PlaylistKind::Editorial);
    assert!(!pls.iter().any(|p| p.uri == uri(&unsaved)));
    let mfy: Vec<String> = lib
        .made_for_you(10)
        .unwrap()
        .into_iter()
        .map(|p| p.uri)
        .collect();
    assert!(
        mfy.contains(&uri(&mix)) && mfy.contains(&uri(&unsaved)),
        "{mfy:?}"
    );
    assert!(!mfy.contains(&uri(&daily)));

    // The unsaved mix has no revision: its items are read on a timer
    let page = lib.playlist_page(&uri(&unsaved), 10).unwrap().unwrap();
    assert!(page.complete);
    assert_eq!(page.tracks.len(), 1);
    let modified = page.playlist.modified_at;
    let reads = |api: &FakeSpotify| count(api, &format!("client:playlist {unsaved}"));

    api.clear_log();
    sync_client(&mut lib, &api, NOW + 3_600_000);
    assert_eq!(reads(&api), 0, "within 12 hours: not read again");

    api.clear_log();
    sync_client(&mut lib, &api, NOW + 13 * 3_600_000);
    assert_eq!(reads(&api), 1, "after 12 hours: read again");
    let page = lib.playlist_page(&uri(&unsaved), 10).unwrap().unwrap();
    assert_eq!(
        page.playlist.modified_at, modified,
        "same items: not modified"
    );

    let t2 = api.lib().liked[1].0.clone();
    api.lib().playlist_mut(&unsaved).push(&t2, NOW, "spotify");
    api.clear_log();
    sync_client(&mut lib, &api, NOW + 26 * 3_600_000);
    assert_eq!(reads(&api), 1);
    let page = lib.playlist_page(&uri(&unsaved), 10).unwrap().unwrap();
    assert_eq!(page.tracks.len(), 2);
    assert_eq!(page.playlist.modified_at, Some(NOW + 26 * 3_600_000));

    // Gone from the feed: no longer made for you
    api.lib().made_for_you = vec![mix.clone()];
    sync_client(&mut lib, &api, NOW + 27 * 3_600_000);
    let mfy: Vec<String> = lib
        .made_for_you(10)
        .unwrap()
        .into_iter()
        .map(|p| p.uri)
        .collect();
    assert_eq!(mfy, vec![uri(&mix)]);
}

#[test]
fn folders_come_through() {
    let api = fake(300, 58);
    let pid = {
        let mut l = api.lib();
        let pid = l.playlists[2].id.clone();
        l.folders
            .insert(pid.clone(), vec!["Moods".into(), "Evening".into()]);
        pid
    };
    let mut lib = Library::open_in_memory().unwrap();
    sync_client(&mut lib, &api, NOW);
    let pls = lib.library_playlists().unwrap();
    let uri = format!("spotify:playlist:{pid}");
    assert_eq!(playlist(&pls, &uri).folders, vec!["Moods", "Evening"]);
    assert!(pls
        .iter()
        .filter(|p| p.uri != uri)
        .all(|p| p.folders.is_empty()));

    // Moved out of its folders
    api.lib().folders.clear();
    sync_client(&mut lib, &api, NOW + 60_000);
    let pls = lib.library_playlists().unwrap();
    assert!(playlist(&pls, &uri).folders.is_empty());
}

#[test]
fn an_interrupted_sync_resumes_where_it_stopped() {
    let api = fake(1500, 59);
    let liked = api.lib().liked.len();
    assert!(liked > 3 * CLIENT_PAGE, "{liked}");
    // Fail on the third page of Liked Songs (found from a clean run of the same library)
    let third_page = {
        let mut dry = Library::open_in_memory().unwrap();
        api.clear_log();
        sync_client(&mut dry, &api, NOW);
        let log = api.requests();
        api.clear_log();
        1 + log
            .iter()
            .enumerate()
            .filter(|(_, r)| r.starts_with("client:collection liked"))
            .nth(2)
            .unwrap()
            .0 as u32
    };
    let mut lib = Library::open_in_memory().unwrap();
    api.fail_in(third_page, SourceError::Unauthorized);
    let err = lib
        .sync_typed(
            &markify_library::fake::FakeClient(&api),
            &opts(NOW),
            &mut |_| {},
        )
        .unwrap_err();
    assert!(
        matches!(
            err,
            Error::Source {
                error: SourceError::Unauthorized,
                ..
            }
        ),
        "{err:?}"
    );
    let failed_on = api.requests().last().unwrap().clone();
    assert!(
        failed_on.starts_with("client:collection liked tok"),
        "{failed_on}"
    );
    api.clear_log();
    sync_client(&mut lib, &api, NOW + 60_000);
    let liked_reads = requests(&api, "client:collection liked");
    assert_eq!(
        liked_reads[0], failed_on,
        "picks up at the page that failed: {liked_reads:?}"
    );
    assert_mirrors_any_ties(&lib, &api);
}

#[test]
fn randomized_rounds_match_the_source() {
    for seed in [61u64, 62, 63, 64] {
        let api = fake(600, seed);
        api.lib().serve_changes = seed % 2 == 0;
        api.lib().serve_made_for_you = true;
        let mut lib = Library::open_in_memory().unwrap();
        sync_client(&mut lib, &api, NOW);
        let mut rng = Rng::new(seed);
        for round in 1..=8 {
            let now = NOW + round * 3_600_000;
            mutate(&api, &mut rng, now);
            sync_client(&mut lib, &api, now + 1000);
            assert_mirrors_any_ties(&lib, &api);
        }
        // A fresh sync of the same library agrees with the incremental one
        let mut fresh = Library::open_in_memory().unwrap();
        sync_client(&mut fresh, &api, NOW + 10 * 3_600_000);
        assert_eq!(
            fresh.library_playlists().unwrap(),
            lib.library_playlists()
                .unwrap()
                .into_iter()
                .map(|p| PlaylistSummary {
                    modified_at: fresh
                        .library_playlists()
                        .unwrap()
                        .into_iter()
                        .find(|f| f.uri == p.uri)
                        .and_then(|f| f.modified_at),
                    ..p
                })
                .collect::<Vec<_>>(),
            "seed {seed}"
        );
        assert_eq!(fresh.stats().unwrap().liked, lib.stats().unwrap().liked);
    }
}

/// A playlist Spotify won't serve keeps its old items but doesn't claim to
/// be complete (the app then asks Spotify directly)
#[test]
fn a_playlist_spotify_refuses_is_not_complete() {
    let (api, mut lib) = synced(300, 70);
    let (refused, fine) = {
        let mut l = api.lib();
        let refused = l.playlists[0].id.clone();
        let fine = l.playlists[1].id.clone();
        let t = l.liked[0].0.clone();
        l.playlist_mut(&refused).push(&t, NOW + 1000, "owner");
        l.playlist_errors
            .insert(refused.clone(), SourceError::Forbidden);
        (refused, fine)
    };
    let uri = |id: &str| format!("spotify:playlist:{id}");
    let before = lib.playlist_page(&uri(&refused), 1000).unwrap().unwrap();
    assert!(before.complete);

    let r = sync_client(&mut lib, &api, NOW + 60_000);
    assert!(
        r.warnings.iter().any(|w| w.contains("forbidden")),
        "{:?}",
        r.warnings
    );
    let page = lib.playlist_page(&uri(&refused), 1000).unwrap().unwrap();
    assert!(!page.complete, "the last fetch failed");
    assert_eq!(page.tracks, before.tracks, "the old items stay");
    assert!(lib.playlist_page(&uri(&fine), 1).unwrap().unwrap().complete);

    // Served again (and changed again): complete
    {
        let mut l = api.lib();
        l.playlist_errors.clear();
        let t = l.liked[1].0.clone();
        l.playlist_mut(&refused).push(&t, NOW + 2000, "owner");
    }
    sync_client(&mut lib, &api, NOW + 120_000);
    assert!(
        lib.playlist_page(&uri(&refused), 1)
            .unwrap()
            .unwrap()
            .complete
    );
    assert_mirrors_any_ties(&lib, &api);
}

/// The verifier's scenario: a sync stops mid-collection; while it's paused,
/// an entry it had already read is removed; the next sync can't resume (the
/// page token expired) and reads from the top. The removed entry must go.
#[test]
fn a_collection_read_again_from_the_top_drops_what_was_removed_meanwhile() {
    let api = fake(1500, 71);
    // Find the third Liked Songs page in a clean run, then fail there
    let third_page = {
        let mut dry = Library::open_in_memory().unwrap();
        api.clear_log();
        sync_client(&mut dry, &api, NOW);
        let log = api.requests();
        api.clear_log();
        1 + log
            .iter()
            .enumerate()
            .filter(|(_, r)| r.starts_with("client:collection liked"))
            .nth(2)
            .unwrap()
            .0 as u32
    };
    let mut lib = Library::open_in_memory().unwrap();
    api.fail_in(third_page, SourceError::Unauthorized);
    lib.sync_typed(
        &markify_library::fake::FakeClient(&api),
        &opts(NOW),
        &mut |_| {},
    )
    .unwrap_err();

    // Pages are oldest first: the oldest like was on the first page, already stored
    let gone = {
        let mut l = api.lib();
        let gone = l.liked.last().unwrap().0.clone();
        l.unlike(&gone);
        l.token_epoch += 1;
        gone
    };
    let gone_uri = format!("spotify:track:{gone}");
    assert!(lib.liked_uris(&[&gone_uri]).unwrap().contains(&gone_uri));

    api.clear_log();
    let r = sync_client(&mut lib, &api, NOW + 60_000);
    let reads = requests(&api, "client:collection liked");
    assert!(reads[1] == "client:collection liked ", "{reads:?}");
    assert!(lib.liked_uris(&[&gone_uri]).unwrap().is_empty());
    assert_eq!(r.liked_removed, 1);
    assert_mirrors_any_ties(&lib, &api);
}

/// A playlist that keeps failing with server errors is retried a few times,
/// then skipped with a warning; the rest of the sync (later playlists,
/// cleanup, the search index) still runs. It's asked for again after an hour.
#[test]
fn server_errors_on_one_playlist_dont_stop_the_sync() {
    let (api, mut lib) = synced(300, 72);
    let (broken, later) = {
        let mut l = api.lib();
        let broken = l.playlists[0].id.clone();
        let later = l.playlists[1].id.clone();
        let t = l.liked[0].0.clone();
        l.playlist_mut(&broken).push(&t, NOW + 1000, "owner");
        l.playlist_mut(&later).push(&t, NOW + 1000, "owner");
        l.playlist_mut(&later).rename("Zebra Quartz Evenings");
        l.playlist_errors.insert(
            broken.clone(),
            SourceError::Http {
                status: 503,
                message: "Service unavailable".into(),
            },
        );
        (broken, later)
    };
    let uri = |id: &str| format!("spotify:playlist:{id}");
    let reads = |api: &FakeSpotify| count(api, &format!("client:playlist {broken}"));

    api.clear_log();
    let r = sync_client(&mut lib, &api, NOW + 60_000);
    assert_eq!(
        reads(&api),
        1 + opts(NOW).max_retries as usize,
        "bounded retries"
    );
    assert!(
        r.warnings.iter().any(|w| w.contains("trying again later")),
        "{:?}",
        r.warnings
    );
    assert!(
        !lib.playlist_page(&uri(&broken), 1)
            .unwrap()
            .unwrap()
            .complete
    );
    // The playlist after it was read, and the search index updated
    let later_page = lib.playlist_page(&uri(&later), 1).unwrap().unwrap();
    assert!(later_page.complete);
    assert_eq!(later_page.playlist.name, "Zebra Quartz Evenings");
    let hits = lib
        .search("zebra quartz", &SearchOptions::default())
        .unwrap();
    assert_eq!(hits.playlists[0].item.uri, uri(&later));

    // Within the hour: left alone
    api.clear_log();
    let r = sync_client(&mut lib, &api, NOW + 30 * 60_000);
    assert_eq!(reads(&api), 0);
    assert_eq!(r.playlists_fetched, 0);

    // After it, and Spotify serves it again
    api.lib().playlist_errors.clear();
    api.clear_log();
    sync_client(&mut lib, &api, NOW + 2 * 3_600_000);
    assert_eq!(reads(&api), 1);
    assert!(
        lib.playlist_page(&uri(&broken), 1)
            .unwrap()
            .unwrap()
            .complete
    );
    assert_mirrors_any_ties(&lib, &api);
}
