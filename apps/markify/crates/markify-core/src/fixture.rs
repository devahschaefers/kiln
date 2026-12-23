//! A made-up library for looking at the UI with no network, no account and
//! no sound (`MARKIFY_FIXTURE=1`): artists, albums, ~300 tracks, playlists and
//! liked songs, all generated from one seed, with cover art drawn from
//! gradients and shapes. Nothing here is real or copyrighted.
//!
//! The owner's writes (likes, playlist edits) change this run's copy in
//! memory and are gone at quit. [`FAIL_WRITES`] makes them fail instead, and
//! [`LOSE_ANSWERS`] lets them land without an answer, to see how the app
//! takes that.

use crate::deadline::{self, NoAnswer};
use crate::model::*;
use crate::source::{PlaylistEdit, PlaylistRow, Source};
use anyhow::{anyhow, Result};
use image::RgbaImage;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;

/// Set: every write fails as if offline (the dev step `fail-writes`)
pub static FAIL_WRITES: AtomicBool = AtomicBool::new(false);

/// Set: every write lands and nobody hears of it (the dev step
/// `lose-answers`)
pub static LOSE_ANSWERS: AtomicBool = AtomicBool::new(false);

/// How long a write takes, in milliseconds (the dev step `slow-writes`).
/// It isn't cut short when its time is up, but nothing lands after that.
pub static WRITE_MS: AtomicU64 = AtomicU64::new(0);

/// What the owner changed this run, over the generated library
#[derive(Default)]
struct Edits {
    liked: Option<Vec<Track>>,
    playlists: Option<Vec<Playlist>>,
    /// Playlists and covers made this run, for their URIs
    made: usize,
}

/// The folder a generated playlist is in: Moods (with Late inside it), and
/// Archive
fn folders_of(n: usize) -> Vec<String> {
    match n {
        2 | 5 => vec!["Moods".into()],
        3 | 4 => vec!["Moods".into(), "Late".into()],
        9..=11 => vec!["Archive".into()],
        _ => Vec::new(),
    }
}

/// splitmix64: small, deterministic, good enough for made-up names
#[derive(Clone)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed)
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// 0..n
    pub fn below(&mut self, n: usize) -> usize {
        (self.next_u64() % n.max(1) as u64) as usize
    }

    /// 0.0..1.0
    pub fn unit(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1u64 << 24) as f32
    }

    pub fn range(&mut self, lo: usize, hi: usize) -> usize {
        lo + self.below(hi - lo + 1)
    }

    pub fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }

    pub fn chance(&mut self, p: f32) -> bool {
        self.unit() < p
    }
}

const FIRST: &[&str] = &[
    "Mira", "Jonah", "Ilse", "Theo", "Saskia", "Ned", "Ama", "Lior", "Oona", "Felix", "Rosa", "Kai", "Wren", "Otto",
    "Esme", "Bastian", "Noor", "Cass", "Elio", "Margo", "Ines", "Ravi", "Juno", "Hollis",
];
const LAST: &[&str] = &[
    "Vale", "Okafor", "Lindqvist", "Marlowe", "Aster", "Brandt", "Castellane", "Duvall", "Ferro", "Halloran", "Iwata",
    "Kestrel", "Lorne", "Moreau", "Navarro", "Osei", "Pell", "Quist", "Rook", "Sorensen", "Tamsin", "Underhill",
];
const BAND_ADJ: &[&str] = &[
    "Paper", "Velvet", "Hollow", "Quiet", "Golden", "Northern", "Electric", "Silver", "Glass", "Midnight", "Copper",
    "Lucky", "Wild", "Slow", "Static", "Neon", "Amber", "Ghost", "Coral", "Winter",
];
const BAND_NOUN: &[&str] = &[
    "Lanterns", "Harbours", "Foxes", "Satellites", "Engines", "Orchards", "Tides", "Parade", "Machines", "Rivers",
    "Choir", "Arcade", "Pilots", "Gardens", "Hours", "Weather", "Atlas", "Bloom", "Signal", "Comets",
];
const WORDS: &[&str] = &[
    "light", "summer", "river", "glass", "night", "heart", "city", "fire", "ocean", "morning", "shadow", "gold",
    "rain", "stars", "home", "honey", "echo", "velvet", "dust", "moon", "satellite", "lemon", "orbit", "paper",
    "harbour", "fever", "garden", "static", "silver", "wild", "slow", "neon", "tide", "ghost", "coral", "winter",
    "bloom", "weather", "signal", "comet", "atlas", "machine", "pilot", "arcade", "sugar", "thunder", "copper",
    "lantern", "fox", "canyon", "meadow", "salt", "violet", "marble", "sparrow",
];
const TITLE_SHAPES: &[&str] = &[
    "{W} {W}", "The {W}", "{W} of {W}", "{W}", "{W} {W} {W}", "Little {W}", "{W} in the {W}", "All the {W}",
    "Under the {W}", "{W} Again", "Before the {W}", "Last {W}", "{W} & {W}", "No More {W}", "Keep the {W}",
    "{W} (Reprise)", "Sweet {W}", "Somewhere {W}", "{W} Song", "Dear {W}",
];
const PLAYLIST_NAMES: &[&str] = &[
    "Morning Coffee", "Deep Focus", "Late Night Drive", "Sunday Slow", "Running Mix", "Rainy Day", "Kitchen Disco",
    "Old Favourites", "Summer 2026", "Quiet Hours", "Road Trip", "Discoveries", "Songs for Cooking",
    "Weekend Energy",
];
const GENRES: &[&str] = &[
    "indie pop", "dream pop", "folk", "synthwave", "jazz", "neo soul", "shoegaze", "ambient", "post-rock",
    "electronic", "chamber pop", "house",
];

