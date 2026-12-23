//! Track, album and artist metadata from spclient's batched lookup
//! (`/extended-metadata/v0/extended-metadata`, the same one the desktop
//! client uses), turned into Markify's model and kept in memory.
//!
//! Lookups are batched ([`BATCH`] entities per request) and run a few at a
//! time ([`PARALLEL`]); whatever is already cached isn't asked for again.

use super::spclient::Spclient;
use crate::model::*;
use anyhow::{anyhow, Result};
use librespot_core::SpotifyId;
use librespot_protocol::extended_metadata::{BatchedEntityRequest, EntityRequest, ExtensionQuery};
use librespot_protocol::extension_kind::ExtensionKind;
use librespot_protocol::metadata as pb;
use protobuf::{EnumOrUnknown, Message};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// Entities per lookup
pub const BATCH: usize = 200;
/// Lookups in flight at once
pub const PARALLEL: usize = 3;
/// Past this many cached entities of one kind, the cache starts over
const CACHE_CAP: usize = 100_000;

/// Base for cover and portrait URLs (`https://i.scdn.co/image/<hex file id>`)
pub const IMAGE_BASE: &str = "https://i.scdn.co/image/";

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// `spotify:<kind>:<base62>` from a 16-byte gid
pub fn gid_uri(kind: &str, gid: &[u8]) -> Option<String> {
    let id = SpotifyId::from_raw(gid).ok()?;
    Some(format!("spotify:{kind}:{}", id.to_base62().ok()?))
}

/// Spotify's image sizes, when the message doesn't give a width
fn size_width(size: pb::image::Size) -> u32 {
    match size {
        pb::image::Size::SMALL => 64,
        pb::image::Size::DEFAULT => 300,
        pb::image::Size::LARGE => 640,
        pb::image::Size::XLARGE => 1280,
    }
}

/// Cover or portrait URLs, largest first
pub fn art_from_images<'a>(images: impl IntoIterator<Item = &'a pb::Image>) -> Art {
    let mut urls: Vec<(String, u32)> = images
        .into_iter()
        .filter(|i| !i.file_id().is_empty())
        .map(|i| {
            let width = if i.width() > 0 { i.width() as u32 } else { size_width(i.size()) };
            (format!("{IMAGE_BASE}{}", hex(i.file_id())), width)
        })
        .collect();
    urls.sort_by_key(|u| std::cmp::Reverse(u.1));
    urls.dedup_by(|a, b| a.0 == b.0);
    if urls.is_empty() {
        Art::None
    } else {
        Art::Urls(urls)
    }
}

fn album_art(album: &pb::Album) -> Art {
    match album.cover_group.as_ref() {
        Some(g) if !g.image.is_empty() => art_from_images(&g.image),
        _ => art_from_images(&album.cover),
    }
}

fn artist_art(artist: &pb::Artist) -> Art {
    match artist.portrait_group.as_ref() {
        Some(g) if !g.image.is_empty() => art_from_images(&g.image),
        _ => art_from_images(&artist.portrait),
    }
}

fn artist_refs(artists: &[pb::Artist]) -> Vec<ArtistRef> {
    artists
        .iter()
        .filter_map(|a| Some(ArtistRef { uri: gid_uri("artist", a.gid())?, name: a.name().to_string() }))
        .collect()
}

/// Whether a track can be played in `country` (by its restrictions; when it
/// can't, an alternative release may still be playable, which librespot
/// switches to by itself)
fn playable_in(track: &pb::Track, country: &str) -> bool {
    let restricted = |r: &pb::Restriction| {
        if r.has_countries_forbidden() {
            !country.is_empty() && country_listed(r.countries_forbidden(), country)
        } else if r.has_countries_allowed() {
            country.is_empty() || !country_listed(r.countries_allowed(), country)
        } else {
            false
        }
    };
    let ok = !track.restriction.iter().any(restricted);
    ok || track.alternative.iter().any(|alt| !alt.restriction.iter().any(restricted))
}

/// Restriction lists are country codes run together ("USCAGB")
fn country_listed(list: &str, country: &str) -> bool {
    list.as_bytes().chunks(2).any(|c| c == country.as_bytes())
}

