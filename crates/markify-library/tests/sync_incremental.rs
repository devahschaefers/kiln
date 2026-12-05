//! Incremental sync against the fake API: what gets re-fetched, deletions,
//! resuming after interruptions, and randomized mutation rounds.

mod common;

use common::*;
use markify_library::fake::{FakeContent, FakeSource, Rng};
use markify_library::*;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

#[test]
fn first_sync_mirrors_the_library() {
    let api = fake(800, 1);
    let mut lib = Library::open_in_memory().unwrap();
    let report = sync(&mut lib, &api, NOW);
    assert_mirrors(&lib, &api);
    assert_eq!(report.liked_added as usize, api.lib().liked.len());
    assert_eq!(report.playlists_fetched, 10);
    assert!(report.full_scans.contains(&SyncPhase::LikedSongs));
    let stats = lib.stats().unwrap();
    assert_eq!(stats.liked as usize, api.lib().liked.len());
    assert_eq!(stats.playlists, 10);
    assert_eq!(stats.plays, 30);
}

#[test]
fn unchanged_library_costs_one_request_per_list() {
    let api = fake(800, 2);
    let mut lib = Library::open_in_memory().unwrap();
    sync(&mut lib, &api, NOW);
    api.clear_log();
    let report = sync(&mut lib, &api, NOW + 1000);
    let reqs = api.requests();
    assert_eq!(count(&api, "/me/tracks"), 1, "{reqs:#?}");
    assert_eq!(count(&api, "/me/albums"), 1);
    assert_eq!(
        count(&api, "/playlists/"),
        0,
        "no playlist items re-fetched"
    );
    assert_eq!(report.playlists_fetched, 0);
    assert_eq!(report.playlists_unchanged, 10);
    assert!(reqs.len() <= 7, "{reqs:#?}");
    assert_mirrors(&lib, &api);
}

#[test]
fn new_likes_read_only_the_top() {
    let api = fake(3000, 3);
    let mut lib = Library::open_in_memory().unwrap();
    sync(&mut lib, &api, NOW);
    {
        let mut l = api.lib();
        let unliked: Vec<String> = l
            .tracks
            .keys()
            .filter(|t| !l.liked.iter().any(|(x, _)| x == *t))
            .take(5)
            .cloned()
            .collect();
        for (i, t) in unliked.iter().enumerate() {
            l.like(t, NOW + 1000 * i as Millis);
        }
    }
    api.clear_log();
    let report = sync(&mut lib, &api, NOW + 10_000);
    assert_eq!(report.liked_added, 5);
    assert_eq!(count(&api, "/me/tracks"), 1);
    assert!(report.full_scans.is_empty());
    assert_mirrors(&lib, &api);
    // The newest like is first
    let top = lib
        .liked_songs(LikedSort::DateAdded, SortDir::Desc, 0, 1)
        .unwrap();
    assert_eq!(top[0].liked_at, Some(NOW + 4000));
}

#[test]
fn unlikes_are_found_by_bisection_not_a_full_read() {
    let api = fake(4000, 4);
    let mut lib = Library::open_in_memory().unwrap();
    sync(&mut lib, &api, NOW);
    let pages = api.lib().liked.len().div_ceil(50);
    assert!(pages >= 40, "{pages} pages");
    {
        let mut l = api.lib();
        let victims: Vec<String> = [3usize, 777, 1500, 2300]
            .iter()
            .map(|&i| l.liked[i].0.clone())
            .collect();
        for v in &victims {
            l.unlike(v);
        }
    }
    api.clear_log();
    let report = sync(&mut lib, &api, NOW + 1000);
    assert_eq!(report.liked_removed, 4);
    assert!(report.full_scans.is_empty(), "{:?}", report.full_scans);
    let reads = count(&api, "/me/tracks");
    assert!(reads < pages / 2, "{reads} reads for {pages} pages");
    assert_mirrors(&lib, &api);
}

