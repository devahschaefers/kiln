//! Covers for playlists without a picture of their own. Spotify draws those
//! as a 2×2 mosaic of the first four distinct album covers; its image
//! service makes that mosaic from the four image ids
//! (`mosaic.scdn.co/<size>/<id><id><id><id>`).
//!
//! Cheap on purpose: only the first [`HEAD`] items of a playlist are read,
//! only when a cover is asked for (the UI asks for what's on screen), and
//! the answer is kept in memory and on disk for [`TTL`]. Read-only: the
//! playlist service GET and the metadata batch, nothing else.

use super::metadata::Metadata;
use super::playlists::mosaic;
use super::spclient::Spclient;
use crate::model::{Art, Track};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

/// Items read to find four distinct albums
pub const HEAD: usize = 20;
/// How long a cover is trusted
pub const TTL: Duration = Duration::from_secs(24 * 3600);

/// A playlist's cover. `image` is what to show: the playlist's own picture,
/// else Spotify's mosaic of four album covers, else the one cover there is.
/// `tiles` (empty when the playlist has its own picture) are those album
/// covers in order, up to four, for drawing the grid locally instead.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cover {
    pub image: Art,
    pub tiles: Vec<Art>,
}

/// The cover from the playlist's own picture and its first tracks
pub fn cover_from(own: &Art, tracks: &[Track]) -> Cover {
    let mut tiles: Vec<Art> = Vec::new();
    for t in tracks {
        if !t.album.art.is_none() && !tiles.contains(&t.album.art) {
            tiles.push(t.album.art.clone());
        }
        if tiles.len() == 4 {
            break;
        }
    }
    let image = if own.is_none() { mosaic(tracks) } else { own.clone() };
    Cover { image, tiles }
}

#[derive(Serialize, Deserialize)]
struct Entry {
    cover: Cover,
    /// Unix seconds
    at: u64,
}

/// Covers already worked out, in memory and (optionally) in a JSON file
pub struct CoverCache {
    path: Option<PathBuf>,
    map: Mutex<Option<HashMap<String, Entry>>>,
    /// Signed out: nothing is written any more. Held while writing.
    closed: Mutex<bool>,
}

use kiln_core::time::now_secs as now;

impl CoverCache {
    pub fn new(path: Option<PathBuf>) -> CoverCache {
        CoverCache { path, map: Mutex::new(None), closed: Mutex::new(false) }
    }

    /// The app's: `~/Library/Caches/markify/playlist-covers.json`
    pub fn default_path() -> PathBuf {
        crate::session::cache_dir().join("playlist-covers.json")
    }

    fn with<T>(&self, f: impl FnOnce(&mut HashMap<String, Entry>) -> T) -> T {
        let mut guard = self.map.lock().unwrap_or_else(|e| e.into_inner());
        let map = guard.get_or_insert_with(|| {
            self.path
                .as_ref()
                .and_then(|p| std::fs::read(p).ok())
                .and_then(|b| serde_json::from_slice(&b).ok())
                .unwrap_or_default()
        });
        f(map)
    }

    pub fn get(&self, uri: &str) -> Option<Cover> {
        let t = now();
        self.with(|m| m.get(uri).filter(|e| t.saturating_sub(e.at) < TTL.as_secs()).map(|e| e.cover.clone()))
    }

    /// Never write the file again (sign-out deletes it next). A write on its
    /// way finishes first.
    pub fn close(&self) {
        *self.closed.lock().unwrap_or_else(|e| e.into_inner()) = true;
    }

    pub fn put(&self, uri: &str, cover: &Cover) {
        let t = now();
        let bytes = self.with(|m| {
            m.insert(uri.to_string(), Entry { cover: cover.clone(), at: t });
            m.retain(|_, e| t.saturating_sub(e.at) < TTL.as_secs());
            self.path.as_ref().and_then(|_| serde_json::to_vec(&*m).ok())
        });
        if let (Some(path), Some(bytes)) = (&self.path, bytes) {
            let closed = self.closed.lock().unwrap_or_else(|e| e.into_inner());
            if *closed {
                return;
            }
            // A temporary name of its own, so two writers never share a half-written file
            let _ = kiln_core::fs::write_atomic(path, &bytes);
        }
    }
}

