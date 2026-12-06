//! Writing library objects into the store. Every upsert is keyed by URI and
//! marks the item's search document dirty when its searchable text changed.
//! Fields a source left empty (`None`, empty lists) keep what's stored, so a
//! sparse reference (a track's album, a playlist item's artist) never erases
//! what a fuller object filled in.

use crate::error::Result;
use crate::ingest::{Album, AlbumRef, Artist, Playlist, Track};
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

/// Largest first; `None` when there are none
pub(crate) fn images_json(images: &[Image]) -> Option<String> {
    let mut v: Vec<&Image> = images.iter().filter(|i| !i.url.is_empty()).collect();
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

fn named(artists: &[ArtistRef]) -> Vec<ArtistRef> {
    artists
        .iter()
        .filter(|a| !a.name.is_empty())
        .cloned()
        .collect()
}

pub(crate) fn parse_artists(json: &str) -> Vec<ArtistRef> {
    serde_json::from_str(json).unwrap_or_default()
}

fn nonempty(s: &Option<String>) -> Option<&str> {
    s.as_deref().filter(|s| !s.is_empty())
}

/// Images replace stored ones only with a set at least as large (a
/// reference's single thumbnail never replaces an album's full set)
const IMAGES_UPDATE: &str = "CASE WHEN ?I IS NOT NULL AND (images IS NULL
    OR json_array_length(?I) >= json_array_length(images)) THEN ?I ELSE images END";

/// An artist seen on a track or album. Returns its row id (None without a URI, e.g. local files).
pub(crate) fn upsert_artist_ref(c: &Connection, a: &ArtistRef) -> Result<Option<i64>> {
    if a.uri.is_empty() {
        return Ok(None);
    }
    let existing: Option<(i64, String)> = c
        .prepare_cached("SELECT id, name FROM artists WHERE uri = ?1")?
        .query_row([&a.uri], |r| Ok((r.get(0)?, r.get(1)?)))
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
                .execute((&a.uri, &a.name))?;
            let id = c.last_insert_rowid();
            mark_dirty(c, DOC_ARTIST, id)?;
            id
        }
    }))
}

/// A full artist object
pub(crate) fn upsert_artist(c: &Connection, a: &Artist) -> Result<Option<i64>> {
    let Some(id) = upsert_artist_ref(
        c,
        &ArtistRef {
            uri: a.uri.clone(),
            name: a.name.clone(),
        },
    )?
    else {
        return Ok(None);
    };
    c.prepare_cached(&format!(
        "UPDATE artists SET images = {}, genres = CASE WHEN ?3 = '[]' THEN COALESCE(genres, ?3) ELSE ?3 END,
            followers = COALESCE(?4, followers) WHERE id = ?1",
        IMAGES_UPDATE.replace("?I", "?2")
    ))?
    .execute(params![
        id,
        images_json(&a.images),
        serde_json::to_string(&a.genres)?,
        a.followers.map(|n| n as i64),
    ])?;
    Ok(Some(id))
}

