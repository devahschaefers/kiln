//! The owner's own changes, kept at once: songs liked or unliked and
//! playlist edits made in the app, after Spotify took them. The mirror
//! shows them straight away instead of after the next sync, which then
//! confirms them (a playlist's revision moved, so its items are read
//! again; Liked Songs are paged as always).

use crate::error::Result;
use crate::ingest::{Playlist, Track};
use crate::model::{Image, PlaylistKind};
use crate::store::{images_json, mark_dirty, upsert_playlist, upsert_track, DOC_PLAYLIST, DOC_TRACK};
use crate::time::Millis;
use crate::Library;
use rusqlite::OptionalExtension;

impl Library {
    /// `tracks` liked at `at`, the first newest (stored if they weren't)
    pub fn like_tracks(&self, tracks: &[Track], at: Millis) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        for (i, t) in tracks.iter().enumerate() {
            let Some(id) = upsert_track(&tx, t, None)? else { continue };
            tx.execute(
                "UPDATE tracks SET liked_at = ?2, liked_rank = ?3 WHERE id = ?1",
                (id, at - i as Millis, i as i64),
            )?;
            mark_dirty(&tx, DOC_TRACK, id)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Songs no longer liked (by URI, or the URI they were relinked from)
    pub fn unlike_tracks(&self, uris: &[&str]) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        for uri in uris {
            let ids: Vec<i64> = {
                let mut stmt = tx.prepare_cached(
                    "SELECT id FROM tracks WHERE (uri = ?1 OR linked_from_uri = ?1) AND liked_at IS NOT NULL",
                )?;
                let rows = stmt.query_map([uri], |r| r.get(0))?;
                rows.collect::<std::result::Result<_, _>>()?
            };
            for id in ids {
                tx.execute(
                    "UPDATE tracks SET liked_at = NULL, liked_rank = NULL, liked_gen = NULL WHERE id = ?1",
                    [id],
                )?;
                mark_dirty(&tx, DOC_TRACK, id)?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// `tracks` added to the end of a stored playlist by `added_by` at `at`.
    /// False when the mirror doesn't hold the playlist.
    pub fn playlist_append(&self, playlist: &str, tracks: &[Track], added_by: &str, at: Millis) -> Result<bool> {
        let tx = self.conn.unchecked_transaction()?;
        let Some(pid) = playlist_id(&tx, playlist)? else { return Ok(false) };
        let mut next: i64 = tx.query_row(
            "SELECT COALESCE(MAX(position) + 1, 0) FROM playlist_items WHERE playlist_id = ?1",
            [pid],
            |r| r.get(0),
        )?;
        let mut added = 0;
        for t in tracks {
            let Some(id) = upsert_track(&tx, t, None)? else { continue };
            tx.execute(
                "INSERT INTO playlist_items(playlist_id, position, track_id, added_at, added_by) VALUES (?1, ?2, ?3, ?4, ?5)",
                (pid, next, id, at, added_by),
            )?;
            next += 1;
            added += 1;
        }
        tx.execute(
            "UPDATE playlists SET total_tracks = total_tracks + ?2, modified_at = ?3 WHERE id = ?1",
            (pid, added, at),
        )?;
        mark_dirty(&tx, DOC_PLAYLIST, pid)?;
        tx.commit()?;
        Ok(true)
    }

    /// Rows taken out of a stored playlist: each is a song's URI and which
    /// of that song's rows it is (0 for its first, in playlist order).
    /// False when the mirror doesn't hold the playlist or one of the rows.
    pub fn playlist_remove(&self, playlist: &str, rows: &[(String, usize)], at: Millis) -> Result<bool> {
        let tx = self.conn.unchecked_transaction()?;
        let Some(pid) = playlist_id(&tx, playlist)? else { return Ok(false) };
        let items: Vec<(i64, String)> = {
            let mut stmt = tx.prepare_cached(
                "SELECT pi.position, t.uri FROM playlist_items pi JOIN tracks t ON t.id = pi.track_id
                 WHERE pi.playlist_id = ?1 ORDER BY pi.position",
            )?;
            let rows = stmt.query_map([pid], |r| Ok((r.get(0)?, r.get(1)?)))?;
            rows.collect::<std::result::Result<_, _>>()?
        };
        let mut seen: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
        let mut gone = Vec::new();
        for (position, uri) in &items {
            let n = seen.entry(uri.as_str()).or_insert(0);
            if rows.iter().any(|(u, nth)| u == uri && nth == n) {
                gone.push(*position);
            }
            *n += 1;
        }
        if gone.len() != rows.len() {
            return Ok(false);
        }
        for p in &gone {
            tx.execute("DELETE FROM playlist_items WHERE playlist_id = ?1 AND position = ?2", (pid, p))?;
        }
        // Close the gaps: positions stay 0..n in order. Two steps through
        // negative numbers, so no position is ever taken twice midway.
        tx.execute(
            "UPDATE playlist_items SET position = -1 - (SELECT COUNT(*) FROM playlist_items o
                WHERE o.playlist_id = playlist_items.playlist_id AND o.position < playlist_items.position)
             WHERE playlist_id = ?1",
            [pid],
        )?;
        tx.execute("UPDATE playlist_items SET position = -1 - position WHERE playlist_id = ?1", [pid])?;
        tx.execute(
            "UPDATE playlists SET total_tracks = MAX(total_tracks - ?2, 0), modified_at = ?3 WHERE id = ?1",
            (pid, gone.len() as i64, at),
        )?;
        mark_dirty(&tx, DOC_PLAYLIST, pid)?;
        tx.commit()?;
        Ok(true)
    }

    /// The rows of a stored playlist in a new order. `reorder` gets its
    /// songs' URIs as they stand and answers every index in its new place
    /// (`None`: it can't, the playlist isn't what it expected). Each row
    /// keeps when and by whom it was added. False when nothing was changed
    /// for want of the playlist or the order.
    pub fn playlist_reorder(&self, playlist: &str, reorder: impl FnOnce(&[String]) -> Option<Vec<usize>>, at: Millis) -> Result<bool> {
        let tx = self.conn.unchecked_transaction()?;
        let Some(pid) = playlist_id(&tx, playlist)? else { return Ok(false) };
        let (positions, uris): (Vec<i64>, Vec<String>) = {
            let mut stmt = tx.prepare_cached(
                "SELECT pi.position, t.uri FROM playlist_items pi JOIN tracks t ON t.id = pi.track_id
                 WHERE pi.playlist_id = ?1 ORDER BY pi.position",
            )?;
            let rows = stmt.query_map([pid], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
            rows.collect::<std::result::Result<Vec<_>, _>>()?.into_iter().unzip()
        };
        let Some(order) = reorder(&uris) else { return Ok(false) };
        let mut sorted = order.clone();
        sorted.sort_unstable();
        if !sorted.into_iter().eq(0..positions.len()) {
            return Ok(false);
        }
        // Through negative numbers, so no position is taken twice midway
        for (new, &old) in order.iter().enumerate() {
            tx.execute(
                "UPDATE playlist_items SET position = ?3 WHERE playlist_id = ?1 AND position = ?2",
                (pid, positions[old], -1 - new as i64),
            )?;
        }
        tx.execute("UPDATE playlist_items SET position = -1 - position WHERE playlist_id = ?1", [pid])?;
        tx.execute("UPDATE playlists SET modified_at = ?2 WHERE id = ?1", (pid, at))?;
        tx.commit()?;
        Ok(true)
    }

    /// A playlist the owner just made: theirs, empty, first in the library
    pub fn playlist_created(&self, uri: &str, name: &str, description: &str, owner: (&str, &str), at: Millis) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        let p = Playlist {
            uri: uri.into(),
            name: name.into(),
            description: description.into(),
            owner_id: owner.0.into(),
            owner_name: owner.1.into(),
            // Not one Spotify gives: the next sync reads its items
            revision: "local".into(),
            folders: Some(Vec::new()),
            ..Default::default()
        };
        let id = upsert_playlist(&tx, &p, PlaylistKind::Own, at)?;
        tx.execute(
            "UPDATE playlists SET items_snapshot_id = snapshot_id, modified_at = ?2,
                library_rank = (SELECT COALESCE(MIN(library_rank), 1) - 1 FROM playlists)
             WHERE id = ?1",
            (id, at),
        )?;
        tx.commit()?;
        Ok(())
    }

    /// A stored playlist's new name and description (`None`: as it was)
    pub fn playlist_described(&self, playlist: &str, name: Option<&str>, description: Option<&str>) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        let Some(pid) = playlist_id(&tx, playlist)? else { return Ok(()) };
        tx.execute(
            "UPDATE playlists SET name = COALESCE(?2, name), description = COALESCE(?3, description) WHERE id = ?1",
            (pid, name, description),
        )?;
        mark_dirty(&tx, DOC_PLAYLIST, pid)?;
        tx.commit()?;
        Ok(())
    }

    /// A stored playlist's new cover
    pub fn playlist_covered(&self, playlist: &str, images: &[Image]) -> Result<()> {
        self.conn.execute("UPDATE playlists SET images = ?2 WHERE uri = ?1", (playlist, images_json(images)))?;
        Ok(())
    }

    /// A playlist out of the library, as a sync leaves one that's gone from
    /// Spotify's list
    pub fn playlist_deleted(&self, playlist: &str) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        let Some(pid) = playlist_id(&tx, playlist)? else { return Ok(()) };
        tx.execute("UPDATE playlists SET library_rank = NULL, library_gen = NULL WHERE id = ?1", [pid])?;
        mark_dirty(&tx, DOC_PLAYLIST, pid)?;
        tx.commit()?;
        Ok(())
    }