fn title_case(s: &str) -> String {
    let mut out = String::new();
    for (i, word) in s.split(' ').enumerate() {
        if i > 0 {
            out.push(' ');
        }
        let small = i > 0 && matches!(word, "of" | "the" | "in" | "&");
        let mut chars = word.chars();
        if let (Some(first), false) = (chars.next(), small) {
            out.extend(first.to_uppercase());
            out.push_str(chars.as_str());
        } else {
            out.push_str(word);
        }
    }
    out
}

fn title(rng: &mut Rng) -> String {
    let shape = *rng.pick(TITLE_SHAPES);
    let mut out = String::new();
    let mut rest = shape;
    while let Some(i) = rest.find("{W}") {
        out.push_str(&rest[..i]);
        out.push_str(rng.pick(WORDS));
        rest = &rest[i + 3..];
    }
    out.push_str(rest);
    title_case(&out)
}

fn artist_name(rng: &mut Rng) -> String {
    match rng.below(3) {
        0 => format!("The {} {}", rng.pick(BAND_ADJ), rng.pick(BAND_NOUN)),
        1 => format!("{} {}", rng.pick(BAND_ADJ), rng.pick(BAND_NOUN)),
        _ => format!("{} {}", rng.pick(FIRST), rng.pick(LAST)),
    }
}

/// The whole generated library
pub struct Fixture {
    pub user: User,
    pub mixes: Vec<Playlist>,
    pub artists: Vec<Artist>,
    pub albums: Vec<Album>,
    pub playlists: Vec<Playlist>,
    pub liked: Vec<Track>,
    pub recent: Vec<Track>,
    edits: Mutex<Edits>,
}

impl Fixture {
    pub fn tracks(&self) -> impl Iterator<Item = &Track> {
        self.albums.iter().flat_map(|a| a.tracks.iter())
    }

