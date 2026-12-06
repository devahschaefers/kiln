//! Read queries for the UI: Home, Liked Songs, album / playlist / artist
//! pages, the sidebar lists. All of them are cheap enough to run on demand
//! (see the benchmark test for numbers on a 20k-track library).

use crate::db;
use crate::error::Result;
use crate::model::*;
use crate::store::{parse_artists, parse_images};
use crate::time::{release_year, Millis};
use crate::Library;
use rusqlite::{Connection, OptionalExtension, Row};
use std::collections::HashSet;

pub(crate) const TRACK_SELECT: &str =
    "SELECT t.id, t.uri, t.name, t.artists_json, t.duration_ms, t.explicit,
    t.track_number, t.disc_number, t.playable, t.is_local, t.liked_at, al.uri, al.name, al.images,
    al.artists_json
    FROM tracks t LEFT JOIN albums al ON al.id = t.album_id";

pub(crate) fn track_row(r: &Row) -> rusqlite::Result<TrackRow> {
    let album_uri: Option<String> = r.get(11)?;
    Ok(TrackRow {
        uri: r.get(1)?,
        name: r.get(2)?,
        artists: parse_artists(&r.get::<_, String>(3)?),
        duration_ms: r.get::<_, i64>(4)? as u64,
        explicit: r.get(5)?,
        track_number: r.get(6)?,
        disc_number: r.get(7)?,
        playable: r.get(8)?,
        is_local: r.get(9)?,
        liked_at: r.get(10)?,
        album: match album_uri {
            Some(uri) => Some(AlbumRef {
                uri,
                name: r.get(12)?,
                images: parse_images(r.get(13)?),
                artists: parse_artists(&r.get::<_, Option<String>>(14)?.unwrap_or_default()),
            }),
            None => None,
        },
        position: None,
        added_at: None,
        added_by: None,
    })
}

pub(crate) const ALBUM_SELECT: &str =
    "SELECT a.id, a.uri, a.name, a.artists_json, a.images, a.album_type,
    a.release_date, a.total_tracks, a.label, a.saved_at FROM albums a";

pub(crate) fn album_row(r: &Row) -> rusqlite::Result<AlbumSummary> {
    let release_date: Option<String> = r.get(6)?;
    Ok(AlbumSummary {
        uri: r.get(1)?,
        name: r.get(2)?,
        artists: parse_artists(&r.get::<_, String>(3)?),
        images: parse_images(r.get(4)?),
        album_type: r.get(5)?,
        year: release_date.as_deref().and_then(release_year),
        release_date,
        total_tracks: r.get(7)?,
        label: r.get(8)?,
        saved_at: r.get(9)?,
    })
}

pub(crate) const ARTIST_SELECT: &str =
    "SELECT ar.id, ar.uri, ar.name, ar.images, ar.genres, ar.followers,
    ar.followed_rank IS NOT NULL FROM artists ar";

pub(crate) fn artist_row(r: &Row) -> rusqlite::Result<ArtistSummary> {
    let genres: Option<String> = r.get(4)?;
    Ok(ArtistSummary {
        uri: r.get(1)?,
        name: r.get(2)?,
        images: parse_images(r.get(3)?),
        genres: genres
            .and_then(|g| serde_json::from_str(&g).ok())
            .unwrap_or_default(),
        followers: r.get::<_, Option<i64>>(5)?.map(|n| n as u64),
        followed: r.get(6)?,
    })
}

pub(crate) const PLAYLIST_SELECT: &str = "SELECT p.id, p.uri, p.name, p.description, p.owner_id, p.owner_name,
    p.images, p.total_tracks, p.kind, p.collaborative, (p.library_rank IS NOT NULL), p.snapshot_id, p.modified_at,
    p.folders,
    CASE WHEN p.images IS NULL OR p.images IN ('', '[]', 'null') THEN (
        SELECT json_group_array(json(images)) FROM (
            SELECT al.images FROM playlist_items pi
            JOIN tracks t ON t.id = pi.track_id
            JOIN albums al ON al.id = t.album_id
            WHERE pi.playlist_id = p.id AND al.images IS NOT NULL AND al.images NOT IN ('', '[]', 'null')
            GROUP BY al.id ORDER BY MIN(pi.position) LIMIT 4)
    ) END
    FROM playlists p";