    /// A stored playlist's items are no longer current: the UI asks
    /// Spotify for them and the next sync reads them again
    pub fn forget_playlist_items(&self, playlist: &str) -> Result<()> {
        self.conn.execute("UPDATE playlists SET items_snapshot_id = NULL WHERE uri = ?1", [playlist])?;
        Ok(())
    }

    /// Every liked song's URI (and the URIs they were relinked from)
    pub fn all_liked_uris(&self) -> Result<std::collections::HashSet<String>> {
        let mut stmt = self.conn.prepare_cached("SELECT uri, linked_from_uri FROM tracks WHERE liked_at IS NOT NULL")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)))?;
        let mut out = std::collections::HashSet::new();
        for row in rows {
            let (uri, linked) = row?;
            out.insert(uri);
            out.extend(linked);
        }
        Ok(out)
    }
}

fn playlist_id(c: &rusqlite::Connection, uri: &str) -> Result<Option<i64>> {
    Ok(c.query_row("SELECT id FROM playlists WHERE uri = ?1", [uri], |r| r.get(0)).optional()?)
}

#[cfg(test)]
mod tests {
    use crate::ingest::{AlbumRef, Track};
    use crate::{LikedSort, Library, SortDir};

    fn song(id: &str) -> Track {
        Track {
            uri: format!("spotify:track:{id}"),
            name: format!("Song {id}"),
            album: Some(AlbumRef { uri: "spotify:album:a".into(), name: "Album".into(), ..Default::default() }),
            duration_ms: 1000,
            disc_number: 1,
            track_number: 1,
            playable: true,
            ..Default::default()
        }
    }

