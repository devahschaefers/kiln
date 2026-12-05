//! Writing Web API objects into the store. Every upsert is keyed by URI and
//! marks the item's search document dirty when its searchable text changed.

use crate::api;
use crate::error::Result;
use crate::model::{ArtistRef, Image, PlaylistKind};
use crate::normalize::sort_key;
use crate::time::Millis;
use rusqlite::{params, Connection, OptionalExtension};

pub(crate) const DOC_TRACK: i64 = 0;
pub(crate) const DOC_ALBUM: i64 = 1;
pub(crate) const DOC_ARTIST: i64 = 2;
pub(crate) const DOC_PLAYLIST: i64 = 3;

pub(crate) fn mark_dirty(c: &Connection, kind: i64, id: i64) -> Result<()> {
    c.prepare_cached("INSERT OR IGNORE INTO search_dirty(kind, item_id) VALUES (?1, ?2)")?
        .execute((kind, id))?;
    Ok(())
}

/// Largest first, as `(url, width)`; `None` when there are none
pub(crate) fn images_json(images: &[api::Image]) -> Option<String> {
    let mut v: Vec<Image> = images
        .iter()
        .filter(|i| !i.url.is_empty())
        .map(|i| Image {
            url: i.url.clone(),
            width: i.width.unwrap_or(0),
        })
        .collect();
    if v.is_empty() {
        return None;
    }
    v.sort_by_key(|b| std::cmp::Reverse(b.width));
    serde_json::to_string(&v).ok()
}

pub(crate) fn parse_images(json: Option<String>) -> Vec<Image> {
    json.and_then(|j| serde_json::from_str(&j).ok())
        .unwrap_or_default()
}

fn artist_refs(artists: &[api::SimplifiedArtist]) -> Vec<ArtistRef> {
    artists
        .iter()
        .filter(|a| !a.name.is_empty())
        .map(|a| ArtistRef {
            uri: a.uri.clone().unwrap_or_default(),
            name: a.name.clone(),
        })
        .collect()
}

pub(crate) fn parse_artists(json: &str) -> Vec<ArtistRef> {
    serde_json::from_str(json).unwrap_or_default()
}

fn nonempty(s: &Option<String>) -> Option<&str> {
    s.as_deref().filter(|s| !s.is_empty())
}