fn set_credits(
    c: &Connection,
    table: &str,
    owner_col: &str,
    owner: i64,
    artists: &[ArtistRef],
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

/// How much an album write knows about the album's artists
#[derive(Clone, Copy, PartialEq, Eq)]
enum Credits {
    /// A full album object: its artists are the authority
    Full,
    /// A track's reference to its album: its artists only fill in a row that has none
    Reference,
}

/// An album as a track refers to it. Returns its row id. The reference's
/// artists fill a row that has none (a row first made from a track before
/// references carried artists), and never replace credits already stored.
pub(crate) fn upsert_album_ref(c: &Connection, al: &AlbumRef) -> Result<Option<i64>> {
    write_album(c, al, Credits::Reference)
}

fn write_album(c: &Connection, al: &AlbumRef, credits: Credits) -> Result<Option<i64>> {
    if al.uri.is_empty() {
        return Ok(None);
    }
    let artists = named(&al.artists);
    let name_sort = sort_key(&al.name);
    let images = images_json(&al.images);
    let existing: Option<(i64, String, String)> = c
        .prepare_cached("SELECT id, name, artists_json FROM albums WHERE uri = ?1")?
        .query_row([&al.uri], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .optional()?;
    // No artists in a sparse reference: keep the stored credits. A
    // reference's artists only go where there are none yet.
    let writes_credits = !artists.is_empty()
        && match (&existing, credits) {
            (None, _) | (Some(_), Credits::Full) => true,
            (Some((_, _, old)), Credits::Reference) => parse_artists(old).is_empty(),
        };
    let artists_json = writes_credits
        .then(|| serde_json::to_string(&artists))
        .transpose()?;
    let artist_sort = artists
        .first()
        .filter(|_| writes_credits)
        .map(|a| sort_key(&a.name));
    let id = match existing {
        Some((id, name, old_artists)) => {
            c.prepare_cached(&format!(
                "UPDATE albums SET name = CASE WHEN ?2 = '' THEN name ELSE ?2 END,
                    artists_json = COALESCE(?3, artists_json), album_type = COALESCE(?4, album_type),
                    release_date = COALESCE(?5, release_date), total_tracks = COALESCE(?6, total_tracks),
                    images = {},
                    name_sort = CASE WHEN ?2 = '' THEN name_sort ELSE ?8 END, artist_sort = COALESCE(?9, artist_sort)
                 WHERE id = ?1",
                IMAGES_UPDATE.replace("?I", "?7")
            ))?
            .execute(params![
                id,
                al.name,
                artists_json,
                al.album_type,
                al.release_date,
                al.total_tracks,
                images,
                name_sort,
                artist_sort
            ])?;
            let credits_changed = artists_json.as_ref().is_some_and(|j| *j != old_artists);
            if credits_changed {
                set_credits(c, "album_artists", "album_id", id, &artists)?;
            }
            if (name != al.name && !al.name.is_empty()) || credits_changed {
                mark_dirty(c, DOC_ALBUM, id)?;
            }
            id
        }
        None => {
            c.prepare_cached(
                "INSERT INTO albums(uri, name, artists_json, album_type, release_date, total_tracks, images, name_sort, artist_sort)
                 VALUES (?1, ?2, COALESCE(?3, '[]'), ?4, ?5, COALESCE(?6, 0), ?7, ?8, COALESCE(?9, ''))",
            )?
            .execute(params![
                al.uri,
                al.name,
                artists_json,
                al.album_type,
                al.release_date,
                al.total_tracks,
                images,
                name_sort,
                artist_sort
            ])?;
            let id = c.last_insert_rowid();
            set_credits(c, "album_artists", "album_id", id, &artists)?;
            mark_dirty(c, DOC_ALBUM, id)?;
            id
        }
    };
    Ok(Some(id))
}

/// Fill in the artists of an album row that has none (a backfill for rows
/// made from a track reference that didn't carry them). Returns whether it
/// wrote anything; credits already stored are left alone.
pub(crate) fn fill_album_artists(c: &Connection, id: i64, artists: &[ArtistRef]) -> Result<bool> {
    let artists = named(artists);
    let Some(first) = artists.first() else {
        return Ok(false);
    };
    let n = c
        .prepare_cached(
            "UPDATE albums SET artists_json = ?2, artist_sort = ?3 WHERE id = ?1 AND artists_json = '[]'",
        )?
        .execute(params![id, serde_json::to_string(&artists)?, sort_key(&first.name)])?;
    if n == 0 {
        return Ok(false);
    }
    set_credits(c, "album_artists", "album_id", id, &artists)?;
    mark_dirty(c, DOC_ALBUM, id)?;
    Ok(true)
}

/// A full album: the reference fields plus label, and any tracks it carries.
/// Its artists replace stored ones. Marks it complete when every track is there.
pub(crate) fn upsert_album(c: &Connection, al: &Album) -> Result<Option<i64>> {
    let Some(id) = write_album(c, &al.as_ref(), Credits::Full)? else {
        return Ok(None);
    };
    if let Some(label) = nonempty(&al.label) {
        c.prepare_cached("UPDATE albums SET label = ?2 WHERE id = ?1")?
            .execute((id, label))?;
    }
    if !al.tracks.is_empty() {
        for t in &al.tracks {
            upsert_track(c, t, Some((id, &al.name)))?;
        }
        let complete = al.tracks.len() as u32 >= al.total_tracks.unwrap_or(0);
        if complete {
            c.prepare_cached("UPDATE albums SET tracks_complete = 1 WHERE id = ?1")?
                .execute([id])?;
        }
    }
    Ok(Some(id))
}

/// A track. `album` overrides `t.album` (album track listings may leave it
/// out). Returns None for items without a URI.
pub(crate) fn upsert_track(
    c: &Connection,
    t: &Track,
    album: Option<(i64, &str)>,
) -> Result<Option<i64>> {
    if t.uri.is_empty() {
        return Ok(None);
    }
    let uri = t.uri.as_str();
    let (album_id, album_name) = match album {
        Some((id, name)) => (Some(id), name.to_string()),
        None => match &t.album {
            Some(al) if !al.uri.is_empty() => (upsert_album_ref(c, al)?, al.name.clone()),
            Some(al) => (None, al.name.clone()),
            None => (None, String::new()),
        },
    };
    let artists = named(&t.artists);
    let artists_json = serde_json::to_string(&artists)?;
    let name_sort = sort_key(&t.name);
    let artist_sort = artists
        .first()
        .map(|a| sort_key(&a.name))
        .unwrap_or_default();
    let album_sort = sort_key(&album_name);
    let linked_from = t.linked_from.as_ref().filter(|u| u.as_str() != uri);
    let disc = t.disc_number.max(1);
    let is_local = t.is_local();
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
                artists_json,
                album_id,
                t.duration_ms as i64,
                t.explicit,
                t.track_number,
                disc,
                t.playable,
                is_local,
                t.popularity,
                linked_from,
                name_sort,
                artist_sort,
                album_sort
            ])?;
            if old_artists != artists_json {
                set_credits(c, "track_artists", "track_id", id, &artists)?;
            }
            if name != t.name
                || old_artists != artists_json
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
                artists_json,
                album_id,
                t.duration_ms as i64,
                t.explicit,
                t.track_number,
                disc,
                t.playable,
                is_local,
                t.popularity,
                linked_from,
                name_sort,
                artist_sort,
                album_sort
            ])?;
            let id = c.last_insert_rowid();
            set_credits(c, "track_artists", "track_id", id, &artists)?;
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