pub(crate) fn playlist_row(r: &Row) -> rusqlite::Result<PlaylistSummary> {
    let kind = PlaylistKind::from_db(r.get(8)?);
    Ok(PlaylistSummary {
        uri: r.get(1)?,
        name: r.get(2)?,
        description: r.get(3)?,
        owner_id: r.get(4)?,
        owner_name: r.get(5)?,
        images: parse_images(r.get(6)?),
        cover_albums: r
            .get::<_, Option<String>>(14)?
            .and_then(|j| serde_json::from_str::<Vec<serde_json::Value>>(&j).ok())
            .unwrap_or_default()
            .into_iter()
            .map(|v| parse_images(Some(v.to_string())))
            .filter(|i| !i.is_empty())
            .collect(),
        total_tracks: r.get(7)?,
        kind,
        owned: kind == PlaylistKind::Own,
        collaborative: r.get(9)?,
        in_library: r.get(10)?,
        snapshot_id: r.get(11)?,
        modified_at: r.get(12)?,
        folders: r
            .get::<_, Option<String>>(13)?
            .and_then(|j| serde_json::from_str(&j).ok())
            .unwrap_or_default(),
    })
}

fn collect<T>(
    c: &Connection,
    sql: &str,
    params: impl rusqlite::Params,
    f: impl FnMut(&Row) -> rusqlite::Result<T>,
) -> Result<Vec<T>> {
    let mut stmt = c.prepare_cached(sql)?;
    let rows = stmt.query_map(params, f)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

pub(crate) fn track_by_id(c: &Connection, id: i64) -> Result<Option<TrackRow>> {
    Ok(
        c.prepare_cached(&format!("{TRACK_SELECT} WHERE t.id = ?1"))?
            .query_row([id], track_row)
            .optional()?,
    )
}

pub(crate) fn album_by_id(c: &Connection, id: i64) -> Result<Option<AlbumSummary>> {
    Ok(
        c.prepare_cached(&format!("{ALBUM_SELECT} WHERE a.id = ?1"))?
            .query_row([id], album_row)
            .optional()?,
    )
}

pub(crate) fn artist_by_id(c: &Connection, id: i64) -> Result<Option<ArtistSummary>> {
    Ok(
        c.prepare_cached(&format!("{ARTIST_SELECT} WHERE ar.id = ?1"))?
            .query_row([id], artist_row)
            .optional()?,
    )
}

pub(crate) fn playlist_by_id(c: &Connection, id: i64) -> Result<Option<PlaylistSummary>> {
    Ok(
        c.prepare_cached(&format!("{PLAYLIST_SELECT} WHERE p.id = ?1"))?
            .query_row([id], playlist_row)
            .optional()?,
    )
}

/// Spotify's context URI for Liked Songs is per user (`spotify:user:<id>:collection`)
pub(crate) fn normalize_context(uri: &str) -> String {
    if uri.starts_with("spotify:user:") && uri.ends_with(":collection")
        || uri == "spotify:collection"
    {
        LIKED_SONGS.to_string()
    } else {
        uri.to_string()
    }
}

/// A play from the owner's history
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Play {
    pub track: TrackRow,
    pub played_at: Millis,
    pub context_uri: Option<String>,
}

/// Counts, for a status line or a sanity check
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LibraryStats {
    pub tracks: u32,
    pub liked: u32,
    pub albums: u32,
    pub saved_albums: u32,
    pub artists: u32,
    pub followed_artists: u32,
    pub playlists: u32,
    pub plays: u32,
    pub last_sync_at: Option<Millis>,
}

impl Library {
    fn c(&self) -> &Connection {
        &self.conn
    }

    // ---- Liked Songs ----------------------------------------------------

    /// How many Liked Songs there are
    pub fn liked_count(&self) -> Result<u32> {
        Ok(self.c().query_row(
            "SELECT COUNT(*) FROM tracks WHERE liked_at IS NOT NULL",
            [],
            |r| r.get(0),
        )?)
    }

    /// A page of Liked Songs. Ties break by artist, album and track order, so
    /// pages are stable; descending is the exact reverse of ascending (which
    /// lets every order read straight off an index).
    pub fn liked_songs(
        &self,
        sort: LikedSort,
        dir: SortDir,
        offset: u32,
        limit: u32,
    ) -> Result<Vec<TrackRow>> {
        let d = match dir {
            SortDir::Asc => "ASC",
            SortDir::Desc => "DESC",
        };
        let order = match (sort, dir) {
            (LikedSort::DateAdded, SortDir::Desc) => {
                "t.liked_at DESC, t.liked_rank ASC".to_string()
            }
            (LikedSort::DateAdded, SortDir::Asc) => "t.liked_at ASC, t.liked_rank DESC".to_string(),
            (LikedSort::Title, _) => format!("t.name_sort {d}, t.artist_sort {d}, t.id {d}"),
            (LikedSort::Artist, _) => {
                format!("t.artist_sort {d}, t.album_sort {d}, t.disc_number {d}, t.track_number {d}, t.id {d}")
            }
            (LikedSort::Album, _) => {
                format!("t.album_sort {d}, t.disc_number {d}, t.track_number {d}, t.id {d}")
            }
        };
        collect(
            self.c(),
            &format!(
                "{TRACK_SELECT} WHERE t.liked_at IS NOT NULL ORDER BY {order} LIMIT ?1 OFFSET ?2"
            ),
            (limit, offset),
            track_row,
        )
    }

    /// Which of these track URIs are in Liked Songs (also matching relinked originals)
    pub fn liked_uris(&self, uris: &[&str]) -> Result<HashSet<String>> {
        let mut stmt = self.c().prepare_cached(
            "SELECT 1 FROM tracks WHERE (uri = ?1 OR linked_from_uri = ?1) AND liked_at IS NOT NULL LIMIT 1",
        )?;
        let mut out = HashSet::new();
        for uri in uris {
            if stmt.exists([uri])? {
                out.insert(uri.to_string());
            }
        }
        Ok(out)
    }

    // ---- Pages ----------------------------------------------------------

    pub fn track(&self, uri: &str) -> Result<Option<TrackRow>> {
        Ok(self
            .c()
            .prepare_cached(&format!("{TRACK_SELECT} WHERE t.uri = ?1"))?
            .query_row([uri], track_row)
            .optional()?)
    }

    /// An album with the tracks the library has for it, in disc and track order
    pub fn album(&self, uri: &str) -> Result<Option<AlbumPage>> {
        let found: Option<(i64, bool)> = self
            .c()
            .prepare_cached("SELECT id, tracks_complete FROM albums WHERE uri = ?1")?
            .query_row([uri], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        let Some((id, complete)) = found else {
            return Ok(None);
        };
        let Some(album) = album_by_id(self.c(), id)? else {
            return Ok(None);
        };
        let tracks = collect(
            self.c(),
            &format!("{TRACK_SELECT} WHERE t.album_id = ?1 ORDER BY t.disc_number, t.track_number, t.name_sort"),
            [id],
            track_row,
        )?;
        Ok(Some(AlbumPage {
            album,
            tracks,
            complete,
        }))
    }

    pub fn playlist(&self, uri: &str) -> Result<Option<PlaylistSummary>> {
        if uri == LIKED_SONGS {
            return Ok(Some(self.liked_songs_summary()?));
        }
        Ok(self
            .c()
            .prepare_cached(&format!("{PLAYLIST_SELECT} WHERE p.uri = ?1"))?
            .query_row([uri], playlist_row)
            .optional()?)
    }

    /// A page of a playlist's tracks, in playlist order ([`LIKED_SONGS`] gives Liked Songs, newest first)
    pub fn playlist_tracks(&self, uri: &str, offset: u32, limit: u32) -> Result<Vec<TrackRow>> {
        if uri == LIKED_SONGS {
            return self.liked_songs(LikedSort::DateAdded, SortDir::Desc, offset, limit);
        }
        let sql = "SELECT t.id, t.uri, t.name, t.artists_json, t.duration_ms, t.explicit, t.track_number, t.disc_number,
                t.playable, t.is_local, t.liked_at, al.uri, al.name, al.images, al.artists_json, pi.position, pi.added_at, pi.added_by
             FROM playlists p
             JOIN playlist_items pi ON pi.playlist_id = p.id
             JOIN tracks t ON t.id = pi.track_id
             LEFT JOIN albums al ON al.id = t.album_id
             WHERE p.uri = ?1 ORDER BY pi.position LIMIT ?2 OFFSET ?3".to_string();
        collect(self.c(), &sql, (uri, limit, offset), |r| {
            let mut t = track_row(r)?;
            t.position = Some(r.get(15)?);
            t.added_at = r.get(16)?;
            t.added_by = r.get(17)?;
            Ok(t)
        })
    }

    /// A playlist with its first `limit` tracks
    pub fn playlist_page(&self, uri: &str, limit: u32) -> Result<Option<PlaylistPage>> {
        let Some(playlist) = self.playlist(uri)? else {
            return Ok(None);
        };
        let complete = if uri == LIKED_SONGS {
            true
        } else {
            self.c().query_row(
                // Fetched at the current revision, and the last fetch didn't fail
                "SELECT items_snapshot_id IS NOT NULL AND items_snapshot_id = snapshot_id AND items_error IS NULL
                 FROM playlists WHERE uri = ?1",
                [uri],
                |r| r.get(0),
            )?
        };
        let tracks = self.playlist_tracks(uri, 0, limit)?;
        Ok(Some(PlaylistPage {
            playlist,
            tracks,
            complete,
        }))
    }

    /// An artist as the library knows them: their tracks, their albums, and albums they appear on
    pub fn artist(&self, uri: &str) -> Result<Option<ArtistPage>> {
        let found: Option<i64> = self
            .c()
            .prepare_cached("SELECT id FROM artists WHERE uri = ?1")?
            .query_row([uri], |r| r.get(0))
            .optional()?;
        let Some(id) = found else { return Ok(None) };
        let Some(artist) = artist_by_id(self.c(), id)? else {
            return Ok(None);
        };
        let tracks = collect(
            self.c(),
            &format!(
                "{TRACK_SELECT} JOIN track_artists ta ON ta.track_id = t.id
                 WHERE ta.artist_id = ?1
                 ORDER BY t.liked_at IS NULL, t.liked_at DESC,
                    (SELECT COUNT(*) FROM plays p WHERE p.track_id = t.id) DESC,
                    t.album_sort, t.disc_number, t.track_number
                 LIMIT 1000"
            ),
            [id],
            track_row,
        )?;
        let albums = collect(
            self.c(),
            &format!(
                "{ALBUM_SELECT} JOIN album_artists aa ON aa.album_id = a.id WHERE aa.artist_id = ?1
                 ORDER BY a.saved_at IS NULL, a.release_date DESC, a.name_sort"
            ),
            [id],
            album_row,
        )?;
        let appears_on = collect(
            self.c(),
            &format!(
                "{ALBUM_SELECT} WHERE a.id IN (
                    SELECT t.album_id FROM track_artists ta JOIN tracks t ON t.id = ta.track_id
                    WHERE ta.artist_id = ?1 AND t.album_id IS NOT NULL)
                 AND NOT EXISTS (SELECT 1 FROM album_artists aa WHERE aa.album_id = a.id AND aa.artist_id = ?1)
                 ORDER BY a.release_date DESC, a.name_sort"
            ),
            [id],
            album_row,
        )?;
        Ok(Some(ArtistPage {
            artist,
            tracks,
            albums,
            appears_on,
        }))
    }

    // ---- Sidebar / library lists ---------------------------------------

    /// Playlists in the owner's library, in their own order (as `/me/playlists` returns them)
    pub fn library_playlists(&self) -> Result<Vec<PlaylistSummary>> {
        collect(
            self.c(),
            &format!("{PLAYLIST_SELECT} WHERE p.library_rank IS NOT NULL ORDER BY p.library_rank"),
            [],
            playlist_row,
        )
    }

    pub fn saved_albums(
        &self,
        sort: AlbumSort,
        offset: u32,
        limit: u32,
    ) -> Result<Vec<AlbumSummary>> {
        let order = match sort {
            AlbumSort::DateAdded => "a.saved_at DESC, a.saved_rank",
            AlbumSort::Name => "a.name_sort, a.artist_sort",
            AlbumSort::Artist => "a.artist_sort, a.release_date, a.name_sort",
            AlbumSort::ReleaseDate => "a.release_date DESC, a.name_sort",
        };
        collect(
            self.c(),
            &format!(
                "{ALBUM_SELECT} WHERE a.saved_at IS NOT NULL ORDER BY {order} LIMIT ?1 OFFSET ?2"
            ),
            (limit, offset),
            album_row,
        )
    }

    /// Followed artists, alphabetically
    pub fn followed_artists(&self) -> Result<Vec<ArtistSummary>> {
        collect(
            self.c(),
            &format!("{ARTIST_SELECT} WHERE ar.followed_rank IS NOT NULL ORDER BY ar.name COLLATE NOCASE"),
            [],
            artist_row,
        )
    }

    /// The owner's listening history, newest first
    pub fn recently_played(&self, limit: u32) -> Result<Vec<Play>> {
        let sql = "SELECT t.id, t.uri, t.name, t.artists_json, t.duration_ms, t.explicit, t.track_number, t.disc_number,
                t.playable, t.is_local, t.liked_at, al.uri, al.name, al.images, al.artists_json, p.played_at, p.context_uri
             FROM plays p JOIN tracks t ON t.id = p.track_id LEFT JOIN albums al ON al.id = t.album_id
             ORDER BY p.played_at DESC LIMIT ?1".to_string();
        collect(self.c(), &sql, [limit], |r| {
            Ok(Play {
                track: track_row(r)?,
                played_at: r.get(15)?,
                context_uri: r.get(16)?,
            })
        })
    }

    // ---- Home -----------------------------------------------------------

    /// Every Home section at once
    pub fn home(&self, per_section: u32) -> Result<Home> {
        Ok(Home {
            jump_back_in: self.jump_back_in(per_section)?,
            recently_added: self.recently_added(per_section)?,
            your_playlists: self.your_playlists(per_section)?,
            made_for_you: self.made_for_you(per_section)?,
        })
    }

    fn liked_songs_summary(&self) -> Result<PlaylistSummary> {
        let owner_id = db::get_meta(self.c(), "owner_id")?.unwrap_or_default();
        let owner_name = db::get_meta(self.c(), "owner_name")?.unwrap_or_else(|| owner_id.clone());
        let modified_at: Option<Millis> = self.c().query_row(
            "SELECT MAX(liked_at) FROM tracks WHERE liked_at IS NOT NULL",
            [],
            |r| r.get(0),
        )?;
        Ok(PlaylistSummary {
            uri: LIKED_SONGS.to_string(),
            name: "Liked Songs".to_string(),
            description: String::new(),
            owner_id,
            owner_name,
            images: Vec::new(),
            cover_albums: Vec::new(),
            total_tracks: self.liked_count()?,
            kind: PlaylistKind::LikedSongs,
            owned: true,
            collaborative: false,
            in_library: true,
            snapshot_id: String::new(),
            folders: Vec::new(),
            modified_at,
        })
    }

    fn resolve_context(&self, uri: &str) -> Result<Option<HomeItem>> {
        if uri == LIKED_SONGS {
            return Ok(Some(HomeItem::LikedSongs {
                count: self.liked_count()?,
            }));
        }
        let c = self.c();
        Ok(match uri.split(':').nth(1) {
            Some("album") => c
                .prepare_cached(&format!("{ALBUM_SELECT} WHERE a.uri = ?1"))?
                .query_row([uri], album_row)
                .optional()?
                .map(HomeItem::Album),
            Some("playlist") => c
                .prepare_cached(&format!("{PLAYLIST_SELECT} WHERE p.uri = ?1"))?
                .query_row([uri], playlist_row)
                .optional()?
                // Home never shows editorial playlists, even ones the owner played
                .filter(|p| p.kind != PlaylistKind::Editorial)
                .map(HomeItem::Playlist),
            Some("artist") => c
                .prepare_cached(&format!("{ARTIST_SELECT} WHERE ar.uri = ?1"))?
                .query_row([uri], artist_row)
                .optional()?
                .map(HomeItem::Artist),
            _ => None,
        })
    }

    /// What the owner played lately, grouped by what they played it from
    /// (album, playlist, artist, Liked Songs), newest first. Plays without a
    /// known context count toward the track's album. An album whose artists
    /// no source has named yet gets those of the song played from it, so its
    /// card isn't left without a subtitle.
    pub fn jump_back_in(&self, limit: u32) -> Result<Vec<HomeEntry>> {
        let rows = collect(
            self.c(),
            "SELECT p.played_at, p.context_uri, al.uri, t.artists_json FROM plays p
             JOIN tracks t ON t.id = p.track_id LEFT JOIN albums al ON al.id = t.album_id
             ORDER BY p.played_at DESC LIMIT 2000",
            [],
            |r| {
                Ok((
                    r.get::<_, Millis>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, String>(3)?,
                ))
            },
        )?;
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for (at, context, album, track_artists) in rows {
            if out.len() >= limit as usize {
                break;
            }
            let mut item = None;
            if let Some(ctx) = context.as_deref().map(normalize_context) {
                if seen.contains(&ctx) {
                    continue;
                }
                item = self.resolve_context(&ctx)?;
                seen.insert(ctx);
            }
            if item.is_none() {
                if let Some(album) = album {
                    if !seen.insert(album.clone()) {
                        continue;
                    }
                    item = self.resolve_context(&album)?;
                }
            }
            if let Some(mut item) = item {
                if let HomeItem::Album(a) = &mut item {
                    if a.artists.is_empty() {
                        a.artists = parse_artists(&track_artists);
                    }
                }
                out.push(HomeEntry { item, at: Some(at) });
            }
        }
        Ok(out)
    }

    /// Newly saved albums, and playlists and artists that appeared in the
    /// library since the first sync, newest first. Spotify doesn't say when
    /// a playlist or artist was added, so those use when sync first saw them;
    /// everything from the very first sync counts as old.
    pub fn recently_added(&self, limit: u32) -> Result<Vec<HomeEntry>> {
        let c = self.c();
        let mut out: Vec<HomeEntry> = collect(
            c,
            &format!("{ALBUM_SELECT} WHERE a.saved_at IS NOT NULL ORDER BY a.saved_at DESC, a.saved_rank LIMIT ?1"),
            [limit],
            album_row,
        )?
        .into_iter()
        .map(|a| HomeEntry { at: a.saved_at, item: HomeItem::Album(a) })
        .collect();
        let pl_base: Millis = db::get_meta(c, "baseline.playlists")?
            .and_then(|v| v.parse().ok())
            .unwrap_or(Millis::MAX);
        let playlists = collect(
            c,
            "SELECT id, first_seen_at FROM playlists
             WHERE library_rank IS NOT NULL AND kind IN (0, 1) AND first_seen_at > ?1
             ORDER BY first_seen_at DESC LIMIT ?2",
            (pl_base, limit),
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Millis>(1)?)),
        )?;
        for (id, at) in playlists {
            if let Some(p) = playlist_by_id(c, id)? {
                out.push(HomeEntry {
                    item: HomeItem::Playlist(p),
                    at: Some(at),
                });
            }
        }
        let ar_base: Millis = db::get_meta(c, "baseline.artists")?
            .and_then(|v| v.parse().ok())
            .unwrap_or(Millis::MAX);
        let artists = collect(
            c,
            "SELECT id, followed_seen_at FROM artists
             WHERE followed_rank IS NOT NULL AND followed_seen_at > ?1
             ORDER BY followed_seen_at DESC LIMIT ?2",
            (ar_base, limit),
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Millis>(1)?)),
        )?;
        for (id, at) in artists {
            if let Some(a) = artist_by_id(c, id)? {
                out.push(HomeEntry {
                    item: HomeItem::Artist(a),
                    at: Some(at),
                });
            }
        }
        out.sort_by_key(|b| std::cmp::Reverse(b.at));
        out.truncate(limit as usize);
        Ok(out)
    }

    /// The owner's own and followed playlists (not Spotify's), most recently changed first
    pub fn your_playlists(&self, limit: u32) -> Result<Vec<PlaylistSummary>> {
        collect(
            self.c(),
            &format!(
                "{PLAYLIST_SELECT} WHERE p.library_rank IS NOT NULL AND p.kind IN (0, 1)
                 ORDER BY p.modified_at IS NULL, p.modified_at DESC, p.library_rank LIMIT ?1"
            ),
            [limit],
            playlist_row,
        )
    }

    /// Personalized mixes (Daily Mixes, Discover Weekly, …), freshest first
    pub fn made_for_you(&self, limit: u32) -> Result<Vec<PlaylistSummary>> {
        collect(
            self.c(),
            &format!(
                "{PLAYLIST_SELECT} WHERE p.kind = 2 AND (p.library_rank IS NOT NULL OR p.mfy_gen IS NOT NULL)
                 ORDER BY p.modified_at IS NULL, p.modified_at DESC, p.name LIMIT ?1"
            ),
            [limit],
            playlist_row,
        )
    }

    // ---- Misc -----------------------------------------------------------

    pub fn stats(&self) -> Result<LibraryStats> {
        let c = self.c();
        let n = |sql: &str| -> Result<u32> { Ok(c.query_row(sql, [], |r| r.get(0))?) };
        Ok(LibraryStats {
            tracks: n("SELECT COUNT(*) FROM tracks")?,
            liked: n("SELECT COUNT(*) FROM tracks WHERE liked_at IS NOT NULL")?,
            albums: n("SELECT COUNT(*) FROM albums")?,
            saved_albums: n("SELECT COUNT(*) FROM albums WHERE saved_at IS NOT NULL")?,
            artists: n("SELECT COUNT(*) FROM artists")?,
            followed_artists: n("SELECT COUNT(*) FROM artists WHERE followed_rank IS NOT NULL")?,
            playlists: n("SELECT COUNT(*) FROM playlists WHERE library_rank IS NOT NULL")?,
            plays: n("SELECT COUNT(*) FROM plays")?,
            last_sync_at: db::get_meta(c, "last_sync_at")?.and_then(|v| v.parse().ok()),
        })
    }
}
