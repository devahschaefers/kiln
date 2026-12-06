//! Search: matching, typo tolerance, ranking and grouping on a small hand-made library

mod common;

use common::*;
use markify_library::fake::{FakeLibrary, FakeSpotify};
use markify_library::*;

struct Fixture {
    api: FakeSpotify,
    lib: Library,
}

fn build() -> Fixture {
    let mut l = FakeLibrary::new("owner", "The Owner");
    let velvet = l.add_artist("Velvet Thunder");
    let owls = l.add_artist("The Owls");
    let xoyz = l.add_artist("XO/YZ");
    let renee = l.add_artist("Renée Zuri");
    let birds = l.add_artist("Thunderbirds Kin");
    let quiet = l.add_artist("Quiet Harbor");
    let (_, vt) = l.add_album(
        "Electric Mirror",
        &[&velvet],
        &[
            ("Velvet", &[]),
            ("Velvet Thunder (Live)", &[]),
            ("Thunder Road Song", &[]),
        ],
        "2015-05-05",
    );
    let (thunder_album, ot) = l.add_album(
        "Thunder",
        &[&owls],
        &[
            ("Thunder", &[]),
            ("Thunderous Night", &[]),
            ("Night Owl", &[]),
            ("Lullaby", &[]),
        ],
        "1999-09-09",
    );
    let (_, rt) = l.add_album(
        "Café Noir",
        &[&renee],
        &[("Déjà Vu", &[]), ("Café Noir", &[])],
        "2020-02-02",
    );
    let (_, xt) = l.add_album(
        "Signals",
        &[&xoyz],
        &[("Don't Stop", &[]), ("Signal Fire", &[])],
        "1980-01-01",
    );
    let (_, bt) = l.add_album("Feathers", &[&birds], &[("Wings", &[])], "2001-01-01");
    let (_, qt) = l.add_album(
        "Harbor Lights",
        &[&quiet],
        &[("Lullaby", &[])],
        "2012-12-12",
    );

    // The second "Lullaby" (Quiet Harbor) is liked; The Owls' isn't
    let day = 86_400_000;
    for (i, t) in [&vt[0], &vt[2], &rt[0], &xt[0], &bt[0], &qt[0]]
        .iter()
        .enumerate()
    {
        l.like(t, NOW - (i as Millis + 1) * day);
    }
    l.save_album(&thunder_album, NOW - 3 * day);
    l.follow(&velvet);

    let mine = l.add_playlist("Thunder Mix", "owner", "The Owner");
    l.playlist_mut(&mine).push(&vt[1], NOW - 20 * day, "owner");
    let theirs = l.add_playlist("Thunder Hits", "friend", "A Friend");
    let editorial = l.add_playlist("Thunder Classics", "spotify", "Spotify");
    for p in [&mine, &theirs, &editorial] {
        l.playlist_mut(p).push(&ot[0], NOW - 10 * day, "owner");
    }
    // Thunderous Night was played a lot lately
    for k in 0..5 {
        l.play(&ot[1], NOW - k * 3_600_000, None);
    }
    let api = FakeSpotify::new(l);
    let mut lib = Library::open_in_memory().unwrap();
    sync(&mut lib, &api, NOW);
    Fixture { api, lib }
}

fn names<T>(hits: &[Hit<T>], f: impl Fn(&T) -> &str) -> Vec<String> {
    hits.iter().map(|h| f(&h.item).to_string()).collect()
}

fn s(lib: &Library, q: &str) -> SearchResults {
    lib.search(q, &SearchOptions::default()).unwrap()
}

#[test]
fn exact_then_prefix_then_words() {
    let f = build();
    let r = s(&f.lib, "thunder");
    let tracks = names(&r.tracks, |t| &t.name);
    assert_eq!(tracks[0], "Thunder", "{tracks:?}");
    assert_eq!(r.tracks[0].matched, MatchKind::Exact);
    // Prefix matches next, the recently played one first
    assert_eq!(
        tracks[1..3],
        ["Thunderous Night", "Thunder Road Song"],
        "{tracks:?}"
    );
    assert_eq!(r.tracks[1].matched, MatchKind::Prefix);
    // Then word matches, then tracks that only match through their album or artist
    let live = tracks
        .iter()
        .position(|t| t == "Velvet Thunder (Live)")
        .unwrap();
    let night_owl = tracks.iter().position(|t| t == "Night Owl").unwrap();
    assert!(live < night_owl, "{tracks:?}");
    assert_eq!(r.tracks[night_owl].matched, MatchKind::Other);

    assert_eq!(names(&r.albums, |a| &a.name)[0], "Thunder");
    assert_eq!(
        names(&r.artists, |a| &a.name),
        ["Thunderbirds Kin", "Velvet Thunder"],
        "prefix beats words"
    );
    assert_eq!(
        names(&r.playlists, |p| &p.name),
        ["Thunder Mix", "Thunder Hits", "Thunder Classics"],
        "owned, then followed, then Spotify's"
    );
    assert!(r.playlists[0].item.owned);
}