    fn playlist(lib: &Library, uri: &str, tracks: &[Track]) {
        lib.conn
            .execute(
                "INSERT INTO playlists(uri, spotify_id, name, kind, first_seen_at, snapshot_id, items_snapshot_id, total_tracks)
                 VALUES (?1, 'p', 'Mine', 0, 0, 's1', 's1', 0)",
                [uri],
            )
            .unwrap();
        assert!(lib.playlist_append(uri, tracks, "me", 1).unwrap());
    }

    fn uris(lib: &Library, uri: &str) -> Vec<String> {
        lib.playlist_tracks(uri, 0, 100).unwrap().into_iter().map(|t| t.uri).collect()
    }

    #[test]
    fn likes_show_at_once_newest_first() {
        let lib = Library::open_in_memory().unwrap();
        lib.like_tracks(&[song("old")], 1_000).unwrap();
        lib.like_tracks(&[song("a"), song("b")], 5_000).unwrap();
        let liked: Vec<String> =
            lib.liked_songs(LikedSort::DateAdded, SortDir::Desc, 0, 10).unwrap().into_iter().map(|t| t.uri).collect();
        assert_eq!(liked, vec!["spotify:track:a", "spotify:track:b", "spotify:track:old"]);
        assert_eq!(lib.liked_count().unwrap(), 3);
        lib.unlike_tracks(&["spotify:track:b"]).unwrap();
        assert_eq!(lib.liked_count().unwrap(), 2);
        let all = lib.all_liked_uris().unwrap();
        assert!(all.contains("spotify:track:a") && !all.contains("spotify:track:b"));
        // The song stays stored (a playlist may hold it), just not liked
        assert!(lib.track("spotify:track:b").unwrap().is_some());
    }