    pub fn generate(seed: u64) -> Self {
        let mut rng = Rng::new(seed);
        let mut seen = std::collections::HashSet::new();
        let mut artists = Vec::new();
        while artists.len() < 28 {
            let name = artist_name(&mut rng);
            if !seen.insert(name.clone()) {
                continue;
            }
            let n = artists.len();
            let mut genres = vec![rng.pick(GENRES).to_string()];
            if rng.chance(0.5) {
                genres.push(rng.pick(GENRES).to_string());
                genres.dedup();
            }
            artists.push(Artist {
                uri: format!("spotify:artist:fx{n:04}"),
                name,
                art: Art::Generated(rng.next_u64()),
                followers: Some(1_000 + rng.next_u64() % 2_400_000),
                genres,
            });
        }

        let mut albums = Vec::new();
        for artist in &artists {
            for _ in 0..rng.range(1, 3) {
                let n = albums.len();
                let kind = match rng.below(10) {
                    0..=5 => AlbumKind::Album,
                    6 | 7 => AlbumKind::Ep,
                    _ => AlbumKind::Single,
                };
                let count = match kind {
                    AlbumKind::Album => rng.range(7, 13),
                    AlbumKind::Ep => rng.range(4, 6),
                    _ => rng.range(1, 2),
                };
                let mut album = Album {
                    uri: format!("spotify:album:fx{n:04}"),
                    name: title(&mut rng),
                    artists: vec![ArtistRef { uri: artist.uri.clone(), name: artist.name.clone() }],
                    art: Art::Generated(rng.next_u64()),
                    year: Some(1994 + rng.below(33) as u16),
                    kind,
                    total_tracks: count as u32,
                    tracks: Vec::new(),
                    label: Some(format!("{} Records", rng.pick(BAND_NOUN))),
                };
                if kind == AlbumKind::Single {
                    album.name = title(&mut rng);
                }
                let album_ref = album.as_ref();
                for t in 0..count {
                    let mut track_artists = album.artists.clone();
                    if rng.chance(0.12) {
                        let feat = rng.pick(&artists);
                        if feat.uri != artist.uri {
                            track_artists.push(ArtistRef { uri: feat.uri.clone(), name: feat.name.clone() });
                        }
                    }
                    let name = if kind == AlbumKind::Single && t == 0 { album.name.clone() } else { title(&mut rng) };
                    album.tracks.push(Track {
                        uri: format!("spotify:track:fx{n:04}{t:02}"),
                        name,
                        artists: track_artists,
                        album: album_ref.clone(),
                        duration_ms: 95_000 + rng.below(260_000) as u64,
                        explicit: rng.chance(0.08),
                        track_number: t as u32 + 1,
                        disc_number: 1,
                        playable: !rng.chance(0.02),
                    });
                }
                albums.push(album);
            }
        }
        // Newest first, like a library sorted by release
        albums.sort_by(|a, b| b.year.cmp(&a.year).then(a.uri.cmp(&b.uri)));

        let all: Vec<Track> = albums.iter().flat_map(|a| a.tracks.iter().cloned()).collect();
        let sample = |rng: &mut Rng, n: usize| -> Vec<Track> {
            let mut picked = Vec::new();
            let mut used = std::collections::HashSet::new();
            while picked.len() < n.min(all.len()) {
                let t = &all[rng.below(all.len())];
                if used.insert(t.uri.clone()) {
                    picked.push(t.clone());
                }
            }
            picked
        };

        let mut playlists = Vec::new();
        for (n, name) in PLAYLIST_NAMES.iter().enumerate() {
            let count = rng.range(14, 42);
            let tracks = sample(&mut rng, count);
            let description = match n % 3 {
                0 => format!("{} and more.", tracks.iter().take(3).map(|t| t.artists[0].name.clone()).collect::<Vec<_>>().join(", ")),
                1 => String::new(),
                _ => "A mix that grew over a few months.".into(),
            };
            playlists.push(Playlist {
                uri: format!("spotify:playlist:fx{n:04}"),
                name: name.to_string(),
                owner: if n % 4 == 3 { "Noor Haddad".into() } else { "You".into() },
                description,
                art: Art::Generated(rng.next_u64()),
                track_count: tracks.len() as u32,
                tracks,
                // One of the followed ones is collaborative
                editable: n % 4 != 3 || n == 11,
                owned: n % 4 != 3,
                folders: folders_of(n),
            });
        }
        let mut mixes = Vec::new();
        for (n, name) in ["Mix 1", "Mix 2", "Mix 3", "Weekly Discoveries", "New for You"].iter().enumerate() {
            let tracks = sample(&mut rng, 30);
            mixes.push(Playlist {
                uri: format!("spotify:playlist:fxmix{n:02}"),
                name: name.to_string(),
                owner: "Spotify".into(),
                description: format!("{} and more", tracks.iter().take(2).map(|t| t.artists[0].name.clone()).collect::<Vec<_>>().join(", ")),
                art: Art::Generated(rng.next_u64()),
                track_count: tracks.len() as u32,
                tracks,
                ..Default::default()
            });
        }
        let liked = sample(&mut rng, 120);
        let recent = sample(&mut rng, 30);
        Fixture {
            mixes,
            user: User { id: "fixture".into(), name: "You".into(), country: Some("US".into()), product: Some("premium".into()) },
            artists,
            albums,
            playlists,
            liked,
            recent,
            edits: Mutex::new(Edits::default()),
        }
    }

    fn edits(&self) -> std::sync::MutexGuard<'_, Edits> {
        self.edits.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Liked Songs as they stand (the generated ones, or as changed)
    fn liked_now(&self) -> Vec<Track> {
        self.edits().liked.clone().unwrap_or_else(|| self.liked.clone())
    }

    /// The library's playlists as they stand
    fn playlists_now(&self) -> Vec<Playlist> {
        self.edits().playlists.clone().unwrap_or_else(|| self.playlists.clone())
    }

    /// A playlist as it stands. One deleted this run is still there by its
    /// URI, as on Spotify.
    fn playlist_now(&self, uri: &str) -> Option<Playlist> {
        self.playlists_now().into_iter().chain(self.playlists.iter().cloned()).chain(self.mixes.iter().cloned()).find(|p| p.uri == uri)
    }

    fn write(&self) -> Result<()> {
        std::thread::sleep(std::time::Duration::from_millis(WRITE_MS.load(Ordering::Relaxed)));
        if FAIL_WRITES.load(Ordering::Relaxed) {
            anyhow::bail!("error trying to connect: dns error");
        }
        if deadline::is_over() {
            return Err(NoAnswer.into());
        }
        Ok(())
    }

    /// What the app hears of a write that landed
    fn landed(&self, what: &str) -> Result<()> {
        log::info!("[fixture] {what}");
        if LOSE_ANSWERS.load(Ordering::Relaxed) {
            return Err(NoAnswer.into());
        }
        Ok(())
    }