pub fn track_from(t: &pb::Track, country: &str) -> Option<Track> {
    let uri = gid_uri("track", t.gid())?;
    let album = t.album.as_ref();
    Some(Track {
        uri,
        name: t.name().to_string(),
        artists: artist_refs(&t.artist),
        album: AlbumRef {
            uri: album.and_then(|a| gid_uri("album", a.gid())).unwrap_or_default(),
            name: album.map(|a| a.name().to_string()).unwrap_or_default(),
            art: album.map(album_art).unwrap_or_default(),
            // The track's album message names the album's own artists
            artists: album.map(|a| artist_refs(&a.artist)).unwrap_or_default(),
        },
        duration_ms: t.duration().max(0) as u64,
        explicit: t.explicit(),
        track_number: t.number().max(0) as u32,
        disc_number: t.disc_number().max(1) as u32,
        playable: playable_in(t, country),
    })
}

fn album_kind(a: &pb::Album) -> AlbumKind {
    use pb::album::Type;
    match a.type_() {
        Type::SINGLE => AlbumKind::Single,
        Type::EP => AlbumKind::Ep,
        Type::COMPILATION => AlbumKind::Compilation,
        _ => match a.type_str() {
            "ep" | "EP" => AlbumKind::Ep,
            _ => AlbumKind::Album,
        },
    }
}

/// An album; its `tracks` are bare (uri and position only) until filled
/// from a track lookup
pub fn album_from(a: &pb::Album) -> Option<(Album, Vec<String>)> {
    let uri = gid_uri("album", a.gid())?;
    let track_uris: Vec<String> =
        a.disc.iter().flat_map(|d| d.track.iter()).filter_map(|t| gid_uri("track", t.gid())).collect();
    let year = a.date.as_ref().map(|d| d.year()).filter(|&y| y > 0).map(|y| y as u16);
    Some((
        Album {
            uri,
            name: a.name().to_string(),
            artists: artist_refs(&a.artist),
            art: album_art(a),
            year,
            kind: album_kind(a),
            total_tracks: track_uris.len() as u32,
            tracks: Vec::new(),
            label: Some(a.label().to_string()).filter(|l| !l.is_empty()),
        },
        track_uris,
    ))
}

/// What an artist's own metadata says about their releases
#[derive(Clone, Debug, Default)]
pub struct ArtistMeta {
    pub artist: Artist,
    /// Top tracks for the owner's country (else the global list)
    pub top_tracks: Vec<String>,
    pub albums: Vec<String>,
    pub singles: Vec<String>,
    pub compilations: Vec<String>,
}

pub fn artist_from(a: &pb::Artist, country: &str) -> Option<ArtistMeta> {
    let uri = gid_uri("artist", a.gid())?;
    let top = a
        .top_track
        .iter()
        .find(|t| t.country() == country)
        .or_else(|| a.top_track.iter().find(|t| t.country().is_empty()))
        .or_else(|| a.top_track.first());
    let groups = |g: &[pb::AlbumGroup]| -> Vec<String> {
        // Each group is one release; its first album is the current edition
        g.iter().filter_map(|g| g.album.first()).filter_map(|al| gid_uri("album", al.gid())).collect()
    };
    Some(ArtistMeta {
        artist: Artist { uri, name: a.name().to_string(), art: artist_art(a), followers: None, genres: Vec::new() },
        top_tracks: top.map(|t| t.track.iter().filter_map(|t| gid_uri("track", t.gid())).collect()).unwrap_or_default(),
        albums: groups(&a.album_group),
        singles: groups(&a.single_group),
        compilations: groups(&a.compilation_group),
    })
}

/// A local file's URI (`spotify:local:artist:album:title:seconds`, each part
/// URL-encoded with `+` for spaces) as a track. Local files can't be
/// streamed, so it isn't playable.
pub fn local_track(uri: &str) -> Option<Track> {
    let rest = uri.strip_prefix("spotify:local:")?;
    let parts: Vec<String> = rest.split(':').map(url_decode).collect();
    let [artist, album, title, secs] = parts.as_slice() else { return None };
    Some(Track {
        uri: uri.to_string(),
        name: title.clone(),
        artists: if artist.is_empty() { vec![] } else { vec![ArtistRef { uri: String::new(), name: artist.clone() }] },
        album: AlbumRef { name: album.clone(), ..Default::default() },
        duration_ms: secs.parse::<u64>().unwrap_or(0) * 1000,
        explicit: false,
        track_number: 0,
        disc_number: 1,
        playable: false,
    })
}

pub fn url_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < bytes.len() => {
                match u8::from_str_radix(std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("zz"), 16) {
                    Ok(b) => {
                        out.push(b);
                        i += 2;
                    }
                    Err(_) => out.push(b'%'),
                }
            }
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[derive(Default)]
struct Cache {
    tracks: HashMap<String, Track>,
    albums: HashMap<String, (Album, Vec<String>)>,
    artists: HashMap<String, ArtistMeta>,
}