/// The Spotify id at the end of a URI
pub(crate) fn uri_id(uri: &str) -> &str {
    uri.rsplit(':').next().unwrap_or(uri)
}

/// Upsert a playlist's metadata (not its items, not its library position)
pub(crate) fn upsert_playlist(
    c: &Connection,
    p: &Playlist,
    kind: PlaylistKind,
    now: Millis,
) -> Result<i64> {
    let owner_name = if p.owner_name.is_empty() {
        p.owner_id.clone()
    } else {
        p.owner_name.clone()
    };
    let description = clean_description(&p.description);
    let images = images_json(&p.images);
    let folders = p.folders.as_ref().map(serde_json::to_string).transpose()?;
    let existing: Option<(i64, String, String)> = c
        .prepare_cached("SELECT id, name, owner_name FROM playlists WHERE uri = ?1")?
        .query_row([&p.uri], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .optional()?;
    Ok(match existing {
        Some((id, name, old_owner)) => {
            c.prepare_cached(
                "UPDATE playlists SET spotify_id = ?2, name = ?3, description = ?4, owner_id = ?5, owner_name = ?6,
                    collaborative = ?7, public = ?8, images = COALESCE(?9, images), total_tracks = ?10, kind = ?11,
                    snapshot_id = CASE WHEN ?12 = '' THEN snapshot_id ELSE ?12 END, folders = COALESCE(?13, folders)
                 WHERE id = ?1",
            )?
            .execute(params![
                id,
                uri_id(&p.uri),
                p.name,
                description,
                p.owner_id,
                owner_name,
                p.collaborative,
                p.public,
                images,
                p.track_count,
                kind.to_db(),
                p.revision,
                folders
            ])?;
            if name != p.name || old_owner != owner_name {
                mark_dirty(c, DOC_PLAYLIST, id)?;
            }
            id
        }
        None => {
            c.prepare_cached(
                "INSERT INTO playlists(uri, spotify_id, name, description, owner_id, owner_name, collaborative, public,
                    images, total_tracks, kind, snapshot_id, first_seen_at, folders)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
            )?
            .execute(params![
                p.uri,
                uri_id(&p.uri),
                p.name,
                description,
                p.owner_id,
                owner_name,
                p.collaborative,
                p.public,
                images,
                p.track_count,
                kind.to_db(),
                p.revision,
                now,
                folders
            ])?;
            let id = c.last_insert_rowid();
            mark_dirty(c, DOC_PLAYLIST, id)?;
            id
        }
    })
}