    /// Change one of the playlists the owner may change (`owned`: only
    /// their own)
    fn edit(&self, what: &str, uri: &str, owned: bool, change: impl FnOnce(&mut Playlist) -> Result<()>) -> Result<()> {
        let mut all = self.playlists_now();
        let p = all.iter_mut().find(|p| p.uri == uri).ok_or_else(|| anyhow!("no playlist {uri}"))?;
        if !(p.editable && (p.owned || !owned)) {
            anyhow::bail!("{} isn't yours to change", p.name);
        }
        self.write()?;
        change(p)?;
        p.track_count = p.tracks.len() as u32;
        let what = format!("{what} “{}”", p.name);
        self.edits().playlists = Some(all);
        self.landed(&what)
    }

    fn made(&self) -> usize {
        let mut edits = self.edits();
        edits.made += 1;
        edits.made
    }

    fn liked_playlist(&self) -> Playlist {
        let tracks = self.liked_now();
        Playlist {
            uri: LIKED_SONGS.into(),
            name: "Liked Songs".into(),
            owner: self.user.name.clone(),
            description: String::new(),
            art: Art::None,
            track_count: tracks.len() as u32,
            tracks,
            ..Default::default()
        }
    }
}

impl Source for Fixture {
    fn me(&self) -> Result<User> {
        Ok(self.user.clone())
    }

    fn playlists(&self) -> Result<Vec<Playlist>> {
        Ok(self.playlists_now().into_iter().map(|p| Playlist { tracks: Vec::new(), ..p }).collect())
    }

    fn saved_albums(&self) -> Result<Vec<Album>> {
        Ok(self.albums.iter().take(24).map(|a| Album { tracks: Vec::new(), ..a.clone() }).collect())
    }

    fn followed_artists(&self) -> Result<Vec<Artist>> {
        Ok(self.artists.iter().take(18).cloned().collect())
    }

    fn recently_played(&self) -> Result<Vec<Track>> {
        Ok(self.recent.clone())
    }

    fn playlist(&self, uri: &str) -> Result<Playlist> {
        if uri == LIKED_SONGS {
            return Ok(self.liked_playlist());
        }
        self.playlist_now(uri).ok_or_else(|| anyhow!("no playlist {uri}"))
    }

    fn album(&self, uri: &str) -> Result<Album> {
        self.albums.iter().find(|a| a.uri == uri).cloned().ok_or_else(|| anyhow!("no album {uri}"))
    }

    fn artist(&self, uri: &str) -> Result<ArtistPage> {
        let artist = self.artists.iter().find(|a| a.uri == uri).cloned().ok_or_else(|| anyhow!("no artist {uri}"))?;
        let own: Vec<&Album> = self.albums.iter().filter(|a| a.artists.iter().any(|r| r.uri == uri)).collect();
        let mut top: Vec<Track> = own.iter().flat_map(|a| a.tracks.iter().cloned()).collect();
        // A stable "popularity": by a hash of the URI
        top.sort_by_key(|t| Rng::new(t.uri.bytes().fold(7u64, |h, b| h.wrapping_mul(31).wrapping_add(b as u64))).next_u64());
        top.truncate(10);
        let strip = |a: &&Album| Album { tracks: Vec::new(), ..(*a).clone() };
        Ok(ArtistPage {
            artist,
            top_tracks: top,
            albums: own.iter().filter(|a| a.kind != AlbumKind::Single).map(strip).collect(),
            singles: own.iter().filter(|a| a.kind == AlbumKind::Single).map(strip).collect(),
        })
    }

    /// The others, starting after this one; the last artist has none (a
    /// page without the shelf)
    fn related_artists(&self, uri: &str) -> Result<Vec<Artist>> {
        let at = self.artists.iter().position(|a| a.uri == uri).ok_or_else(|| anyhow!("no artist {uri}"))?;
        if at + 1 == self.artists.len() {
            return Ok(Vec::new());
        }
        Ok(self.artists.iter().cycle().skip(at + 1).take(self.artists.len().min(21) - 1).cloned().collect())
    }

    fn made_for_you(&self) -> Result<Vec<Playlist>> {
        Ok(self.mixes.iter().map(|p| Playlist { tracks: Vec::new(), ..p.clone() }).collect())
    }

    fn save_tracks(&self, tracks: &[Track]) -> Result<()> {
        self.write()?;
        let mut liked = self.liked_now();
        liked.retain(|t| !tracks.iter().any(|n| n.uri == t.uri));
        let mut fresh: Vec<Track> = Vec::new();
        for t in tracks {
            if !fresh.iter().any(|f| f.uri == t.uri) {
                fresh.push(t.clone());
            }
        }
        fresh.extend(liked);
        self.edits().liked = Some(fresh);
        Ok(())
    }

    fn remove_saved_tracks(&self, uris: &[String]) -> Result<()> {
        self.write()?;
        let mut liked = self.liked_now();
        liked.retain(|t| !uris.contains(&t.uri));
        self.edits().liked = Some(liked);
        Ok(())
    }