#[test]
fn unlikes_inside_same_second_bulk_adds() {
    let api = fake(600, 5);
    let mut lib = Library::open_in_memory().unwrap();
    {
        // 120 likes in one second, in the middle of the list
        let mut l = api.lib();
        let ids: Vec<String> = l
            .tracks
            .keys()
            .filter(|t| !l.liked.iter().any(|(x, _)| x == *t))
            .take(120)
            .cloned()
            .collect();
        let at = l.liked[l.liked.len() / 2].1;
        for id in &ids {
            l.like(id, at);
        }
    }
    sync(&mut lib, &api, NOW);
    assert_mirrors(&lib, &api);
    {
        let mut l = api.lib();
        let at = l.liked[l.liked.len() / 2].1;
        let same: Vec<String> = l
            .liked
            .iter()
            .filter(|(_, a)| *a == at)
            .map(|(t, _)| t.clone())
            .collect();
        assert!(same.len() >= 120);
        for v in same.iter().step_by(17) {
            l.unlike(v);
        }
    }
    let report = sync(&mut lib, &api, NOW + 1000);
    assert!(report.liked_removed >= 7);
    assert_mirrors(&lib, &api);
}

#[test]
fn relike_moves_a_track_to_the_top() {
    let api = fake(600, 6);
    let mut lib = Library::open_in_memory().unwrap();
    sync(&mut lib, &api, NOW);
    let old = {
        let mut l = api.lib();
        let id = l.liked[100].0.clone();
        l.like(&id, NOW + 5000);
        id
    };
    sync(&mut lib, &api, NOW + 10_000);
    assert_mirrors(&lib, &api);
    let top = lib
        .liked_songs(LikedSort::DateAdded, SortDir::Desc, 0, 1)
        .unwrap();
    assert_eq!(top[0].uri, format!("spotify:track:{old}"));
}

#[test]
fn only_changed_playlists_are_refetched() {
    let api = fake(800, 7);
    let mut lib = Library::open_in_memory().unwrap();
    sync(&mut lib, &api, NOW);
    let (changed, renamed) = {
        let mut l = api.lib();
        let t = l.tracks.keys().next().unwrap().clone();
        let a = l.playlists[2].id.clone();
        let b = l.playlists[5].id.clone();
        l.playlist_mut(&a).push(&t, NOW + 100, "owner");
        l.playlist_mut(&b).rename("Renamed Mix");
        (a, b)
    };
    api.clear_log();
    let report = sync(&mut lib, &api, NOW + 1000);
    assert_eq!(report.playlists_fetched, 2);
    assert_eq!(report.playlists_unchanged, 8);
    let items: Vec<String> = api
        .requests()
        .into_iter()
        .filter(|r| r.starts_with("/playlists/"))
        .collect();
    assert!(
        items
            .iter()
            .all(|r| r.contains(&changed) || r.contains(&renamed)),
        "{items:#?}"
    );
    assert_mirrors(&lib, &api);
    let p = lib
        .playlist(&format!("spotify:playlist:{changed}"))
        .unwrap()
        .unwrap();
    assert_eq!(
        p.modified_at,
        Some(NOW + 1000),
        "a changed snapshot counts as modified now"
    );
    assert_eq!(
        lib.your_playlists(1).unwrap()[0].modified_at,
        Some(NOW + 1000)
    );
}

#[test]
fn removed_playlist_disappears_with_its_tracks() {
    let api = fake(800, 8);
    let mut lib = Library::open_in_memory().unwrap();
    let (gone, unique) = {
        let mut l = api.lib();
        // A track only this playlist has
        let (al, ids) = l.add_album(
            "Zyzzyva Quartet",
            &[],
            &[("Quokka Nocturne", &[])],
            "2001-01-01",
        );
        let _ = al;
        let pid = l.playlists[0].id.clone();
        l.playlist_mut(&pid).push(&ids[0], NOW - 1000, "owner");
        (pid, ids[0].clone())
    };
    sync(&mut lib, &api, NOW);
    assert!(lib
        .track(&format!("spotify:track:{unique}"))
        .unwrap()
        .is_some());
    assert_eq!(
        lib.search("quokka", &SearchOptions::default())
            .unwrap()
            .tracks
            .len(),
        1
    );
    api.lib().remove_playlist(&gone);
    let report = sync(&mut lib, &api, NOW + 1000);
    assert_eq!(report.playlists_removed, 1);
    assert_mirrors(&lib, &api);
    assert!(lib
        .playlist(&format!("spotify:playlist:{gone}"))
        .unwrap()
        .is_none());
    assert!(
        lib.track(&format!("spotify:track:{unique}"))
            .unwrap()
            .is_none(),
        "garbage collected"
    );
    assert!(lib.album_by_uri_exists("Zyzzyva Quartet").is_none());
    let r = lib.search("quokka", &SearchOptions::default()).unwrap();
    assert!(r.is_empty(), "{r:?}");
}