/// Spotify's personal mixes live in these id ranges: Daily Mixes, On Repeat,
/// Repeat Rewind, artist/genre/decade mixes (`37i9dQZF1E…`), Discover Weekly
/// and Release Radar (`37i9dQZEVX…`), and other made-for-you lists
/// (`37i9dQZF1F…`). Editorial playlists are `37i9dQZF1DX…` / `37i9dQZF1DW…`.
pub fn is_personal_mix_id(id: &str) -> bool {
    ["37i9dQZF1E", "37i9dQZEVX", "37i9dQZF1F"]
        .iter()
        .any(|p| id.starts_with(p))
}

/// Who made a playlist. `me` is the owner's user id.
///
/// Spotify's own playlists are split into personalized mixes (made for this
/// listener) and editorial ones. `p.personalized` decides when the source
/// knows (a "Made for you" feed). Otherwise: the personal-mix id ranges
/// ([`is_personal_mix_id`]) and, when `guess_by_name` (sources without a
/// feed), well-known names or a "Made for …" description.
pub fn classify_playlist(p: &Playlist, me: &str, guess_by_name: bool) -> PlaylistKind {
    if !me.is_empty() && p.owner_id == me {
        return PlaylistKind::Own;
    }
    let spotify = p.owner_id.eq_ignore_ascii_case("spotify");
    match p.personalized {
        Some(true) => return PlaylistKind::Personalized,
        Some(false) if spotify => return PlaylistKind::Editorial,
        _ => {}
    }
    if !spotify {
        return PlaylistKind::Followed;
    }
    if is_personal_mix_id(uri_id(&p.uri)) {
        return PlaylistKind::Personalized;
    }
    if !guess_by_name {
        return PlaylistKind::Editorial;
    }
    let name = p.name.to_lowercase();
    let description = p.description.to_lowercase();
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
    if personalized_name || personalized_desc {
        PlaylistKind::Personalized
    } else {
        PlaylistKind::Editorial
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn artist(id: &str, name: &str) -> ArtistRef {
        ArtistRef {
            uri: format!("spotify:artist:{id}"),
            name: name.into(),
        }
    }

    fn stored_artists(c: &Connection, uri: &str) -> (Vec<ArtistRef>, String, Vec<String>) {
        let (json, sort): (String, String) = c
            .query_row(
                "SELECT artists_json, artist_sort FROM albums WHERE uri = ?1",
                [uri],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        let credits = c
            .prepare(
                "SELECT ar.uri FROM album_artists aa JOIN albums al ON al.id = aa.album_id
                 JOIN artists ar ON ar.id = aa.artist_id WHERE al.uri = ?1 ORDER BY aa.position",
            )
            .unwrap()
            .query_map([uri], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        (parse_artists(&json), sort, credits)
    }

    fn track_on(id: &str, album: AlbumRef) -> Track {
        Track {
            uri: format!("spotify:track:{id}"),
            name: format!("Song {id}"),
            artists: vec![artist("feat", "Featured Singer")],
            album: Some(album),
            disc_number: 1,
            playable: true,
            ..Default::default()
        }
    }

    #[test]
    fn album_references_fill_empty_artists_and_never_replace_stored_ones() {
        let lib = crate::Library::open_in_memory().unwrap();
        let c = &lib.conn;
        let uri = "spotify:album:takecare";
        let bare = AlbumRef {
            uri: uri.into(),
            name: "Take Care (Deluxe)".into(),
            ..Default::default()
        };
        // A row made from a reference without artists (what old mirrors hold)
        upsert_track(c, &track_on("t1", bare.clone()), None).unwrap();
        assert_eq!(stored_artists(c, uri).0, vec![]);

        // A later reference that names the album's artists fills it in
        let drake = AlbumRef {
            artists: vec![artist("drake", "Drake")],
            ..bare.clone()
        };
        upsert_track(c, &track_on("t2", drake.clone()), None).unwrap();
        let (artists, sort, credits) = stored_artists(c, uri);
        assert_eq!(artists, vec![artist("drake", "Drake")]);
        assert_eq!(sort, sort_key("Drake"));
        assert_eq!(credits, vec!["spotify:artist:drake".to_string()]);

        // A sparse reference keeps them
        upsert_track(c, &track_on("t3", bare.clone()), None).unwrap();
        assert_eq!(stored_artists(c, uri).0, vec![artist("drake", "Drake")]);
    }

    #[test]
    fn a_track_reference_never_clobbers_a_saved_albums_artists() {
        let lib = crate::Library::open_in_memory().unwrap();
        let c = &lib.conn;
        let uri = "spotify:album:astro";
        let full = Album {
            uri: uri.into(),
            name: "ASTROWORLD".into(),
            artists: vec![artist("travis", "Travis Scott"), artist("guest", "Guest")],
            album_type: Some("album".into()),
            total_tracks: Some(17),
            ..Default::default()
        };
        upsert_album(c, &full).unwrap();
        c.execute("UPDATE albums SET saved_at = 1 WHERE uri = ?1", [uri])
            .unwrap();
        // A reference with something worse (one artist, or a different one)
        let worse = AlbumRef {
            uri: uri.into(),
            name: "ASTROWORLD".into(),
            artists: vec![artist("other", "Someone Else")],
            ..Default::default()
        };
        upsert_track(c, &track_on("t1", worse.clone()), None).unwrap();
        upsert_album_ref(c, &worse).unwrap();
        let (artists, sort, credits) = stored_artists(c, uri);
        assert_eq!(artists, full.artists);
        assert_eq!(sort, sort_key("Travis Scott"));
        assert_eq!(credits.len(), 2);
        // The backfill doesn't touch it either
        let id: i64 = c
            .query_row("SELECT id FROM albums WHERE uri = ?1", [uri], |r| r.get(0))
            .unwrap();
        assert!(!fill_album_artists(c, id, &worse.artists).unwrap());
        assert_eq!(stored_artists(c, uri).0, full.artists);

        // A full album is the authority and does replace them
        let reissue = Album {
            artists: vec![artist("travis", "Travis Scott")],
            ..full.clone()
        };
        upsert_album(c, &reissue).unwrap();
        assert_eq!(stored_artists(c, uri).0, reissue.artists);
    }

    fn pl(id: &str, owner: &str, name: &str, desc: &str) -> Playlist {
        Playlist {
            uri: format!("spotify:playlist:{id}"),
            name: name.into(),
            description: desc.into(),
            owner_id: owner.into(),
            ..Default::default()
        }
    }

    #[test]
    fn classifies() {
        let c = |p: &Playlist| classify_playlist(p, "me", true);
        assert_eq!(c(&pl("x", "me", "Mine", "")), PlaylistKind::Own);
        assert_eq!(c(&pl("x", "friend", "Theirs", "")), PlaylistKind::Followed);
        assert_eq!(
            c(&pl("37i9dQZF1E39abc", "spotify", "Daily Mix 1", "")),
            PlaylistKind::Personalized
        );
        assert_eq!(
            c(&pl("37i9dQZEVXcabc", "spotify", "Discover Weekly", "")),
            PlaylistKind::Personalized
        );
        assert_eq!(
            c(&pl("zzz", "spotify", "Release Radar", "")),
            PlaylistKind::Personalized
        );
        assert_eq!(
            c(&pl(
                "zzz",
                "spotify",
                "Chill Mix",
                "Made for Someone. Mellow songs"
            )),
            PlaylistKind::Personalized
        );
        assert_eq!(
            c(&pl(
                "37i9dQZF1DXcBWIGoYBM5M",
                "spotify",
                "Today's Top Hits",
                "The hottest"
            )),
            PlaylistKind::Editorial
        );
        // With a real feed: no guessing by name, the source's flag wins
        let feed = |p: &Playlist| classify_playlist(p, "me", false);
        assert_eq!(
            feed(&pl("zzz", "spotify", "Release Radar", "")),
            PlaylistKind::Editorial
        );
        assert_eq!(
            feed(&pl("37i9dQZF1E39abc", "spotify", "Daily Mix 1", "")),
            PlaylistKind::Personalized
        );
        let mut flagged = pl("zzz", "spotify", "Something", "");
        flagged.personalized = Some(true);
        assert_eq!(feed(&flagged), PlaylistKind::Personalized);
        flagged.personalized = Some(false);
        assert_eq!(c(&flagged), PlaylistKind::Editorial);
        let mut friend = pl("37i9dQZF1E39abc", "friend", "Copied mix", "");
        friend.personalized = None;
        assert_eq!(c(&friend), PlaylistKind::Followed);
    }

    #[test]
    fn cleans_descriptions() {
        assert_eq!(
            clean_description("Songs from <a href=\"spotify:artist:1\">Some One</a> &amp; friends. Don&#x27;t stop"),
            "Songs from Some One & friends. Don't stop"
        );
    }
}
