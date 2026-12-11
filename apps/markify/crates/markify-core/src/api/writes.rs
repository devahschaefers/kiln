//! The owner's library, changed: Liked Songs and their own playlists. The
//! only writes Markify makes to the library, and only when the owner asks
//! for one in the UI.
//!
//! Both go to spclient, the service the official clients use and the one
//! every read here already goes through (the public Web API answers this
//! client id with 429 around the clock: ISSUES.md, `api/mod.rs`):
//!
//! * **Liked Songs**: `POST /collection/v2/write` with a `WriteRequest`
//!   (`collection2v2.proto`: username, set `collection`, items with
//!   `is_removed`). The sibling of `/collection/v2/paging`, which the
//!   library reads with; content type
//!   `application/vnd.collection-v2.spotify.proto`. Saving or removing a
//!   song twice leaves the same collection, so it may be retried.
//! * **Playlists**: `POST /playlist/v2/playlist/{id}/changes` with a
//!   `ListChanges` (`playlist4_external.proto`, compiled into
//!   librespot-protocol): one delta of `ADD` ops (at the end) or `REM` ops
//!   (by index, with the item named, against the revision just read).
//!   Sent once: a retried add would add twice.
//!
//! Not chosen: the web player's GraphQL mutations (`addToLibrary`,
//! `addToPlaylist`, ...). Their persisted hashes change with each web
//! player release (`pathfinder.rs` already scrapes them for its queries),
//! and the playlist removal there takes Spotify's row uids, which nothing
//! here reads. Nothing in this file has run against the owner's account:
//! the request bytes are tested, the endpoints' answers are not
//! (reports/2026-12-10-library-writes.md).

use super::proto::Writer;
use super::spclient::Spclient;
use crate::source::PlaylistRow;
use anyhow::{anyhow, Result};
use librespot_protocol::playlist4_external::{op, Add, ChangeInfo, Delta, Item, ItemAttributes, ListChanges, Op, Rem, SourceInfo};
use protobuf::Message;

/// What a write is: the endpoint, its body's content type, and whether a
/// lost answer may be sent again
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WriteRequest {
    pub path: String,
    pub content_type: &'static str,
    pub body: Vec<u8>,
    /// Sending it twice changes nothing more than sending it once
    pub idempotent: bool,
}

/// The collection set Liked Songs live in (with saved albums)
pub const SET_COLLECTION: &str = super::collection::SET_COLLECTION;

/// Liked Songs gain (`removed` false) or lose `uris`. `now` is seconds
/// since 1970: the first song gets it, each next one a second less, so
/// Spotify's newest-first order keeps the order given. `update_id` tells
/// this write apart in Spotify's logs (any unique string).
pub fn collection_write(username: &str, uris: &[String], removed: bool, now: i64, update_id: &str) -> WriteRequest {
    let mut w = Writer::default();
    w.string(1, username);
    w.string(2, SET_COLLECTION);
    for (i, uri) in uris.iter().enumerate() {
        let mut item = Writer::default();
        item.string(1, uri);
        let at = (now - i as i64).clamp(0, i32::MAX as i64);
        item.varint(2, at as u64);
        if removed {
            item.varint(3, 1);
        }
        w.bytes(3, &item.finish());
    }
    w.string(4, update_id);
    WriteRequest {
        path: "/collection/v2/write".into(),
        content_type: "application/vnd.collection-v2.spotify.proto",
        body: w.finish(),
        idempotent: true,
    }
}

fn changes_path(playlist: &str) -> String {
    format!("/playlist/v2/playlist/{}/changes", crate::model::uri_id(playlist))
}

fn item(uri: &str) -> Item {
    let mut i = Item::new();
    i.set_uri(uri.to_string());
    i
}

/// One delta of `ops`, from this client, in a `ListChanges`
fn list_changes(base_revision: Option<Vec<u8>>, ops: Vec<Op>, now_ms: i64) -> Vec<u8> {
    let mut source = SourceInfo::new();
    source.set_client(librespot_protocol::playlist4_external::source_info::Client::CLIENT);
    let mut info = ChangeInfo::new();
    info.set_timestamp(now_ms);
    info.source = Some(source).into();
    let mut delta = Delta::new();
    delta.ops = ops;
    delta.info = Some(info).into();
    let mut changes = ListChanges::new();
    if let Some(rev) = base_revision {
        changes.set_base_revision(rev);
    }
    changes.deltas = vec![delta];
    changes.write_to_bytes().expect("a ListChanges always encodes")
}