/// (uri, protobuf bytes) for each entity a lookup answered for
type Found = Vec<(String, Vec<u8>)>;

/// Batched, cached metadata lookups
#[derive(Clone)]
pub struct Metadata {
    sp: Spclient,
    cache: Arc<Mutex<Cache>>,
}

impl Metadata {
    pub fn new(sp: Spclient) -> Self {
        Metadata { sp, cache: Arc::new(Mutex::new(Cache::default())) }
    }

    fn country(&self) -> String {
        self.sp.session().librespot().country()
    }

    /// Raw lookups for `uris` of one kind, in batches, a few at a time.
    /// Returns (uri, protobuf bytes) for each entity Spotify answered for.
    fn lookup(&self, kind: ExtensionKind, uris: &[String]) -> Result<Vec<(String, Vec<u8>)>> {
        let chunks: Vec<&[String]> = uris.chunks(BATCH).collect();
        let mut out = Vec::new();
        for group in chunks.chunks(PARALLEL) {
            let end = crate::deadline::end();
            let results: Vec<Result<Found>> = std::thread::scope(|scope| {
                let handles: Vec<_> = group
                    .iter()
                    .map(|chunk| scope.spawn(move || crate::deadline::until(end, || self.lookup_batch(kind, chunk))))
                    .collect();
                handles
                    .into_iter()
                    .map(|h| h.join().unwrap_or_else(|_| Err(anyhow!("metadata lookup panicked"))))
                    .collect()
            });
            for r in results {
                out.extend(r?);
            }
        }
        Ok(out)
    }