trait AlbumByName {
    fn album_by_uri_exists(&self, name: &str) -> Option<()>;
}

impl AlbumByName for Library {
    fn album_by_uri_exists(&self, name: &str) -> Option<()> {
        let r = self.search(name, &SearchOptions::default()).unwrap();
        r.albums.iter().any(|h| h.item.name == name).then_some(())
    }
}

#[test]
fn albums_and_artists_follow_changes() {
    let api = fake(1200, 9);
    let mut lib = Library::open_in_memory().unwrap();
    sync(&mut lib, &api, NOW);
    let (new_album, dropped_album, new_artist, dropped_artist) = {
        let mut l = api.lib();
        let saved: Vec<String> = l.saved_albums.iter().map(|(a, _)| a.clone()).collect();
        let new_album = l
            .albums
            .keys()
            .find(|a| !saved.contains(a))
            .unwrap()
            .clone();
        l.save_album(&new_album, NOW + 10);
        let dropped_album = saved[saved.len() / 2].clone();
        l.unsave_album(&dropped_album);
        let new_artist = l
            .artists
            .keys()
            .find(|a| !l.followed.contains(a))
            .unwrap()
            .clone();
        l.follow(&new_artist);
        let dropped_artist = l.followed[0].clone();
        l.unfollow(&dropped_artist);
        (new_album, dropped_album, new_artist, dropped_artist)
    };
    let report = sync(&mut lib, &api, NOW + 1000);
    assert_eq!((report.albums_added, report.albums_removed), (1, 1));
    assert_eq!((report.artists_followed, report.artists_unfollowed), (1, 1));
    assert_mirrors(&lib, &api);
    let a = lib
        .album(&format!("spotify:album:{dropped_album}"))
        .unwrap();
    assert!(a.is_none_or(|a| a.album.saved_at.is_none()));
    assert!(lib
        .album(&format!("spotify:album:{new_album}"))
        .unwrap()
        .unwrap()
        .album
        .saved_at
        .is_some());
    // Recently added: the new album and artist (playlists from the first sync don't count)
    let recent: Vec<String> = lib
        .recently_added(5)
        .unwrap()
        .into_iter()
        .map(|e| e.item.uri().to_string())
        .collect();
    assert!(
        recent.contains(&format!("spotify:album:{new_album}")),
        "{recent:?}"
    );
    assert!(
        recent.contains(&format!("spotify:artist:{new_artist}")),
        "{recent:?}"
    );
    assert!(!lib
        .followed_artists()
        .unwrap()
        .iter()
        .any(|a| a.uri.ends_with(&dropped_artist)));
}

#[test]
fn long_saved_albums_get_all_their_tracks() {
    let api = fake(300, 10);
    let names: Vec<String> = (0..73).map(|i| format!("Part {i}")).collect();
    let id = {
        let mut l = api.lib();
        let a = l.artists.keys().next().unwrap().clone();
        let tracks: Vec<(&str, &[&str])> = names.iter().map(|n| (n.as_str(), &[][..])).collect();
        let (id, _) = l.add_album("The Long One", &[&a], &tracks, "2010-01-01");
        l.save_album(&id, NOW);
        id
    };
    let mut lib = Library::open_in_memory().unwrap();
    sync(&mut lib, &api, NOW);
    let page = lib.album(&format!("spotify:album:{id}")).unwrap().unwrap();
    assert_eq!(page.tracks.len(), 73);
    assert!(page.complete);
    assert!(count(&api, &format!("/albums/{id}/tracks")) >= 1);
    assert_mirrors(&lib, &api);
}