    #[test]
    fn playlist_edits_keep_positions_in_order() {
        let lib = Library::open_in_memory().unwrap();
        let p = "spotify:playlist:p";
        playlist(&lib, p, &[song("a"), song("b"), song("a"), song("c")]);
        assert!(lib.playlist_append(p, &[song("d")], "me", 2).unwrap());
        assert_eq!(uris(&lib, p), vec!["spotify:track:a", "spotify:track:b", "spotify:track:a", "spotify:track:c", "spotify:track:d"]);
        // The second "a" and "c"
        assert!(lib.playlist_remove(p, &[("spotify:track:a".into(), 1), ("spotify:track:c".into(), 0)], 3).unwrap());
        assert_eq!(uris(&lib, p), vec!["spotify:track:a", "spotify:track:b", "spotify:track:d"]);
        let positions: Vec<Option<u32>> = lib.playlist_tracks(p, 0, 10).unwrap().into_iter().map(|t| t.position).collect();
        assert_eq!(positions, vec![Some(0), Some(1), Some(2)]);
        assert_eq!(lib.playlist(p).unwrap().unwrap().total_tracks, 3);
        let page = lib.playlist_page(p, 10).unwrap().unwrap();
        assert!(page.complete, "still the stored revision: the page shows the edit");
        // A row that isn't there changes nothing; nor does a playlist that isn't stored
        assert!(!lib.playlist_remove(p, &[("spotify:track:c".into(), 0)], 4).unwrap());
        assert_eq!(uris(&lib, p).len(), 3);
        assert!(!lib.playlist_append("spotify:playlist:nope", &[song("x")], "me", 5).unwrap());
        lib.forget_playlist_items(p).unwrap();
        assert!(!lib.playlist_page(p, 10).unwrap().unwrap().complete, "asked of Spotify until the next sync");
    }

    #[test]
    fn a_reorder_keeps_each_rows_own_date() {
        let lib = Library::open_in_memory().unwrap();
        let p = "spotify:playlist:p";
        playlist(&lib, p, &[song("a"), song("b"), song("c")]);
        lib.playlist_append(p, &[song("d")], "guest", 9).unwrap();
        // An episode the mirror doesn't store left a gap at 1
        lib.conn.execute_batch("UPDATE playlist_items SET position = -position; UPDATE playlist_items SET position = 1 - position WHERE position < 0").unwrap();
        assert!(lib.playlist_reorder(p, |uris| { assert_eq!(uris.len(), 4); Some(vec![3, 0, 2, 1]) }, 10).unwrap());
        assert_eq!(uris(&lib, p), vec!["spotify:track:d", "spotify:track:a", "spotify:track:c", "spotify:track:b"]);
        let rows: Vec<(i64, i64, String)> = {
            let mut stmt = lib.conn.prepare("SELECT position, added_at, added_by FROM playlist_items ORDER BY position").unwrap();
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
            rows.map(Result::unwrap).collect()
        };
        assert_eq!(rows[0], (0, 9, "guest".into()));
        assert_eq!(rows[1..].iter().map(|r| (r.0, r.1)).collect::<Vec<_>>(), vec![(1, 1), (2, 1), (3, 1)]);
        assert!(lib.playlist_page(p, 10).unwrap().unwrap().complete);
        // An order that isn't one, a refusal, or no such playlist: untouched
        assert!(!lib.playlist_reorder(p, |_| Some(vec![0, 0, 1, 2]), 11).unwrap());
        assert!(!lib.playlist_reorder(p, |_| None, 11).unwrap());
        assert!(!lib.playlist_reorder("spotify:playlist:nope", |_| Some(vec![]), 11).unwrap());
        assert_eq!(uris(&lib, p)[0], "spotify:track:d");
    }

    #[test]
    fn a_playlist_made_described_and_deleted_at_once() {
        let lib = Library::open_in_memory().unwrap();
        let (old, new) = ("spotify:playlist:p", "spotify:playlist:new");
        playlist(&lib, old, &[song("a")]);
        lib.conn.execute("UPDATE playlists SET library_rank = 0", []).unwrap();
        lib.playlist_created(new, "Night Drive", "", ("me", "Me"), 5).unwrap();
        let listed = lib.library_playlists().unwrap();
        assert_eq!(listed.iter().map(|p| p.uri.as_str()).collect::<Vec<_>>(), vec![new, old], "first");
        assert!(listed[0].owned && listed[0].folders.is_empty());
        let page = lib.playlist_page(new, 10).unwrap().unwrap();
        assert!(page.complete && page.tracks.is_empty(), "nothing to ask Spotify for");
        lib.playlist_append(new, &[song("b")], "me", 6).unwrap();
        lib.playlist_described(new, Some("Night Drives"), None).unwrap();
        lib.playlist_described(new, None, Some("Late.")).unwrap();
        lib.playlist_covered(new, &[crate::model::Image { url: "https://example.invalid/c".into(), width: 0 }]).unwrap();
        let p = lib.playlist(new).unwrap().unwrap();
        assert_eq!((p.name.as_str(), p.description.as_str(), p.total_tracks, p.images.len()), ("Night Drives", "Late.", 1, 1));
        lib.playlist_deleted(new).unwrap();
        assert_eq!(lib.library_playlists().unwrap().len(), 1);
        assert_eq!(uris(&lib, old), vec!["spotify:track:a"]);
    }
}