#[test]
fn liked_breaks_ties() {
    let f = build();
    let r = s(&f.lib, "lullaby");
    assert_eq!(r.tracks.len(), 2);
    assert_eq!(r.tracks[0].item.artist_names(), "Quiet Harbor");
    assert!(r.tracks[0].item.liked_at.is_some());
    assert!(r.tracks[0].score > r.tracks[1].score);
}

#[test]
fn typos_are_forgiven() {
    let f = build();
    let r = s(&f.lib, "velvte");
    assert_eq!(r.artists[0].item.name, "Velvet Thunder");
    assert!(r.artists[0].fuzzy);
    assert_eq!(r.corrected.as_deref(), Some("velvet"));

    let r = s(&f.lib, "velvet thuner");
    assert_eq!(
        r.best
            .as_ref()
            .map(|b| matches!(&b.item, SearchItem::Artist(a) if a.name == "Velvet Thunder")),
        Some(true),
        "{r:#?}"
    );

    let r = s(&f.lib, "thundr");
    assert!(!r.tracks.is_empty());
    assert!(r.tracks.iter().all(|h| h.fuzzy));

    let r = s(&f.lib, "teh owls");
    assert_eq!(r.artists[0].item.name, "The Owls", "{r:#?}");

    let r = s(&f.lib, "lulaby");
    assert_eq!(r.tracks.len(), 2);

    // Typos never outrank real matches
    let r = s(&f.lib, "signal");
    assert!(r.tracks.iter().all(|h| !h.fuzzy));
    assert!(r.corrected.is_none());
}

#[test]
fn accents_punctuation_and_case() {
    let f = build();
    assert_eq!(s(&f.lib, "deja vu").tracks[0].item.name, "Déjà Vu");
    assert_eq!(s(&f.lib, "DÉJÀ").tracks[0].item.name, "Déjà Vu");
    assert_eq!(s(&f.lib, "renee").artists[0].item.name, "Renée Zuri");
    assert_eq!(s(&f.lib, "café").albums[0].item.name, "Café Noir");
    assert_eq!(s(&f.lib, "xoyz").artists[0].item.name, "XO/YZ");
    assert_eq!(s(&f.lib, "xo/yz").artists[0].item.name, "XO/YZ");
    let r = s(&f.lib, "dont stop");
    assert_eq!(r.tracks[0].item.name, "Don't Stop");
    assert_eq!(r.tracks[0].matched, MatchKind::Exact);
    assert_eq!(s(&f.lib, "don't").tracks[0].item.name, "Don't Stop");
}

#[test]
fn words_can_span_title_and_artist() {
    let f = build();
    let r = s(&f.lib, "night owls");
    let tracks = names(&r.tracks, |t| &t.name);
    assert!(
        tracks.contains(&"Night Owl".to_string())
            && tracks.contains(&"Thunderous Night".to_string()),
        "{tracks:?}"
    );
    let r = s(&f.lib, "lullaby quiet");
    assert_eq!(r.tracks.len(), 1);
    assert_eq!(r.tracks[0].item.artist_names(), "Quiet Harbor");
}

#[test]
fn groups_and_best() {
    let f = build();
    let r = s(&f.lib, "velvet thunder");
    assert_eq!(r.order[0], SearchKind::Artist);
    assert!(
        matches!(&r.best.as_ref().unwrap().item, SearchItem::Artist(a) if a.name == "Velvet Thunder")
    );
    let r = s(&f.lib, "electric");
    assert_eq!(r.order[0], SearchKind::Album);
    let mut seen = r.order.clone();
    seen.dedup();
    assert_eq!(seen.len(), r.order.len());
    let r = s(&f.lib, "liked");
    assert_eq!(r.playlists[0].item.uri, LIKED_SONGS);
    assert_eq!(r.playlists[0].item.total_tracks, 6);
}

#[test]
fn limits_and_empty_queries() {
    let f = build();
    let o = SearchOptions {
        tracks: 2,
        albums: 1,
        artists: 1,
        playlists: 1,
        ..Default::default()
    };
    let r = f.lib.search("t", &o).unwrap();
    assert!(
        r.tracks.len() <= 2
            && r.albums.len() <= 1
            && r.artists.len() <= 1
            && r.playlists.len() <= 1
    );
    assert!(!r.is_empty());
    for q in [
        "",
        "   ",
        "!!!",
        "zzzqqqxx",
        "\"",
        "*",
        "AND",
        "NEAR(",
        "thunder OR",
    ] {
        let r = f.lib.search(q, &SearchOptions::default());
        assert!(r.is_ok(), "{q:?} → {r:?}");
    }
    assert!(s(&f.lib, "").is_empty());
    assert!(s(&f.lib, "zzzqqqxx").is_empty());
}

#[test]
fn a_long_pasted_word_is_searched_not_an_error() {
    let f = build();
    // A pasted token thousands of letters long: its typo corrections OR
    // together one trigram per letter, which must not hit SQLite's limits
    for n in [200, 1_200, 5_000] {
        let word: String = "thunderowl".chars().cycle().take(n).collect();
        let r = f.lib.search(&word, &SearchOptions::default());
        assert!(r.is_ok(), "{n} letters → {:?}", r.err());
        let r = f.lib.search(&format!("velvet {word}"), &SearchOptions::default());
        assert!(r.is_ok(), "{n} letters after a word → {:?}", r.err());
    }
}