/// `uris` added to the end of `playlist`, in this order, stamped `now_ms`
pub fn playlist_add(playlist: &str, uris: &[String], now_ms: i64) -> WriteRequest {
    let mut add = Add::new();
    add.set_add_last(true);
    add.items = uris
        .iter()
        .map(|u| {
            let mut i = item(u);
            let mut a = ItemAttributes::new();
            a.set_timestamp(now_ms);
            i.attributes = Some(a).into();
            i
        })
        .collect();
    let mut op = Op::new();
    op.set_kind(op::Kind::ADD);
    op.add = Some(add).into();
    WriteRequest {
        path: changes_path(playlist),
        content_type: "application/x-protobuf",
        body: list_changes(None, vec![op], now_ms),
        idempotent: false,
    }
}

/// The items at `at` (index, URI; highest index first) taken out of
/// `playlist` as it stood at `revision` (raw bytes). One op per item, each
/// naming the item it expects, highest index first so none moves another.
pub fn playlist_remove(playlist: &str, revision: Vec<u8>, at: &[(usize, String)], now_ms: i64) -> WriteRequest {
    let ops = at
        .iter()
        .map(|(index, uri)| {
            let mut rem = Rem::new();
            rem.set_from_index(*index as i32);
            rem.set_length(1);
            rem.items = vec![item(uri)];
            let mut op = Op::new();
            op.set_kind(op::Kind::REM);
            op.rem = Some(rem).into();
            op
        })
        .collect();
    WriteRequest {
        path: changes_path(playlist),
        content_type: "application/x-protobuf",
        body: list_changes(Some(revision), ops, now_ms),
        idempotent: false,
    }
}

/// `rows` of a playlist whose items (URIs, in stored order) are `items`:
/// where they are, highest first, each with its URI
pub fn rows_at(rows: &[PlaylistRow], items: &[String]) -> Result<Vec<(usize, String)>> {
    let at = PlaylistRow::locate(rows, items.iter().map(String::as_str))?;
    Ok(at.into_iter().map(|i| (i, items[i].clone())).collect())
}

/// Hex (as `PlaylistContents::revision` holds it) back to bytes
pub fn unhex(s: &str) -> Result<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return Err(anyhow!("revision: odd length"));
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).map_err(|e| anyhow!("revision: {e}"))).collect()
}

/// A fresh id for one write: the time and the process, in hex
pub fn update_id() -> String {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    format!("{:016x}{:08x}", nanos as u64, std::process::id())
}

pub fn now_secs() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