#[test]
fn interrupted_full_read_resumes_where_it_stopped() {
    let api = fake(4000, 11);
    let pages = api.lib().liked.len().div_ceil(50);
    let mut lib = Library::open_in_memory().unwrap();
    // /me, /me/playlists, then 15 pages of Liked Songs, then the token "expires"
    api.fail_in(2 + 15 + 1, SourceError::Unauthorized);
    let err = lib
        .sync(&FakeSource(&api), &opts(NOW), &mut |_| {})
        .unwrap_err();
    assert!(
        matches!(
            err,
            Error::Source {
                error: SourceError::Unauthorized,
                ..
            }
        ),
        "{err}"
    );
    assert_eq!(
        lib.liked_count().unwrap(),
        15 * 50,
        "every finished page is kept"
    );
    api.clear_log();
    sync(&mut lib, &api, NOW + 1000);
    let reads = count(&api, "/me/tracks");
    assert!(reads <= pages - 15 + 2, "{reads} reads, {pages} pages");
    assert_mirrors(&lib, &api);
}

#[test]
fn resumed_read_survives_the_list_moving() {
    let api = fake(3000, 12);
    let mut lib = Library::open_in_memory().unwrap();
    api.fail_in(2 + 10 + 1, SourceError::Network("cable pulled".into()));
    let o = SyncOptions {
        max_retries: 0,
        ..opts(NOW)
    };
    assert!(lib.sync(&FakeSource(&api), &o, &mut |_| {}).is_err());
    {
        // Meanwhile: 70 new likes at the top, and a few unlikes on both sides of the boundary
        let mut l = api.lib();
        let fresh: Vec<String> = l
            .tracks
            .keys()
            .filter(|t| !l.liked.iter().any(|(x, _)| x == *t))
            .take(70)
            .cloned()
            .collect();
        for (i, t) in fresh.iter().enumerate() {
            l.like(t, NOW + i as Millis * 1000);
        }
        for i in [200usize, 480, 900] {
            let v = l.liked[i].0.clone();
            l.unlike(&v);
        }
    }
    sync(&mut lib, &api, NOW + 100_000);
    assert_mirrors(&lib, &api);
}

#[test]
fn interrupted_playlist_resumes_mid_playlist() {
    let api = fake(800, 13);
    let pid = {
        let mut l = api.lib();
        let ids: Vec<String> = l.tracks.keys().take(450).cloned().collect();
        let pid = l.add_playlist("Huge", "owner", "The Owner");
        let p = l.playlist_mut(&pid);
        for (i, t) in ids.iter().enumerate() {
            p.push(t, NOW - 1_000_000 + i as Millis, "owner");
        }
        pid
    };
    let mut lib = Library::open_in_memory().unwrap();
    // Fail on the third page of the big playlist (it's synced last, in sidebar order)
    let mut seen_pages = 0;
    // Find how many requests come before it with a dry run on a copy
    {
        let copy = markify_library::fake::FakeSpotify::new(api.lib().clone());
        let mut scratch = Library::open_in_memory().unwrap();
        sync(&mut scratch, &copy, NOW);
        for r in copy.requests() {
            if r.starts_with(&format!("/playlists/{pid}/items")) {
                break;
            }
            seen_pages += 1;
        }
    }
    api.fail_in(seen_pages + 3, SourceError::Unauthorized);
    assert!(lib
        .sync(&FakeSource(&api), &opts(NOW), &mut |_| {})
        .is_err());
    let uri = format!("spotify:playlist:{pid}");
    assert!(!lib.playlist_page(&uri, 1).unwrap().unwrap().complete);
    api.clear_log();
    sync(&mut lib, &api, NOW + 1000);
    let reqs: Vec<String> = api
        .requests()
        .into_iter()
        .filter(|r| r.contains(&pid))
        .collect();
    assert!(
        reqs[0].contains("offset=200"),
        "resumes at the third page: {reqs:#?}"
    );
    assert_eq!(reqs.len(), 3, "{reqs:#?}");
    assert_mirrors(&lib, &api);
    assert_eq!(lib.playlist_tracks(&uri, 0, 1000).unwrap().len(), 450);
}