    fn add_to_playlist(&self, playlist: &str, tracks: &[Track]) -> Result<()> {
        self.edit("added to", playlist, false, |p| {
            p.tracks.extend(tracks.iter().cloned());
            Ok(())
        })
    }

    fn remove_from_playlist(&self, playlist: &str, rows: &[PlaylistRow]) -> Result<()> {
        self.edit("removed from", playlist, false, |p| PlaylistRow::remove_from(rows, &mut p.tracks))
    }

    fn move_in_playlist(&self, playlist: &str, rows: &[PlaylistRow], before: Option<&PlaylistRow>) -> Result<()> {
        self.edit("moved in", playlist, false, |p| {
            let uris: Vec<&str> = p.tracks.iter().map(|t| t.uri.as_str()).collect();
            let order = PlaylistRow::moved_order(rows, before, uris.iter().copied())?;
            p.tracks = order.into_iter().map(|i| p.tracks[i].clone()).collect();
            Ok(())
        })
    }

    fn create_playlist(&self, name: &str, description: &str) -> Result<Playlist> {
        self.write()?;
        let p = Playlist {
            uri: format!("spotify:playlist:fxnew{:02}", self.made()),
            name: name.into(),
            owner: self.user.name.clone(),
            description: description.into(),
            editable: true,
            owned: true,
            ..Default::default()
        };
        let mut all = self.playlists_now();
        all.insert(0, p.clone());
        self.edits().playlists = Some(all);
        self.landed(&format!("made “{name}”"))?;
        Ok(p)
    }

    fn edit_playlist(&self, playlist: &str, edit: &PlaylistEdit) -> Result<()> {
        self.edit("changed", playlist, true, |p| {
            if let Some(name) = &edit.name {
                p.name = name.clone();
            }
            if let Some(d) = &edit.description {
                p.description = d.clone();
            }
            Ok(())
        })
    }

    /// The picture itself isn't kept: only the app that sent it shows it
    fn set_playlist_cover(&self, playlist: &str, _jpeg: &[u8]) -> Result<Art> {
        let art = Art::Urls(vec![(format!("fixture:cover:{}", self.made()), 0)]);
        self.edit("a cover for", playlist, true, |p| {
            p.art = art.clone();
            Ok(())
        })?;
        Ok(art)
    }

    fn delete_playlist(&self, playlist: &str) -> Result<()> {
        let answer = self.edit("deleted", playlist, true, |_| Ok(()));
        if answer.is_ok() || LOSE_ANSWERS.load(Ordering::Relaxed) {
            self.edits().playlists.iter_mut().for_each(|all| all.retain(|p| p.uri != playlist));
        }
        answer
    }

    fn search(&self, query: &str) -> Result<SearchResults> {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return Ok(SearchResults { query: query.into(), ..Default::default() });
        }
        let hit = |s: &str| s.to_lowercase().contains(&q);
        Ok(SearchResults {
            query: query.into(),
            tracks: self
                .tracks()
                .filter(|t| hit(&t.name) || t.artists.iter().any(|a| hit(&a.name)) || hit(&t.album.name))
                .take(20)
                .cloned()
                .collect(),
            albums: self
                .albums
                .iter()
                .filter(|a| hit(&a.name) || a.artists.iter().any(|r| hit(&r.name)))
                .take(12)
                .map(|a| Album { tracks: Vec::new(), ..a.clone() })
                .collect(),
            artists: self.artists.iter().filter(|a| hit(&a.name)).take(12).cloned().collect(),
            playlists: self
                .playlists_now()
                .into_iter()
                .filter(|p| hit(&p.name))
                .take(12)
                .map(|p| Playlist { tracks: Vec::new(), ..p })
                .collect(),
        })
    }
}

// Cover art: one of six compositions in a palette built around a random hue

fn hsl(h: f32, s: f32, l: f32) -> [f32; 3] {
    let q = if l < 0.5 { l * (1. + s) } else { l + s - l * s };
    let p = 2. * l - q;
    let hue = |mut t: f32| {
        t = t.rem_euclid(1.);
        if t < 1. / 6. {
            p + (q - p) * 6. * t
        } else if t < 0.5 {
            q
        } else if t < 2. / 3. {
            p + (q - p) * (2. / 3. - t) * 6.
        } else {
            p
        }
    };
    let h = (h / 360.).rem_euclid(1.);
    [hue(h + 1. / 3.), hue(h), hue(h - 1. / 3.)]
}

fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

fn smooth(edge: f32, x: f32, aa: f32) -> f32 {
    ((x - edge) / aa + 0.5).clamp(0., 1.)
}

struct Composition {
    style: u8,
    palette: [[f32; 3]; 4],
    /// Shape parameters, 0..1
    k: [f32; 8],
}