/// An artist seen on a track or album. Returns its row id (None without a URI, e.g. local files).
pub(crate) fn upsert_artist_ref(c: &Connection, a: &api::SimplifiedArtist) -> Result<Option<i64>> {
    let Some(uri) = nonempty(&a.uri) else {
        return Ok(None);
    };
    let existing: Option<(i64, String)> = c
        .prepare_cached("SELECT id, name FROM artists WHERE uri = ?1")?
        .query_row([uri], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?;
    Ok(Some(match existing {
        Some((id, name)) => {
            if name != a.name && !a.name.is_empty() {
                c.prepare_cached("UPDATE artists SET name = ?2 WHERE id = ?1")?
                    .execute((id, &a.name))?;
                mark_dirty(c, DOC_ARTIST, id)?;
            }
            id
        }
        None => {
            c.prepare_cached("INSERT INTO artists(uri, name) VALUES (?1, ?2)")?
                .execute((uri, &a.name))?;
            let id = c.last_insert_rowid();
            mark_dirty(c, DOC_ARTIST, id)?;
            id
        }
    }))
}

/// A full artist object (followed artists)
pub(crate) fn upsert_artist(c: &Connection, a: &api::Artist) -> Result<Option<i64>> {
    let simple = api::SimplifiedArtist {
        id: a.id.clone(),
        uri: a.uri.clone(),
        name: a.name.clone(),
    };
    let Some(id) = upsert_artist_ref(c, &simple)? else {
        return Ok(None);
    };
    c.prepare_cached(
        "UPDATE artists SET images = COALESCE(?2, images), genres = ?3, followers = COALESCE(?4, followers) WHERE id = ?1",
    )?
    .execute(params![
        id,
        images_json(&a.images),
        serde_json::to_string(&a.genres)?,
        a.followers.as_ref().and_then(|f| f.total).map(|n| n as i64),
    ])?;
    Ok(Some(id))
}

fn set_credits(
    c: &Connection,
    table: &str,
    owner_col: &str,
    owner: i64,
    artists: &[api::SimplifiedArtist],
) -> Result<()> {
    c.prepare_cached(&format!("DELETE FROM {table} WHERE {owner_col} = ?1"))?
        .execute([owner])?;
    let mut ins = c.prepare_cached(&format!(
        "INSERT OR IGNORE INTO {table}({owner_col}, position, artist_id) VALUES (?1, ?2, ?3)"
    ))?;
    for (pos, a) in artists.iter().enumerate() {
        if let Some(aid) = upsert_artist_ref(c, a)? {
            ins.execute((owner, pos as i64, aid))?;
        }
    }
    Ok(())
}

/// An album seen anywhere (on a track, or a saved album). Returns its row id.
pub(crate) fn upsert_album_ref(c: &Connection, al: &api::SimplifiedAlbum) -> Result<Option<i64>> {
    let Some(uri) = nonempty(&al.uri) else {
        return Ok(None);
    };
    let artists = serde_json::to_string(&artist_refs(&al.artists))?;
    let name_sort = sort_key(&al.name);
    let artist_sort = al
        .artists
        .first()
        .map(|a| sort_key(&a.name))
        .unwrap_or_default();
    let images = images_json(&al.images);
    let existing: Option<(i64, String, String)> = c
        .prepare_cached("SELECT id, name, artists_json FROM albums WHERE uri = ?1")?
        .query_row([uri], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .optional()?;
    let id = match existing {
        Some((id, name, old_artists)) => {
            c.prepare_cached(
                "UPDATE albums SET name = ?2, artists_json = ?3, album_type = COALESCE(?4, album_type),
                    release_date = COALESCE(?5, release_date), total_tracks = COALESCE(?6, total_tracks),
                    images = CASE WHEN ?7 IS NOT NULL AND (images IS NULL
                        OR json_array_length(?7) >= json_array_length(images)) THEN ?7 ELSE images END,
                    name_sort = ?8, artist_sort = ?9
                 WHERE id = ?1",
            )?
            .execute(params![
                id,
                al.name,
                artists,
                al.album_type,
                al.release_date,
                al.total_tracks,
                images,
                name_sort,
                artist_sort
            ])?;
            if old_artists != artists {
                set_credits(c, "album_artists", "album_id", id, &al.artists)?;
            }
            if name != al.name || old_artists != artists {
                mark_dirty(c, DOC_ALBUM, id)?;
            }
            id
        }
        None => {
            c.prepare_cached(
                "INSERT INTO albums(uri, name, artists_json, album_type, release_date, total_tracks, images, name_sort, artist_sort)
                 VALUES (?1, ?2, ?3, ?4, ?5, COALESCE(?6, 0), ?7, ?8, ?9)",
            )?
            .execute(params![
                uri,
                al.name,
                artists,
                al.album_type,
                al.release_date,
                al.total_tracks,
                images,
                name_sort,
                artist_sort
            ])?;
            let id = c.last_insert_rowid();
            set_credits(c, "album_artists", "album_id", id, &al.artists)?;
            mark_dirty(c, DOC_ALBUM, id)?;
            id
        }
    };
    Ok(Some(id))
}

/// A full album (saved albums): the reference fields plus label
pub(crate) fn upsert_album(c: &Connection, al: &api::Album) -> Result<Option<i64>> {
    let Some(id) = upsert_album_ref(c, &al.simplified())? else {
        return Ok(None);
    };
    if let Some(label) = nonempty(&al.label) {
        c.prepare_cached("UPDATE albums SET label = ?2 WHERE id = ?1")?
            .execute((id, label))?;
    }
    Ok(Some(id))
}

/// A track. `album` overrides `t.album` (album track listings leave it out).
/// Returns None for episodes and items without a URI.
pub(crate) fn upsert_track(
    c: &Connection,
    t: &api::Track,
    album: Option<(i64, &str)>,
) -> Result<Option<i64>> {
    if !t.is_music() {
        return Ok(None);
    }
    let uri = t.uri.as_deref().unwrap_or_default();
    let (album_id, album_name) = match album {
        Some((id, name)) => (Some(id), name.to_string()),
        None => match &t.album {
            Some(al) => (upsert_album_ref(c, al)?, al.name.clone()),
            None => (None, String::new()),
        },
    };
    let artists = serde_json::to_string(&artist_refs(&t.artists))?;
    let name_sort = sort_key(&t.name);
    let artist_sort = t
        .artists
        .first()
        .map(|a| sort_key(&a.name))
        .unwrap_or_default();
    let album_sort = sort_key(&album_name);
    let playable = t.is_playable.unwrap_or(true);
    let linked_from = t
        .linked_from
        .as_ref()
        .and_then(|l| l.uri.clone())
        .filter(|u| u != uri);
    let disc = t.disc_number.max(1);
    let existing: Option<(i64, String, String, Option<i64>)> = c
        .prepare_cached("SELECT id, name, artists_json, album_id FROM tracks WHERE uri = ?1")?
        .query_row([uri], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .optional()?;
    let id = match existing {
        Some((id, name, old_artists, old_album)) => {
            c.prepare_cached(
                "UPDATE tracks SET name = ?2, artists_json = ?3, album_id = COALESCE(?4, album_id), duration_ms = ?5,
                    explicit = ?6, track_number = ?7, disc_number = ?8, playable = ?9, is_local = ?10,
                    popularity = COALESCE(?11, popularity), linked_from_uri = COALESCE(?12, linked_from_uri),
                    name_sort = ?13, artist_sort = ?14, album_sort = CASE WHEN ?15 = '' THEN album_sort ELSE ?15 END
                 WHERE id = ?1",
            )?
            .execute(params![
                id,
                t.name,
                artists,
                album_id,
                t.duration_ms as i64,
                t.explicit,
                t.track_number,
                disc,
                playable,
                t.is_local,
                t.popularity,
                linked_from,
                name_sort,
                artist_sort,
                album_sort
            ])?;
            if old_artists != artists {
                set_credits(c, "track_artists", "track_id", id, &t.artists)?;
            }
            if name != t.name
                || old_artists != artists
                || (album_id.is_some() && old_album != album_id)
            {
                mark_dirty(c, DOC_TRACK, id)?;
            }
            id
        }
        None => {
            c.prepare_cached(
                "INSERT INTO tracks(uri, name, artists_json, album_id, duration_ms, explicit, track_number, disc_number,
                    playable, is_local, popularity, linked_from_uri, name_sort, artist_sort, album_sort)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
            )?
            .execute(params![
                uri,
                t.name,
                artists,
                album_id,
                t.duration_ms as i64,
                t.explicit,
                t.track_number,
                disc,
                playable,
                t.is_local,
                t.popularity,
                linked_from,
                name_sort,
                artist_sort,
                album_sort
            ])?;
            let id = c.last_insert_rowid();
            set_credits(c, "track_artists", "track_id", id, &t.artists)?;
            mark_dirty(c, DOC_TRACK, id)?;
            id
        }
    };
    Ok(Some(id))
}

/// Spotify descriptions are HTML-escaped and may hold `<a>` links
pub(crate) fn clean_description(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    for (from, to) in [
        ("&quot;", "\""),
        ("&#x27;", "'"),
        ("&#39;", "'"),
        ("&#x2F;", "/"),
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&nbsp;", " "),
        ("&amp;", "&"),
    ] {
        if out.contains(from) {
            out = out.replace(from, to);
        }
    }
    out.trim().to_string()
}

/// Upsert a playlist's metadata (not its items, not its library position)
pub(crate) fn upsert_playlist(
    c: &Connection,
    p: &api::SimplifiedPlaylist,
    kind: PlaylistKind,
    now: Millis,
) -> Result<i64> {
    let uri = p.uri();
    let owner_name = p
        .owner
        .display_name
        .clone()
        .unwrap_or_else(|| p.owner.id.clone());
    let description = clean_description(p.description.as_deref().unwrap_or_default());
    let images = images_json(&p.images);
    let existing: Option<(i64, String, String)> = c
        .prepare_cached("SELECT id, name, owner_name FROM playlists WHERE uri = ?1")?
        .query_row([&uri], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .optional()?;
    Ok(match existing {
        Some((id, name, old_owner)) => {
            c.prepare_cached(
                "UPDATE playlists SET spotify_id = ?2, name = ?3, description = ?4, owner_id = ?5, owner_name = ?6,
                    collaborative = ?7, public = ?8, images = ?9, total_tracks = ?10, kind = ?11, snapshot_id = ?12
                 WHERE id = ?1",
            )?
            .execute(params![
                id,
                p.id,
                p.name,
                description,
                p.owner.id,
                owner_name,
                p.collaborative,
                p.public,
                images,
                p.total(),
                kind.to_db(),
                p.snapshot_id
            ])?;
            if name != p.name || old_owner != owner_name {
                mark_dirty(c, DOC_PLAYLIST, id)?;
            }
            id
        }
        None => {
            c.prepare_cached(
                "INSERT INTO playlists(uri, spotify_id, name, description, owner_id, owner_name, collaborative, public,
                    images, total_tracks, kind, snapshot_id, first_seen_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            )?
            .execute(params![
                uri,
                p.id,
                p.name,
                description,
                p.owner.id,
                owner_name,
                p.collaborative,
                p.public,
                images,
                p.total(),
                kind.to_db(),
                p.snapshot_id,
                now
            ])?;
            let id = c.last_insert_rowid();
            mark_dirty(c, DOC_PLAYLIST, id)?;
            id
        }
    })
}

/// Who made a playlist. `me` is the owner's user id.
///
/// Spotify's own playlists are split into personalized mixes (made for this
/// listener) and editorial ones. Personalized mixes have ids in the
/// `37i9dQZF1E…` (Daily Mix, On Repeat, Repeat Rewind, artist/genre/decade
/// mixes) and `37i9dQZEVX…` (Discover Weekly, Release Radar) ranges, and
/// well-known names or a "Made for …" description; editorial ones don't.
pub fn classify_playlist(p: &api::SimplifiedPlaylist, me: &str) -> PlaylistKind {
    if !me.is_empty() && p.owner.id == me {
        return PlaylistKind::Own;
    }
    if !p.owner.id.eq_ignore_ascii_case("spotify") {
        return PlaylistKind::Followed;
    }
    let name = p.name.to_lowercase();
    let description = p.description.as_deref().unwrap_or_default().to_lowercase();
    let personalized_id = p.id.starts_with("37i9dQZF1E") || p.id.starts_with("37i9dQZEVX");
    let personalized_name = name.starts_with("daily mix")
        || name.starts_with("your top songs")
        || name.starts_with("your time capsule")
        || name.starts_with("daylist")
        || matches!(
            name.as_str(),
            "discover weekly"
                | "release radar"
                | "on repeat"
                | "repeat rewind"
                | "your discover weekly"
        );
    let personalized_desc =
        description.starts_with("made for ") || description.contains("made for you");
    if personalized_id || personalized_name || personalized_desc {
        PlaylistKind::Personalized
    } else {
        PlaylistKind::Editorial
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pl(id: &str, owner: &str, name: &str, desc: &str) -> api::SimplifiedPlaylist {
        api::SimplifiedPlaylist {
            id: id.into(),
            name: name.into(),
            description: Some(desc.into()),
            owner: api::PublicUser {
                id: owner.into(),
                display_name: None,
                uri: None,
            },
            ..Default::default()
        }
    }

    #[test]
    fn classifies() {
        assert_eq!(
            classify_playlist(&pl("x", "me", "Mine", ""), "me"),
            PlaylistKind::Own
        );
        assert_eq!(
            classify_playlist(&pl("x", "friend", "Theirs", ""), "me"),
            PlaylistKind::Followed
        );
        assert_eq!(
            classify_playlist(&pl("37i9dQZF1E39abc", "spotify", "Daily Mix 1", ""), "me"),
            PlaylistKind::Personalized
        );
        assert_eq!(
            classify_playlist(
                &pl("37i9dQZEVXcabc", "spotify", "Discover Weekly", ""),
                "me"
            ),
            PlaylistKind::Personalized
        );
        assert_eq!(
            classify_playlist(&pl("zzz", "spotify", "Release Radar", ""), "me"),
            PlaylistKind::Personalized
        );
        assert_eq!(
            classify_playlist(
                &pl(
                    "zzz",
                    "spotify",
                    "Chill Mix",
                    "Made for Someone. Mellow songs"
                ),
                "me"
            ),
            PlaylistKind::Personalized
        );
        assert_eq!(
            classify_playlist(
                &pl(
                    "37i9dQZF1DXcBWIGoYBM5M",
                    "spotify",
                    "Today's Top Hits",
                    "The hottest"
                ),
                "me"
            ),
            PlaylistKind::Editorial
        );
    }

    #[test]
    fn cleans_descriptions() {
        assert_eq!(
            clean_description("Songs from <a href=\"spotify:artist:1\">Some One</a> &amp; friends. Don&#x27;t stop"),
            "Songs from Some One & friends. Don't stop"
        );
    }
}