#[test]
fn cancel_stops_at_a_page_and_resumes() {
    let api = fake(2000, 14);
    let mut lib = Library::open_in_memory().unwrap();
    let flag = Arc::new(AtomicBool::new(false));
    let o = SyncOptions {
        cancel: Some(flag.clone()),
        ..opts(NOW)
    };
    let mut liked_pages = 0;
    let err = lib
        .sync(&FakeSource(&api), &o, &mut |p| {
            if p.phase == SyncPhase::LikedSongs {
                liked_pages += 1;
                if liked_pages == 4 {
                    flag.store(true, Ordering::Relaxed);
                }
            }
        })
        .unwrap_err();
    assert!(matches!(err, Error::Cancelled));
    assert_eq!(lib.liked_count().unwrap(), 200);
    flag.store(false, Ordering::Relaxed);
    lib.sync(&FakeSource(&api), &o, &mut |_| {}).unwrap();
    assert_mirrors(&lib, &api);
}

#[test]
fn rate_limits_and_server_errors_are_retried() {
    let api = fake(500, 15);
    let mut lib = Library::open_in_memory().unwrap();
    api.fail_in(
        3,
        SourceError::RateLimited {
            retry_after: std::time::Duration::from_secs(30),
        },
    );
    api.fail_in(
        6,
        SourceError::Http {
            status: 503,
            message: "busy".into(),
        },
    );
    let report = sync(&mut lib, &api, NOW);
    assert_eq!(report.requests as usize, api.request_count());
    assert_mirrors(&lib, &api);
}

#[test]
fn progress_reports_every_phase_in_order() {
    let api = fake(800, 16);
    let mut lib = Library::open_in_memory().unwrap();
    let mut events: Vec<SyncProgress> = Vec::new();
    lib.sync(&FakeSource(&api), &opts(NOW), &mut |p| {
        events.push(p.clone())
    })
    .unwrap();
    let mut phases: Vec<SyncPhase> = events.iter().map(|e| e.phase).collect();
    phases.dedup();
    assert_eq!(
        phases,
        [
            SyncPhase::Profile,
            SyncPhase::Playlists,
            SyncPhase::LikedSongs,
            SyncPhase::SavedAlbums,
            SyncPhase::FollowedArtists,
            SyncPhase::RecentlyPlayed,
            SyncPhase::PlaylistItems,
            SyncPhase::Cleanup,
            SyncPhase::Done
        ]
    );
    let liked: Vec<&SyncProgress> = events
        .iter()
        .filter(|e| e.phase == SyncPhase::LikedSongs)
        .collect();
    assert!(liked.windows(2).all(|w| w[0].done <= w[1].done));
    assert_eq!(
        liked.last().unwrap().done,
        liked.last().unwrap().total.unwrap()
    );
    let items: Vec<&SyncProgress> = events
        .iter()
        .filter(|e| e.phase == SyncPhase::PlaylistItems)
        .collect();
    assert!(
        items.iter().any(|e| e.detail.is_some()),
        "names the playlist being fetched"
    );
}

#[test]
fn another_account_starts_over() {
    let api = fake(500, 17);
    let mut lib = Library::open_in_memory().unwrap();
    sync(&mut lib, &api, NOW);
    let other = fake(300, 99);
    other.lib().user_id = "someone-else".into();
    sync(&mut lib, &other, NOW + 1000);
    assert_mirrors(&lib, &other);
    assert_eq!(lib.owner_id().unwrap().as_deref(), Some("someone-else"));
    assert_eq!(lib.stats().unwrap().plays, 30);
}

#[test]
fn periodic_full_read_catches_drift() {
    let api = fake(600, 18);
    let mut lib = Library::open_in_memory().unwrap();
    let week = std::time::Duration::from_secs(7 * 24 * 3600);
    let o = |now| SyncOptions {
        full_rescan_after: Some(week),
        ..opts(now)
    };
    lib.sync(&FakeSource(&api), &o(NOW), &mut |_| {}).unwrap();
    let r = lib
        .sync(&FakeSource(&api), &o(NOW + 3_600_000), &mut |_| {})
        .unwrap();
    assert!(r.full_scans.is_empty());
    let r = lib
        .sync(&FakeSource(&api), &o(NOW + 8 * 24 * 3_600_000), &mut |_| {})
        .unwrap();
    assert!(
        r.full_scans.contains(&SyncPhase::LikedSongs)
            && r.full_scans.contains(&SyncPhase::SavedAlbums)
    );
    assert_mirrors(&lib, &api);
}