impl Composition {
    fn new(seed: u64) -> Self {
        let mut rng = Rng::new(seed ^ 0xc0ffee);
        let hue = rng.unit() * 360.;
        let harmony = *rng.pick(&[25f32, 40., 150., 180., 210.]);
        let sat = 0.3 + rng.unit() * 0.4;
        let dark = rng.chance(0.5);
        let palette = [
            hsl(hue, sat, if dark { 0.16 } else { 0.78 }),
            hsl(hue, sat, if dark { 0.36 } else { 0.58 }),
            hsl(hue + harmony, sat * 0.9, 0.55),
            hsl(hue + harmony * 0.5, sat * 0.5, if dark { 0.88 } else { 0.22 }),
        ];
        let mut k = [0f32; 8];
        for v in &mut k {
            *v = rng.unit();
        }
        Composition { style: rng.below(6) as u8, palette, k }
    }

    /// The color at (u, v), both 0..1 from the top left; `aa` is one pixel
    fn shade(&self, u: f32, v: f32, aa: f32) -> [f32; 3] {
        let [p0, p1, p2, p3] = self.palette;
        let k = self.k;
        match self.style {
            // A sun on a soft gradient
            0 => {
                let ground = lerp3(p0, p1, v * 0.8 + u * 0.2);
                let (cx, cy, r) = (0.3 + k[0] * 0.4, 0.3 + k[1] * 0.4, 0.18 + k[2] * 0.14);
                let d = ((u - cx).powi(2) + (v - cy).powi(2)).sqrt();
                let sun = lerp3(ground, p2, 1. - smooth(r, d, aa));
                let ring = 1. - smooth(0.006 + aa, (d - r - 0.06).abs(), aa);
                lerp3(sun, p3, ring * 0.6)
            }
            // Concentric rings
            1 => {
                let (cx, cy) = (k[0], 0.2 + k[1] * 0.6);
                let d = ((u - cx).powi(2) + (v - cy).powi(2)).sqrt();
                let m = 6. + k[2] * 8.;
                let band = d * m;
                let i = band.floor() as i32;
                let pick = |i: i32| [p0, p1, p2, p1][i.rem_euclid(4) as usize];
                lerp3(pick(i), pick(i + 1), smooth(1. - aa * m, band.fract(), aa * m))
            }
            // Diagonal bands
            2 => {
                let angle = 0.4 + k[0] * 0.8;
                let t = u * angle.cos() + v * angle.sin();
                let w = 0.12 + k[1] * 0.12;
                let i = (t / w).floor() as i32;
                let f = (t / w).fract();
                let pick = |i: i32| [p0, p1, p2, p3][(i.rem_euclid(5) as usize).min(3)];
                let a = pick(i);
                let b = pick(i + 1);
                lerp3(a, b, smooth(1. - aa / w, f, aa / w))
            }
            // A grid of tiles, some holding circles
            3 => {
                let n = 3. + (k[0] * 3.).floor();
                let (gx, gy) = ((u * n).floor(), (v * n).floor());
                let h = ((gx * 7. + gy * 13. + k[1] * 100.).sin() * 43758.5).fract().abs();
                let tile = [p0, p1, p2, p3][(h * 4.) as usize % 4];
                let (fx, fy) = ((u * n).fract() - 0.5, (v * n).fract() - 0.5);
                let d = (fx * fx + fy * fy).sqrt();
                let circle = [p3, p0, p1, p2][(h * 4.) as usize % 4];
                if h > 0.45 {
                    lerp3(tile, circle, 1. - smooth(0.36, d, aa * n))
                } else {
                    tile
                }
            }
            // A horizon with a striped sun
            4 => {
                let horizon = 0.55 + k[0] * 0.2;
                let sky = lerp3(p3, p1, (v / horizon).min(1.));
                let (cx, r) = (0.3 + k[1] * 0.4, 0.2 + k[2] * 0.1);
                let d = ((u - cx).powi(2) + (v - horizon).powi(2)).sqrt();
                // The sun's lower half is cut by bands that thicken toward the horizon
                let above = horizon - v;
                let stripe = if above < r * 0.55 { (((above / (r * 0.55)) * 5.).fract() > 0.45) as i32 as f32 } else { 1. };
                let in_sun = (1. - smooth(r, d, aa)) * stripe;
                let with_sun = lerp3(sky, p2, in_sun);
                let ground = lerp3(p0, p1, (v - horizon) * 0.8);
                lerp3(with_sun, ground, smooth(horizon, v, aa))
            }
            // Waves
            _ => {
                let freq = 1.5 + k[0] * 3.;
                let amp = 0.03 + k[1] * 0.06;
                let y = v + (u * freq * std::f32::consts::TAU + k[2] * 6.).sin() * amp;
                let bands = 5. + (k[3] * 4.).floor();
                let i = (y * bands).floor() as i32;
                let pick = |i: i32| [p0, p1, p2, p3, p1][i.rem_euclid(5) as usize];
                let f = (y * bands).fract();
                lerp3(pick(i), pick(i + 1), smooth(1. - aa * bands, f, aa * bands))
            }
        }
    }
}