#[test]
fn index_follows_sync() {
    let mut f = build();
    {
        let mut l = f.api.lib();
        let (id, _) = l
            .tracks
            .iter()
            .find(|(_, t)| t.name == "Wings")
            .map(|(k, v)| (k.clone(), v.clone()))
            .unwrap();
        l.tracks.get_mut(&id).unwrap().name = "Pinions".into();
        // Spotify would serve the new name everywhere; nudge Liked Songs to re-read it
        l.like(&id, NOW + 1000);
    }
    sync(&mut f.lib, &f.api, NOW + 2000);
    assert!(s(&f.lib, "wings").tracks.is_empty());
    assert_eq!(s(&f.lib, "pinions").tracks[0].item.name, "Pinions");

    // Unliking drops the liked boost
    {
        let mut l = f.api.lib();
        let id = l
            .tracks
            .iter()
            .find(|(_, t)| t.name == "Lullaby" && t.artists[0].name == "Quiet Harbor")
            .unwrap()
            .0
            .clone();
        l.unlike(&id);
        let other = l
            .tracks
            .iter()
            .find(|(_, t)| t.name == "Lullaby" && t.artists[0].name == "The Owls")
            .unwrap()
            .0
            .clone();
        l.like(&other, NOW + 3000);
    }
    sync(&mut f.lib, &f.api, NOW + 4000);
    assert_eq!(
        s(&f.lib, "lullaby").tracks[0].item.artist_names(),
        "The Owls"
    );
}

#[test]
fn rebuilding_the_index_changes_nothing() {
    let f = build();
    let before = s(&f.lib, "thunder");
    f.lib.rebuild_search_index().unwrap();
    let after = s(&f.lib, "thunder");
    assert_eq!(
        names(&before.tracks, |t| &t.name),
        names(&after.tracks, |t| &t.name)
    );
    assert_eq!(
        names(&before.playlists, |p| &p.name),
        names(&after.playlists, |p| &p.name)
    );
}

#[test]
fn library_only_keeps_what_the_owner_saved() {
    let mut l = FakeLibrary::new("owner", "The Owner");
    let kept = l.add_artist("Thunder Kept");
    let passing = l.add_artist("Thunder Passing");
    let (saved, _) = l.add_album(
        "Thunder Saved",
        &[&kept],
        &[("Thunder One", &[]), ("Thunder Two", &[])],
        "2010-01-01",
    );
    let (_, loose) = l.add_album(
        "Thunder Loose",
        &[&passing],
        &[
            ("Thunder Liked", &[]),
            ("Thunder Listed", &[]),
            ("Thunder Mixed", &[]),
            ("Thunder Stray", &[]),
        ],
        "2011-01-01",
    );
    l.save_album(&saved, NOW - 86_400_000);
    l.follow(&kept);
    l.like(&loose[0], NOW - 86_400_000);
    let mine = l.add_playlist("Thunder Mine", "owner", "The Owner");
    l.playlist_mut(&mine).push(&loose[1], NOW, "owner");
    // A mix outside the library, with a song only it has
    let mut mix = l.make_playlist("Thunder Weekly", "spotify", "Spotify");
    mix.push(&loose[2], NOW, "spotify");
    let mix_id = mix.id.clone();
    l.other_playlists.push(mix);
    l.made_for_you.push(mix_id);
    l.serve_made_for_you = true;
    // A song played, never saved
    l.play(&loose[3], NOW - 3_600_000, None);
    let api = FakeSpotify::new(l);
    let mut lib = Library::open_in_memory().unwrap();
    sync(&mut lib, &api, NOW);

    // Everything the mirror holds is searchable...
    let all = s(&lib, "thunder");
    assert!(names(&all.albums, |a| &a.name).contains(&"Thunder Loose".to_string()), "{all:?}");
    assert!(names(&all.artists, |a| &a.name).contains(&"Thunder Passing".to_string()));
    // ...but only the library comes back when asked
    let opts = SearchOptions {
        tracks: 50,
        library_only: true,
        ..Default::default()
    };
    let r = lib.search("thunder", &opts).unwrap();
    let mut tracks = names(&r.tracks, |t| &t.name);
    tracks.sort();
    assert_eq!(
        tracks,
        ["Thunder Liked", "Thunder Listed", "Thunder One", "Thunder Two"],
        "liked, in a library playlist, on a saved album"
    );
    assert_eq!(names(&r.albums, |a| &a.name), ["Thunder Saved"]);
    assert_eq!(names(&r.artists, |a| &a.name), ["Thunder Kept"]);
    assert_eq!(names(&r.playlists, |p| &p.name), ["Thunder Mine"]);
    // Liked Songs is always the owner's
    let r = lib.search("liked songs", &opts).unwrap();
    assert_eq!(r.playlists[0].item.uri, LIKED_SONGS);
    // Nothing of theirs matches: nothing at all, not the catalog's leftovers
    assert!(lib.search("stray", &opts).unwrap().is_empty());
    assert!(!s(&lib, "stray").is_empty());
}