#[test]
fn made_for_you_mixes_outside_the_library() {
    let api = fake(500, 19);
    let mix = {
        let mut l = api.lib();
        let mut p = l.make_playlist("Discover Weekly", "spotify", "Spotify");
        let ids: Vec<String> = l.tracks.keys().take(30).cloned().collect();
        for t in &ids {
            p.push(t, NOW - 3_600_000, "spotify");
        }
        let id = p.id.clone();
        l.other_playlists.push(p);
        l.made_for_you.push(id.clone());
        l.serve_made_for_you = true;
        id
    };
    let mut lib = Library::open_in_memory().unwrap();
    sync(&mut lib, &api, NOW);
    let mfy = lib.made_for_you(10).unwrap();
    assert!(mfy
        .iter()
        .any(|p| p.uri.ends_with(&mix) && !p.in_library && p.kind == PlaylistKind::Personalized));
    assert!(!lib
        .library_playlists()
        .unwrap()
        .iter()
        .any(|p| p.uri.ends_with(&mix)));
    assert_eq!(
        lib.playlist_tracks(&format!("spotify:playlist:{mix}"), 0, 100)
            .unwrap()
            .len(),
        30
    );
    // Spotify stops offering it: gone
    api.lib().made_for_you.clear();
    sync(&mut lib, &api, NOW + 1000);
    assert!(lib
        .made_for_you(10)
        .unwrap()
        .iter()
        .all(|p| !p.uri.ends_with(&mix)));
    assert!(lib
        .playlist(&format!("spotify:playlist:{mix}"))
        .unwrap()
        .is_none());
}

#[test]
fn playlists_with_the_2026_field_names() {
    let api = fake(500, 20);
    api.lib().new_playlist_shape = true;
    let mut lib = Library::open_in_memory().unwrap();
    sync(&mut lib, &api, NOW);
    assert_mirrors(&lib, &api);
}

/// Random edits, sync, check; many rounds and seeds
#[test]
fn randomized_rounds_stay_in_sync() {
    for seed in 0..6u64 {
        let api = fake(1500, 100 + seed);
        let mut lib = Library::open_in_memory().unwrap();
        sync(&mut lib, &api, NOW);
        assert_mirrors(&lib, &api);
        let mut rng = Rng::new(seed);
        let mut now = NOW;
        for round in 0..6 {
            now += 3_600_000;
            mutate(&api, &mut rng, now);
            let pages = api.lib().liked.len().div_ceil(50) + 1;
            api.clear_log();
            let report = sync(&mut lib, &api, now + 60_000);
            // Incremental sync never costs much more than reading everything once
            let reads = count(&api, "/me/tracks");
            assert!(
                reads <= pages + 2,
                "seed {seed} round {round}: {reads} reads, {pages} pages"
            );
            assert!(report.warnings.is_empty(), "{:?}", report.warnings);
            assert_mirrors(&lib, &api);
        }
        // And a fresh sync of the end state agrees with the incremental one
        let mut fresh = Library::open_in_memory().unwrap();
        sync(&mut fresh, &api, now + 120_000);
        assert_eq!(
            fresh
                .liked_songs(LikedSort::Title, SortDir::Asc, 0, 100_000)
                .unwrap(),
            lib.liked_songs(LikedSort::Title, SortDir::Asc, 0, 100_000)
                .unwrap()
        );
        assert_eq!(
            fresh.stats().unwrap().tracks,
            lib.stats().unwrap().tracks,
            "garbage collection agrees"
        );
        assert_eq!(fresh.stats().unwrap().albums, lib.stats().unwrap().albums);
        assert_eq!(fresh.stats().unwrap().artists, lib.stats().unwrap().artists);
    }
}

fn mutate(api: &markify_library::fake::FakeSpotify, rng: &mut Rng, now: Millis) {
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