/// A `size`×`size` cover for `seed`: gradients and shapes, 2×2 supersampled,
/// with a little grain
pub fn cover(seed: u64, size: u32) -> RgbaImage {
    let comp = Composition::new(seed);
    let size = size.max(1);
    let aa = 1.0 / size as f32;
    let mut img = RgbaImage::new(size, size);
    for (x, y, px) in img.enumerate_pixels_mut() {
        let mut acc = [0f32; 3];
        for (dx, dy) in [(0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)] {
            let c = comp.shade((x as f32 + dx) * aa, (y as f32 + dy) * aa, aa);
            for i in 0..3 {
                acc[i] += c[i] * 0.25;
            }
        }
        let grain = (((x.wrapping_mul(73856093) ^ y.wrapping_mul(19349663)) % 997) as f32 / 997. - 0.5) * 0.025;
        let ch = |v: f32| ((v + grain).clamp(0., 1.) * 255.).round() as u8;
        *px = image::Rgba([ch(acc[0]), ch(acc[1]), ch(acc[2]), 255]);
    }
    img
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_library_is_big_enough_and_stable() {
        let a = Fixture::generate(1);
        let b = Fixture::generate(1);
        let n = a.tracks().count();
        assert!((250..=400).contains(&n), "{n} tracks");
        assert_eq!(a.albums.len(), b.albums.len());
        assert_eq!(a.albums[3].name, b.albums[3].name);
        assert_eq!(a.playlists.len(), PLAYLIST_NAMES.len());
        assert_eq!(a.liked.len(), 120);
        // URIs are unique
        let mut uris: Vec<_> = a.tracks().map(|t| t.uri.clone()).collect();
        uris.sort();
        uris.dedup();
        assert_eq!(uris.len(), n);
        // Every track names its album's artists (not its own, which may add a feature)
        for al in &a.albums {
            for t in &al.tracks {
                assert_eq!(t.album.artists, al.artists, "{}", t.name);
            }
        }
    }

    #[test]
    fn source_calls() {
        let f = Fixture::generate(1);
        let p = f.playlists().unwrap();
        assert!(p.iter().all(|p| p.tracks.is_empty() && p.track_count > 0));
        let full = f.playlist(&p[0].uri).unwrap();
        assert_eq!(full.tracks.len() as u32, full.track_count);
        assert_eq!(f.playlist(LIKED_SONGS).unwrap().tracks.len(), 120);
        let album = f.album(&f.albums[0].uri).unwrap();
        assert_eq!(album.tracks.len() as u32, album.total_tracks);
        let artist = f.artist(&f.artists[0].uri).unwrap();
        assert!(!artist.top_tracks.is_empty());
        assert!(artist.albums.len() + artist.singles.len() >= 1);
        let name = f.artists[0].name.clone();
        let results = f.search(&name).unwrap();
        assert!(results.artists.iter().any(|a| a.name == name));
        assert!(f.search("   ").unwrap().is_empty());
        assert!(f.album("spotify:album:nope").is_err());
    }

    #[test]
    fn writes_change_this_runs_library_only() {
        let _turn = WRITING.lock().unwrap_or_else(|e| e.into_inner());
        let f = Fixture::generate(1);
        let liked = f.playlist(LIKED_SONGS).unwrap().tracks;
        let song = f.albums[0].tracks[0].clone();
        let already = liked[3].clone();
        f.save_tracks(&[song.clone(), already.clone()]).unwrap();
        let now = f.playlist(LIKED_SONGS).unwrap().tracks;
        assert_eq!(now.len(), liked.len() + 1 - liked.iter().any(|t| t.uri == song.uri) as usize);
        assert_eq!((now[0].uri.as_str(), now[1].uri.as_str()), (song.uri.as_str(), already.uri.as_str()), "newest first, a song liked again moves up");
        assert!(f.liked_uris().unwrap().contains(&song.uri));
        f.remove_saved_tracks(std::slice::from_ref(&song.uri)).unwrap();
        assert!(!f.liked_uris().unwrap().contains(&song.uri));
        assert_eq!(f.liked_preview(5).unwrap().0, f.playlist(LIKED_SONGS).unwrap().tracks.len());

        let mine = f.playlists().unwrap().into_iter().find(|p| p.editable).unwrap();
        let before = f.playlist(&mine.uri).unwrap();
        f.add_to_playlist(&mine.uri, &[song.clone(), song.clone()]).unwrap();
        let after = f.playlist(&mine.uri).unwrap();
        assert_eq!(after.tracks.len(), before.tracks.len() + 2);
        assert_eq!(after.tracks.last().unwrap().uri, song.uri, "added at the end");
        let summary = f.playlists().unwrap().into_iter().find(|p| p.uri == mine.uri).unwrap();
        assert_eq!(summary.track_count, after.track_count, "the library list counts them too");
        let rows = PlaylistRow::of(&after.tracks, &[0, after.tracks.len() - 1]);
        f.remove_from_playlist(&mine.uri, &rows).unwrap();
        let back = f.playlist(&mine.uri).unwrap();
        assert_eq!(back.tracks.len(), before.tracks.len());
        assert_eq!(back.tracks[0].uri, before.tracks[1].uri);
        assert_eq!(back.tracks.last().unwrap().uri, song.uri, "one copy of the song stays");

        // Reordered: the last song to the top, then back down
        let names = |p: &Playlist| p.tracks.iter().map(|t| t.uri.clone()).collect::<Vec<_>>();
        let row = |p: &Playlist, i: usize| PlaylistRow::of(&p.tracks, &[i]).remove(0);
        let last = back.tracks.len() - 1;
        f.move_in_playlist(&mine.uri, &[row(&back, last)], Some(&row(&back, 0))).unwrap();
        let moved = f.playlist(&mine.uri).unwrap();
        assert_eq!((names(&moved)[0].as_str(), &names(&moved)[1..]), (song.uri.as_str(), &names(&back)[..last]));
        f.move_in_playlist(&mine.uri, &[row(&moved, 0)], None).unwrap();
        assert_eq!(names(&f.playlist(&mine.uri).unwrap()), names(&back));

        // Someone else's playlist, or a failing network, changes nothing
        let theirs = f.playlists().unwrap().into_iter().find(|p| !p.editable).unwrap();
        assert!(f.add_to_playlist(&theirs.uri, std::slice::from_ref(&song)).is_err());
        FAIL_WRITES.store(true, Ordering::Relaxed);
        let failed = f.save_tracks(std::slice::from_ref(&song));
        FAIL_WRITES.store(false, Ordering::Relaxed);
        assert!(failed.is_err());
        assert!(!f.liked_uris().unwrap().contains(&song.uri));
        // Another run starts from the generated library again
        assert_eq!(Fixture::generate(1).playlist(&mine.uri).unwrap().tracks.len(), before.tracks.len());
    }

    /// `FAIL_WRITES` is every fixture's: the tests that write take turns
    static WRITING: Mutex<()> = Mutex::new(());

    #[test]
    fn playlists_are_made_changed_and_deleted() {
        let _turn = WRITING.lock().unwrap_or_else(|e| e.into_inner());
        let f = Fixture::generate(2);
        let n = f.playlists().unwrap().len();
        let new = f.create_playlist("Night Drive", "").unwrap();
        assert!(new.owned && new.editable && new.tracks.is_empty());
        assert_eq!(f.playlists().unwrap()[0].uri, new.uri, "first in the library");
        f.edit_playlist(&new.uri, &PlaylistEdit { name: None, description: Some("Late.".into()) }).unwrap();
        f.add_to_playlist(&new.uri, &f.albums[0].tracks[..1]).unwrap();
        let art = f.set_playlist_cover(&new.uri, b"jpeg").unwrap();
        let now = f.playlist(&new.uri).unwrap();
        assert_eq!((now.name.as_str(), now.description.as_str(), now.track_count, &now.art), ("Night Drive", "Late.", 1, &art));
        f.delete_playlist(&new.uri).unwrap();
        assert_eq!(f.playlists().unwrap().len(), n);
        assert!(!f.playlists().unwrap().iter().any(|p| p.uri == new.uri));

        let theirs = f.playlists().unwrap().into_iter().find(|p| !p.owned).unwrap();
        let rename = PlaylistEdit { name: Some("Mine now".into()), description: None };
        assert!(f.edit_playlist(&theirs.uri, &rename).is_err());
        assert!(f.set_playlist_cover(&theirs.uri, b"jpeg").is_err());
        assert!(f.delete_playlist(&theirs.uri).is_err());
        assert!(f.playlists().unwrap().iter().any(|p| p.folders.len() == 2), "a folder in a folder");
    }

    #[test]
    fn covers_are_deterministic_and_varied() {
        let a = cover(42, 64);
        let b = cover(42, 64);
        assert_eq!(a.as_raw(), b.as_raw());
        assert_eq!(a.dimensions(), (64, 64));
        // Different seeds give different covers, and none is a flat color
        let mut distinct = std::collections::HashSet::new();
        for seed in 0..24 {
            let img = cover(seed, 32);
            let first = img.get_pixel(0, 0).0;
            assert!(img.pixels().any(|p| p.0.iter().zip(first).any(|(a, b)| a.abs_diff(b) > 24)), "seed {seed} is flat");
            distinct.insert(img.into_raw());
        }
        assert_eq!(distinct.len(), 24);
    }

    #[test]
    fn titles_read_like_titles() {
        let mut rng = Rng::new(3);
        for _ in 0..200 {
            let t = title(&mut rng);
            assert!(!t.contains("{W}"));
            assert!(t.chars().next().unwrap().is_uppercase(), "{t}");
        }
    }
}