impl Spclient {
    /// Send one library write (see the module docs). Idempotent writes get
    /// spclient's usual retries; the others go once, and a lost answer is
    /// an error (the change may or may not have landed).
    pub fn library_write(&self, req: &WriteRequest) -> Result<()> {
        if !(req.path == "/collection/v2/write" || (req.path.starts_with("/playlist/v2/playlist/") && req.path.ends_with("/changes"))) {
            return Err(anyhow!("library_write writes Liked Songs and playlists only"));
        }
        let mut headers = http::HeaderMap::new();
        headers.insert(http::header::CONTENT_TYPE, http::HeaderValue::from_static(req.content_type));
        if req.idempotent {
            let res = self.post_with_retries(&req.path, headers, req.body.clone()).map(|_| ());
            match &res {
                Ok(()) => log::info!("[write] POST {}: ok", req.path),
                Err(e) => log::warn!("[write] POST {}: {e:#}", req.path),
            }
            res
        } else {
            let res = self.post_once(&req.path, headers, req.body.clone())?;
            log::info!("[write] POST {}: HTTP {}", req.path, res.status);
            match res.status {
                200..=299 => Ok(()),
                404 | 410 => Err(super::NotFound(req.path.clone()).into()),
                429 => Err(super::RateLimited { retry_after: res.retry_after.unwrap_or_default() }.into()),
                s => Err(anyhow!("spclient POST {}: HTTP {s}", req.path)),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::proto::Reader;

    fn fields(bytes: &[u8]) -> Vec<(u32, Vec<u8>)> {
        let mut r = Reader::new(bytes);
        let mut out = Vec::new();
        while let Some((f, v)) = r.next().unwrap() {
            let raw = match v.bytes() {
                Ok(b) => b.to_vec(),
                Err(_) => v.varint().unwrap().to_string().into_bytes(),
            };
            out.push((f, raw));
        }
        out
    }

    #[test]
    fn saving_liked_songs_is_one_collection_write() {
        let uris = vec!["spotify:track:a".to_string(), "spotify:track:b".to_string()];
        let req = collection_write("someone", &uris, false, 1_700_000_000, "u1");
        assert_eq!(req.path, "/collection/v2/write");
        assert_eq!(req.content_type, "application/vnd.collection-v2.spotify.proto");
        assert!(req.idempotent);
        let f = fields(&req.body);
        assert_eq!(f[0], (1, b"someone".to_vec()));
        assert_eq!(f[1], (2, b"collection".to_vec()));
        assert_eq!(f[4], (4, b"u1".to_vec()));
        let items: Vec<Vec<(u32, Vec<u8>)>> = f.iter().filter(|(n, _)| *n == 3).map(|(_, b)| fields(b)).collect();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0], vec![(1, b"spotify:track:a".to_vec()), (2, b"1700000000".to_vec())]);
        // The second a second older, so it lists after the first
        assert_eq!(items[1], vec![(1, b"spotify:track:b".to_vec()), (2, b"1699999999".to_vec())]);
    }

    #[test]
    fn removing_liked_songs_marks_them_removed() {
        let req = collection_write("someone", &["spotify:track:a".to_string()], true, 5, "u2");
        let f = fields(&req.body);
        let item = fields(&f.iter().find(|(n, _)| *n == 3).unwrap().1);
        assert_eq!(item, vec![(1, b"spotify:track:a".to_vec()), (2, b"5".to_vec()), (3, b"1".to_vec())]);
    }

    #[test]
    fn adding_to_a_playlist_appends_once() {
        let uris = vec!["spotify:track:a".to_string(), "spotify:track:b".to_string()];
        let req = playlist_add("spotify:playlist:37i9", &uris, 1_700_000_000_000);
        assert_eq!(req.path, "/playlist/v2/playlist/37i9/changes");
        assert!(!req.idempotent, "a retried add would add twice");
        let changes = ListChanges::parse_from_bytes(&req.body).unwrap();
        assert!(!changes.has_base_revision());
        assert_eq!(changes.deltas.len(), 1);
        let delta = &changes.deltas[0];
        assert_eq!(delta.info.source.client(), librespot_protocol::playlist4_external::source_info::Client::CLIENT);
        assert_eq!(delta.ops.len(), 1);
        let op = &delta.ops[0];
        assert_eq!(op.kind(), op::Kind::ADD);
        assert!(op.add.add_last());
        assert!(!op.add.has_from_index());
        let got: Vec<&str> = op.add.items.iter().map(|i| i.uri()).collect();
        assert_eq!(got, vec!["spotify:track:a", "spotify:track:b"]);
        assert_eq!(op.add.items[0].attributes.timestamp(), 1_700_000_000_000);
    }

    #[test]
    fn removing_from_a_playlist_names_each_row_against_a_revision() {
        let items: Vec<String> = ["a", "b", "a", "c"].iter().map(|s| format!("spotify:track:{s}")).collect();
        let rows = vec![
            PlaylistRow { uri: "spotify:track:a".into(), nth: 1 },
            PlaylistRow { uri: "spotify:track:b".into(), nth: 0 },
        ];
        let at = rows_at(&rows, &items).unwrap();
        assert_eq!(at, vec![(2, "spotify:track:a".to_string()), (1, "spotify:track:b".to_string())]);
        let rev = unhex("00000002ab").unwrap();
        assert_eq!(rev, vec![0, 0, 0, 2, 0xab]);
        let req = playlist_remove("spotify:playlist:p1", rev.clone(), &at, 9);
        assert_eq!(req.path, "/playlist/v2/playlist/p1/changes");
        assert!(!req.idempotent);
        let changes = ListChanges::parse_from_bytes(&req.body).unwrap();
        assert_eq!(changes.base_revision(), rev.as_slice());
        let ops = &changes.deltas[0].ops;
        assert_eq!(ops.len(), 2);
        assert!(ops.iter().all(|o| o.kind() == op::Kind::REM && o.rem.length() == 1));
        assert_eq!((ops[0].rem.from_index(), ops[0].rem.items[0].uri()), (2, "spotify:track:a"));
        assert_eq!((ops[1].rem.from_index(), ops[1].rem.items[0].uri()), (1, "spotify:track:b"));
        assert!(rows_at(&[PlaylistRow { uri: "spotify:track:z".into(), nth: 0 }], &items).is_err());
        assert!(unhex("abc").is_err());
    }
}