/// Work out a cover from the network: one playlist request for the first
/// [`HEAD`] items and at most one metadata batch (cached tracks are free)
pub fn fetch(sp: &Spclient, meta: &Metadata, uri: &str) -> Result<Cover> {
    let head = sp.playlist_head(uri, HEAD)?;
    if !head.playlist.art.is_none() {
        return Ok(Cover { image: head.playlist.art, tiles: Vec::new() });
    }
    let uris: Vec<String> =
        head.items.iter().map(|i| i.uri.clone()).filter(|u| u.starts_with("spotify:track:")).collect();
    let tracks = if uris.is_empty() { Vec::new() } else { meta.tracks(&uris)? };
    Ok(cover_from(&Art::None, &tracks))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::AlbumRef;

    fn t(album_image: &str) -> Track {
        Track {
            uri: format!("spotify:track:{album_image}"),
            name: String::new(),
            artists: vec![],
            album: AlbumRef {
                uri: String::new(),
                name: String::new(),
                art: Art::Urls(vec![(format!("{}{album_image}", super::super::metadata::IMAGE_BASE), 640)]),
                artists: vec![],
            },
            duration_ms: 1,
            explicit: false,
            track_number: 1,
            disc_number: 1,
            playable: true,
        }
    }

    #[test]
    fn mosaic_from_four_distinct_albums() {
        let tracks = vec![t("a1"), t("a1"), t("b2"), t("c3"), t("d4"), t("e5")];
        let c = cover_from(&Art::None, &tracks);
        assert_eq!(c.tiles.len(), 4);
        assert_eq!(c.image.url_for(300), Some("https://mosaic.scdn.co/300/a1b2c3d4"));
    }

    #[test]
    fn fewer_albums_or_its_own_picture() {
        let c = cover_from(&Art::None, &[t("a1"), t("b2")]);
        assert_eq!(c.tiles.len(), 2);
        assert_eq!(c.image, t("a1").album.art, "fewer than four: the first cover, as Spotify does");
        let own = Art::Urls(vec![("https://i.example/own".into(), 300)]);
        assert_eq!(cover_from(&own, &[t("a1")]).image, own);
        assert_eq!(cover_from(&Art::None, &[]), Cover::default());
    }

    #[test]
    fn remembers_on_disk() {
        let dir = std::env::temp_dir().join(format!("markify-covers-{}", std::process::id()));
        let path = dir.join("covers.json");
        let _ = std::fs::remove_dir_all(&dir);
        let c = cover_from(&Art::None, &[t("a1"), t("b2"), t("c3"), t("d4")]);
        CoverCache::new(Some(path.clone())).put("spotify:playlist:x", &c);
        let fresh = CoverCache::new(Some(path));
        assert_eq!(fresh.get("spotify:playlist:x"), Some(c));
        assert_eq!(fresh.get("spotify:playlist:y"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_closed_cache_never_writes_its_file_again() {
        let dir = std::env::temp_dir().join(format!("markify-covers-closed-{}", std::process::id()));
        let path = dir.join("covers.json");
        let _ = std::fs::remove_dir_all(&dir);
        let c = cover_from(&Art::None, &[t("a1"), t("b2"), t("c3"), t("d4")]);
        let cache = CoverCache::new(Some(path.clone()));
        cache.put("spotify:playlist:x", &c);
        cache.close();
        std::fs::remove_file(&path).unwrap();
        // A cover that was being worked out when the owner signed out
        cache.put("spotify:playlist:y", &c);
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn two_writers_leave_a_whole_file() {
        let dir = std::env::temp_dir().join(format!("markify-covers-race-{}", std::process::id()));
        let path = dir.join("covers.json");
        let _ = std::fs::remove_dir_all(&dir);
        let c = cover_from(&Art::None, &[t("a1"), t("b2"), t("c3"), t("d4")]);
        let writers: Vec<_> = (0..2)
            .map(|w| {
                let (path, c) = (path.clone(), c.clone());
                std::thread::spawn(move || {
                    // Two caches on one file, as two app windows would have
                    let cache = CoverCache::new(Some(path));
                    for i in 0..50 {
                        cache.put(&format!("spotify:playlist:{w}-{i}"), &c);
                    }
                })
            })
            .collect();
        for w in writers {
            w.join().unwrap();
        }
        let fresh = CoverCache::new(Some(path));
        assert!(fresh.get("spotify:playlist:0-49").is_some() || fresh.get("spotify:playlist:1-49").is_some());
        let left: Vec<_> = std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).collect();
        assert_eq!(left.len(), 1, "no temp files left: {left:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