    fn lookup_batch(&self, kind: ExtensionKind, uris: &[String]) -> Result<Vec<(String, Vec<u8>)>> {
        let req = BatchedEntityRequest {
            entity_request: uris
                .iter()
                .map(|uri| EntityRequest {
                    entity_uri: uri.clone(),
                    query: vec![ExtensionQuery { extension_kind: EnumOrUnknown::new(kind), ..Default::default() }],
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        let body = req.write_to_bytes()?;
        let at = std::time::Instant::now();
        let bytes = self.sp.query(super::spclient::ReadEndpoint::ExtendedMetadata, body)?;
        let net = at.elapsed();
        let res = librespot_protocol::extended_metadata::BatchedExtensionResponse::parse_from_bytes(&bytes)?;
        log::debug!(
            "[metadata] {kind:?} x{}: {:.0} ms request, {} KB, envelope parsed in {:.1} ms",
            uris.len(),
            net.as_secs_f64() * 1e3,
            bytes.len() / 1024,
            (at.elapsed() - net).as_secs_f64() * 1e3
        );
        let mut out = Vec::new();
        for array in res.extended_metadata {
            for data in array.extension_data {
                if let Some(any) = data.extension_data.into_option() {
                    if !any.value.is_empty() {
                        out.push((data.entity_uri, any.value));
                    }
                }
            }
        }
        Ok(out)
    }

    /// Tracks for `uris`, in order; ones Spotify doesn't know are left out.
    /// Local files come back built from their URI.
    pub fn tracks(&self, uris: &[String]) -> Result<Vec<Track>> {
        let missing: Vec<String> = {
            let cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
            let mut seen = std::collections::HashSet::new();
            uris.iter()
                .filter(|u| u.starts_with("spotify:track:") && !cache.tracks.contains_key(*u) && seen.insert(*u))
                .cloned()
                .collect()
        };
        if !missing.is_empty() {
            let country = self.country();
            let found = self.lookup(ExtensionKind::TRACK_V4, &missing)?;
            let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
            if cache.tracks.len() + found.len() > CACHE_CAP {
                cache.tracks.clear();
            }
            let decode = std::time::Instant::now();
            let count = found.len();
            for (uri, bytes) in found {
                if let Some(t) = pb::Track::parse_from_bytes(&bytes).ok().and_then(|t| track_from(&t, &country)) {
                    // Keyed by the URI asked for (relinked tracks answer with another id)
                    cache.tracks.insert(uri, t);
                }
            }
            log::debug!("[metadata] decoded {count} tracks in {:.1} ms", decode.elapsed().as_secs_f64() * 1e3);
        }
        let cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        Ok(uris
            .iter()
            .filter_map(|u| if u.starts_with("spotify:local:") { local_track(u) } else { cache.tracks.get(u).cloned() })
            .collect())
    }

    /// Albums (without their tracks) for `uris`, in order
    pub fn albums(&self, uris: &[String]) -> Result<Vec<Album>> {
        Ok(self.albums_with_tracks(uris)?.into_iter().map(|(a, _)| a).collect())
    }

    /// Albums for `uris`, each with its track URIs
    pub fn albums_with_tracks(&self, uris: &[String]) -> Result<Vec<(Album, Vec<String>)>> {
        let missing: Vec<String> = {
            let cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
            uris.iter().filter(|u| !cache.albums.contains_key(*u)).cloned().collect()
        };
        if !missing.is_empty() {
            let found = self.lookup(ExtensionKind::ALBUM_V4, &missing)?;
            let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
            if cache.albums.len() + found.len() > CACHE_CAP {
                cache.albums.clear();
            }
            let decode = std::time::Instant::now();
            let count = found.len();
            for (uri, bytes) in found {
                if let Some(a) = pb::Album::parse_from_bytes(&bytes).ok().and_then(|a| album_from(&a)) {
                    cache.albums.insert(uri, a);
                }
            }
            log::debug!("[metadata] decoded {count} albums in {:.1} ms", decode.elapsed().as_secs_f64() * 1e3);
        }
        let cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        Ok(uris.iter().filter_map(|u| cache.albums.get(u).cloned()).collect())
    }

    /// Artists for `uris`, in order, with their releases
    pub fn artists(&self, uris: &[String]) -> Result<Vec<ArtistMeta>> {
        let missing: Vec<String> = {
            let cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
            uris.iter().filter(|u| !cache.artists.contains_key(*u)).cloned().collect()
        };
        if !missing.is_empty() {
            let country = self.country();
            let found = self.lookup(ExtensionKind::ARTIST_V4, &missing)?;
            let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
            if cache.artists.len() + found.len() > CACHE_CAP {
                cache.artists.clear();
            }
            let decode = std::time::Instant::now();
            let count = found.len();
            for (uri, bytes) in found {
                if let Some(a) = pb::Artist::parse_from_bytes(&bytes).ok().and_then(|a| artist_from(&a, &country)) {
                    cache.artists.insert(uri, a);
                }
            }
            log::debug!("[metadata] decoded {count} artists in {:.1} ms", decode.elapsed().as_secs_f64() * 1e3);
        }
        let cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        Ok(uris.iter().filter_map(|u| cache.artists.get(u).cloned()).collect())
    }

    /// An album with its tracks filled in
    pub fn album(&self, uri: &str) -> Result<Album> {
        let (mut album, track_uris) = self
            .albums_with_tracks(&[uri.to_string()])?
            .into_iter()
            .next()
            .ok_or_else(|| super::NotFound(uri.to_string()))?;
        album.tracks = self.tracks(&track_uris)?;
        // The album's own art on every track (a track's album may be another edition)
        for t in &mut album.tracks {
            if t.album.art.is_none() {
                t.album.art = album.art.clone();
            }
        }
        Ok(album)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gid(n: u8) -> Vec<u8> {
        let mut g = vec![0u8; 16];
        g[15] = n;
        g
    }

    fn image(id: u8, size: pb::image::Size) -> pb::Image {
        let mut i = pb::Image::new();
        i.set_file_id(vec![0xab, id]);
        i.set_size(size);
        i
    }

    fn synthetic_track() -> pb::Track {
        let mut artist = pb::Artist::new();
        artist.set_gid(gid(2));
        artist.set_name("Some Artist".into());
        let mut album = pb::Album::new();
        album.set_gid(gid(3));
        album.set_name("Some Album".into());
        let mut group = pb::ImageGroup::new();
        group.image = vec![
            image(1, pb::image::Size::SMALL),
            image(2, pb::image::Size::LARGE),
            image(3, pb::image::Size::DEFAULT),
        ];
        album.cover_group = Some(group).into();
        let mut t = pb::Track::new();
        t.set_gid(gid(1));
        t.set_name("Some Track".into());
        t.artist = vec![artist];
        t.album = Some(album).into();
        t.set_duration(201_000);
        t.set_number(4);
        t.set_disc_number(1);
        t.set_explicit(true);
        t
    }

    #[test]
    fn converts_a_track() {
        let t = track_from(&synthetic_track(), "US").unwrap();
        assert_eq!(t.uri, format!("spotify:track:{}", SpotifyId::from_raw(&gid(1)).unwrap().to_base62().unwrap()));
        assert_eq!(t.name, "Some Track");
        assert_eq!(t.artist_names(), "Some Artist");
        assert!(t.album.uri.starts_with("spotify:album:"));
        assert_eq!(t.duration_ms, 201_000);
        assert_eq!((t.track_number, t.disc_number), (4, 1));
        assert!(t.explicit && t.playable);
        // Largest first, sized by Spotify's size names
        let Art::Urls(urls) = &t.album.art else { panic!("no art") };
        assert_eq!(urls.iter().map(|u| u.1).collect::<Vec<_>>(), vec![640, 300, 64]);
        assert_eq!(urls[0].0, "https://i.scdn.co/image/ab02");
        assert_eq!(t.album.art.url_for(40), Some("https://i.scdn.co/image/ab01"));
        // A track's album message without artists leaves them empty
        assert!(t.album.artists.is_empty());
    }

    #[test]
    fn a_tracks_album_carries_the_albums_own_artists() {
        let mut t = synthetic_track();
        let artist = |n: u8, name: &str| {
            let mut a = pb::Artist::new();
            a.set_gid(gid(n));
            a.set_name(name.into());
            a
        };
        // A feature: the track credits two artists, the album only its own
        t.artist.push(artist(9, "Guest"));
        let mut album = t.album.take().unwrap();
        album.artist = vec![artist(2, "Some Artist"), artist(5, "Co-Headliner")];
        t.album = Some(album).into();
        let t = track_from(&t, "US").unwrap();
        assert_eq!(t.artist_names(), "Some Artist, Guest");
        let names: Vec<&str> = t.album.artists.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, vec!["Some Artist", "Co-Headliner"]);
        assert_eq!(t.album.artists[1].uri, gid_uri("artist", &gid(5)).unwrap());
    }

    #[test]
    fn restrictions_decide_playability() {
        let mut t = synthetic_track();
        let mut r = pb::Restriction::new();
        r.set_countries_forbidden("DEUSGB".into());
        t.restriction = vec![r];
        assert!(!track_from(&t, "US").unwrap().playable);
        assert!(track_from(&t, "SE").unwrap().playable);
        // An alternative release without the restriction plays instead
        t.alternative = vec![pb::Track::new()];
        assert!(track_from(&t, "US").unwrap().playable);
        let mut allowed = pb::Restriction::new();
        allowed.set_countries_allowed("SE".into());
        let mut t2 = synthetic_track();
        t2.restriction = vec![allowed];
        assert!(!track_from(&t2, "US").unwrap().playable);
    }

    #[test]
    fn converts_an_album_and_an_artist() {
        let mut a = pb::Album::new();
        a.set_gid(gid(9));
        a.set_name("Record".into());
        a.set_type(pb::album::Type::EP);
        let mut date = pb::Date::new();
        date.set_year(2019);
        a.date = Some(date).into();
        a.set_label("Label".into());
        let mut disc = pb::Disc::new();
        disc.track = vec![synthetic_track(), synthetic_track()];
        a.disc = vec![disc];
        let (album, tracks) = album_from(&a).unwrap();
        assert_eq!(album.kind, AlbumKind::Ep);
        assert_eq!(album.year, Some(2019));
        assert_eq!(album.total_tracks, 2);
        assert_eq!(tracks.len(), 2);
        assert_eq!(album.label.as_deref(), Some("Label"));

        let mut artist = pb::Artist::new();
        artist.set_gid(gid(5));
        artist.set_name("Band".into());
        let mut top_us = pb::TopTracks::new();
        top_us.set_country("US".into());
        top_us.track = vec![synthetic_track()];
        let mut top_any = pb::TopTracks::new();
        top_any.track = vec![synthetic_track(), synthetic_track()];
        artist.top_track = vec![top_any, top_us];
        let mut group = pb::AlbumGroup::new();
        group.album = vec![a.clone()];
        artist.album_group = vec![group];
        let meta = artist_from(&artist, "US").unwrap();
        assert_eq!(meta.top_tracks.len(), 1, "the owner's country first");
        assert_eq!(artist_from(&artist, "SE").unwrap().top_tracks.len(), 2, "else the global list");
        assert_eq!(meta.albums, vec![album.uri.clone()]);
        assert!(meta.singles.is_empty());
    }

    #[test]
    fn local_files() {
        let t = local_track("spotify:local:The+Band:An+Album:Caf%C3%A9+Song:215").unwrap();
        assert_eq!(t.name, "Café Song");
        assert_eq!(t.artist_names(), "The Band");
        assert_eq!(t.album.name, "An Album");
        assert_eq!(t.duration_ms, 215_000);
        assert!(!t.playable);
        assert!(local_track("spotify:track:abc").is_none());
        assert_eq!(url_decode("100%25+sure%"), "100% sure%");
    }
}
