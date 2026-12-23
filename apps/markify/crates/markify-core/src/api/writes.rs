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
//! * **A playlist itself**: created with `POST /playlist/v2/playlist` (an
//!   `OpList` with one `UPDATE_LIST_ATTRIBUTES`, answered by a
//!   `CreateListReply`), renamed, described and given a cover with
//!   `UPDATE_LIST_ATTRIBUTES` on its `/changes`, reordered with `MOV` ops
//!   there ([`playlist_move`]).
//! * **The owner's list of playlists** ("rootlist"): a new playlist is
//!   put first in it, a deleted one taken out by URI, both through
//!   `POST /playlist/v2/user/{user}/rootlist/changes`. Deleting is only
//!   that, in Spotify's own apps too: the list itself lives on.
//! * **A cover** goes up as a JPEG to `image-upload.spotify.com/v4/playlist`
//!   (answers an upload token), is registered with
//!   `POST /playlist/v2/playlist/{id}/register-image` (answers a picture
//!   id), and becomes the playlist's `picture`.
//!
//! Where the shapes come from: the messages are librespot-protocol's. That
//! create, rename, follow, delete and the three cover steps use them this
//! way is taken from open clients that do the same (ralph/Spotifly's tests
//! hold the web player's own bodies; Aran404/SpotAPI and aarush-io/melo
//! agree, melo in protobuf as here). `MOV` with indices is in
//! spotify-private-api (for folders); which list `to_index` counts in when
//! rows move down is written nowhere, so [`move_ops`] only ever moves up.
//!
//! Not chosen: the web player's GraphQL mutations (`addToLibrary`,
//! `addToPlaylist`, ...). Their persisted hashes change with each web
//! player release (`pathfinder.rs` already scrapes them for its queries),
//! and the playlist removal there takes Spotify's row uids, which nothing
//! here reads.
//!
//! The owner has used liking, adding and removing on their account and they
//! work. Creating, renaming, describing, covers, deleting and reordering
//! have not run against Spotify: their request bytes are tested, the
//! answers are not (ISSUES.md).

use super::proto::Writer;
use super::spclient::Spclient;
use crate::source::{PlaylistEdit, PlaylistRow};
use anyhow::{anyhow, Result};
use librespot_protocol::playlist4_external::{
    op, Add, ChangeInfo, CreateListReply, Delta, Item, ItemAttributes, ListAttributeKind, ListAttributes, ListAttributesPartialState, ListChanges, Mov, Op, OpList,
    RegisterPlaylistImageRequest, RegisterPlaylistImageResponse, Rem, SourceInfo, UpdateListAttributes,
};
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

const PROTOBUF: &str = "application/x-protobuf";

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
        content_type: PROTOBUF,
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
        content_type: PROTOBUF,
        body: list_changes(Some(revision), ops, now_ms),
        idempotent: false,
    }
}

/// The attributes `edit` sets, and those it clears (an empty description)
fn attributes_op(edit: &PlaylistEdit, picture: Option<Vec<u8>>) -> Op {
    let mut values = ListAttributes::new();
    let mut state = ListAttributesPartialState::new();
    if let Some(name) = &edit.name {
        values.set_name(name.clone());
    }
    match edit.description.as_deref() {
        Some("") => state.no_value.push(ListAttributeKind::LIST_DESCRIPTION.into()),
        Some(text) => values.set_description(text.to_string()),
        None => {}
    }
    if let Some(p) = picture {
        values.set_picture(p);
    }
    state.values = Some(values).into();
    let mut update = UpdateListAttributes::new();
    update.new_attributes = Some(state).into();
    let mut op = Op::new();
    op.set_kind(op::Kind::UPDATE_LIST_ATTRIBUTES);
    op.update_list_attributes = Some(update).into();
    op
}

/// A new playlist called `name`. It's in nobody's library until
/// [`rootlist_add`] puts it there.
pub fn playlist_create(name: &str, description: &str) -> WriteRequest {
    let edit = PlaylistEdit { name: Some(name.into()), description: Some(description.to_string()).filter(|d| !d.is_empty()) };
    let mut ops = OpList::new();
    ops.ops = vec![attributes_op(&edit, None)];
    WriteRequest {
        path: "/playlist/v2/playlist".into(),
        content_type: PROTOBUF,
        body: ops.write_to_bytes().expect("an OpList always encodes"),
        idempotent: false,
    }
}

/// The new playlist's URI and revision (hex) in Spotify's answer
pub fn created(body: &[u8]) -> Result<(String, String)> {
    let reply = CreateListReply::parse_from_bytes(body).map_err(|e| anyhow!("new playlist: unreadable answer: {e}"))?;
    if !reply.uri().starts_with("spotify:playlist:") {
        return Err(anyhow!("new playlist: Spotify's answer names no playlist"));
    }
    Ok((reply.uri().to_string(), super::metadata::hex(reply.revision())))
}

/// A playlist's name and description, those `edit` names; the others stay.
/// Setting the same text twice changes nothing, so it may be retried.
pub fn playlist_edit(playlist: &str, edit: &PlaylistEdit, now_ms: i64) -> WriteRequest {
    WriteRequest {
        path: changes_path(playlist),
        content_type: PROTOBUF,
        body: list_changes(None, vec![attributes_op(edit, None)], now_ms),
        idempotent: true,
    }
}

/// An uploaded image (its token) made one of `playlist`'s pictures
pub fn register_image(playlist: &str, upload_token: &str) -> WriteRequest {
    let mut req = RegisterPlaylistImageRequest::new();
    req.set_upload_token(upload_token.to_string());
    WriteRequest {
        path: format!("/playlist/v2/playlist/{}/register-image", crate::model::uri_id(playlist)),
        content_type: "application/protobuf",
        body: req.write_to_bytes().expect("a RegisterPlaylistImageRequest always encodes"),
        idempotent: false,
    }
}

/// The picture id in Spotify's answer: 20 bytes, or the same in hex
pub fn registered(body: &[u8]) -> Result<Vec<u8>> {
    let reply = RegisterPlaylistImageResponse::parse_from_bytes(body).map_err(|e| anyhow!("cover: unreadable answer: {e}"))?;
    let raw = reply.picture();
    if raw.len() == 20 {
        return Ok(raw.to_vec());
    }
    std::str::from_utf8(raw).ok().filter(|s| s.len() == 40).and_then(|s| unhex(s).ok()).ok_or_else(|| anyhow!("cover: Spotify's answer names no picture"))
}

/// The upload token in the image host's answer (JSON)
pub fn upload_token(body: &[u8]) -> Result<String> {
    let v: serde_json::Value = serde_json::from_slice(body).map_err(|e| anyhow!("cover: unreadable answer: {e}"))?;
    v["uploadToken"].as_str().filter(|t| !t.is_empty()).map(str::to_string).ok_or_else(|| anyhow!("cover: no upload token in the answer"))
}

/// A registered `picture` as the playlist's cover
pub fn playlist_picture(playlist: &str, picture: Vec<u8>, now_ms: i64) -> WriteRequest {
    WriteRequest {
        path: changes_path(playlist),
        content_type: PROTOBUF,
        body: list_changes(None, vec![attributes_op(&PlaylistEdit::default(), Some(picture))], now_ms),
        idempotent: true,
    }
}

/// `ops` (from [`move_ops`]) on `playlist` as it stood at `revision` (raw)
pub fn playlist_move(playlist: &str, revision: Vec<u8>, ops: &[MoveOp], now_ms: i64) -> WriteRequest {
    let ops = ops
        .iter()
        .map(|m| {
            let mut mov = Mov::new();
            mov.set_from_index(m.from as i32);
            mov.set_length(m.len as i32);
            mov.set_to_index(m.to as i32);
            let mut op = Op::new();
            op.set_kind(op::Kind::MOV);
            op.mov = Some(mov).into();
            op
        })
        .collect();
    WriteRequest { path: changes_path(playlist), content_type: PROTOBUF, body: list_changes(Some(revision), ops, now_ms), idempotent: false }
}

/// `len` rows from `from` moved up to `to` (always `to < from`)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MoveOp {
    pub from: usize,
    pub len: usize,
    pub to: usize,
}

/// The moves that bring a list into `order` (old indices, each once, in
/// their new order), to run one after the other. Each lifts a run of rows
/// up to where it belongs; nothing is ever moved down. Moving a row down
/// is lifting the rows it passes, one op however many they are. For a move
/// up, "the index it lands on" is the same before and after the rows are
/// taken out, so these mean one thing however Spotify counts.
pub fn move_ops(order: &[usize]) -> Vec<MoveOp> {
    let mut now: Vec<usize> = (0..order.len()).collect();
    let mut ops = Vec::new();
    for to in 0..order.len() {
        if now[to] == order[to] {
            continue;
        }
        let Some(from) = (to..now.len()).find(|&j| now[j] == order[to]) else { break };
        let len = (0..now.len() - from).take_while(|k| order.get(to + k) == Some(&now[from + k])).count();
        now[to..from + len].rotate_right(len);
        ops.push(MoveOp { from, len, to });
    }
    ops
}

fn rootlist_path(username: &str) -> String {
    format!("/playlist/v2/user/{username}/rootlist/changes")
}

/// `playlist` put first in the owner's library
pub fn rootlist_add(username: &str, playlist: &str, now_ms: i64) -> WriteRequest {
    let mut i = item(playlist);
    let mut a = ItemAttributes::new();
    a.set_timestamp(now_ms);
    i.attributes = Some(a).into();
    let mut add = Add::new();
    add.set_add_first(true);
    add.items = vec![i];
    let mut op = Op::new();
    op.set_kind(op::Kind::ADD);
    op.add = Some(add).into();
    WriteRequest { path: rootlist_path(username), content_type: PROTOBUF, body: list_changes(None, vec![op], now_ms), idempotent: false }
}

/// `playlist` taken out of the owner's library, by its URI and not by
/// index: a library that changed meanwhile can't lose another one. It has
/// no index to fall back on, so sending it twice is safe.
pub fn rootlist_remove(username: &str, playlist: &str, now_ms: i64) -> WriteRequest {
    let mut rem = Rem::new();
    rem.items = vec![item(playlist)];
    rem.set_items_as_key(true);
    let mut op = Op::new();
    op.set_kind(op::Kind::REM);
    op.rem = Some(rem).into();
    WriteRequest { path: rootlist_path(username), content_type: PROTOBUF, body: list_changes(None, vec![op], now_ms), idempotent: true }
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

/// The endpoints a library write may go to, and no others
fn writable(path: &str) -> bool {
    let one = |rest: Option<&str>, ends: &[&str]| {
        rest.and_then(|r| r.split_once('/')).is_some_and(|(id, end)| !id.is_empty() && ends.contains(&end))
    };
    path == "/collection/v2/write"
        || path == "/playlist/v2/playlist"
        || one(path.strip_prefix("/playlist/v2/playlist/"), &["changes", "register-image"])
        || one(path.strip_prefix("/playlist/v2/user/"), &["rootlist/changes"])
}

impl Spclient {
    /// Send one library write (see the module docs); Spotify's answer.
    /// Idempotent writes get spclient's usual retries; the others go once.
    /// A change to a playlist that may have landed is never sent again: it's
    /// [`crate::deadline::NoAnswer`].
    pub fn library_write(&self, req: &WriteRequest) -> Result<Vec<u8>> {
        if !writable(&req.path) {
            return Err(anyhow!("library_write writes Liked Songs and playlists only"));
        }
        let mut headers = http::HeaderMap::new();
        headers.insert(http::header::CONTENT_TYPE, http::HeaderValue::from_static(req.content_type));
        if req.path == "/playlist/v2/playlist" || req.path.ends_with("/register-image") {
            // The answers read here: in protobuf
            headers.insert(http::header::ACCEPT, http::HeaderValue::from_static(req.content_type));
        }
        // The user's name isn't for the log
        let shown = if req.path.starts_with("/playlist/v2/user/") { "/playlist/v2/user/…/rootlist/changes" } else { req.path.as_str() };
        if req.idempotent {
            let res = self.post_with_retries(&req.path, headers, req.body.clone(), req.path == "/collection/v2/write");
            match &res {
                Ok(_) => log::info!("[write] POST {shown}: ok"),
                Err(e) => log::warn!("[write] POST {shown}: {e:#}"),
            }
            res
        } else {
            let res = self.post_once(&req.path, headers, req.body.clone())?;
            log::info!("[write] POST {shown}: HTTP {}", res.status);
            answered(shown, res)
        }
    }

    /// Upload a JPEG for a playlist's cover: the token [`register_image`]
    /// takes. The one library request that goes to another host.
    pub fn upload_cover(&self, jpeg: &[u8]) -> Result<String> {
        let res = self.upload_image(jpeg.to_vec())?;
        log::info!("[write] POST image-upload: HTTP {}", res.status);
        upload_token(&answered("image-upload", res)?)
    }
}

/// The body of a write that went well, or what went wrong
fn answered(what: &str, res: super::http::Response) -> Result<Vec<u8>> {
    match res.status {
        200..=299 => Ok(res.body),
        404 | 410 => Err(super::NotFound(what.to_string()).into()),
        409 => Err(super::Conflict.into()),
        429 => Err(super::RateLimited { retry_after: res.retry_after.unwrap_or_default() }.into()),
        s => Err(anyhow!("spclient POST {what}: HTTP {s}")),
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

    fn one_op(body: &[u8]) -> (ListChanges, Op) {
        let changes = ListChanges::parse_from_bytes(body).unwrap();
        assert_eq!((changes.deltas.len(), changes.deltas[0].ops.len()), (1, 1));
        let op = changes.deltas[0].ops[0].clone();
        (changes, op)
    }

    #[test]
    fn a_new_playlist_is_one_op_list_naming_it() {
        let req = playlist_create("Night Drive", "");
        assert_eq!(req.path, "/playlist/v2/playlist");
        assert_eq!(req.content_type, "application/x-protobuf");
        assert!(!req.idempotent, "a retry could make two");
        // OpList 1: Op { 1 kind: 6, 6: { 1: { 1: { 1 name } } } }
        let mut want = vec![0x0a, 21, 0x08, 6, 0x32, 17, 0x0a, 15, 0x0a, 13, 0x0a, 11];
        want.extend(b"Night Drive");
        assert_eq!(req.body, want);
        let ops = OpList::parse_from_bytes(&playlist_create("A", "Late.").body).unwrap();
        let values = &ops.ops[0].update_list_attributes.new_attributes.values;
        assert_eq!((values.name(), values.description()), ("A", "Late."));
    }

    #[test]
    fn the_answer_to_a_new_playlist() {
        let mut reply = CreateListReply::new();
        reply.set_uri("spotify:playlist:1k9".into());
        reply.set_revision(vec![0, 1, 0xab]);
        assert_eq!(created(&reply.write_to_bytes().unwrap()).unwrap(), ("spotify:playlist:1k9".into(), "0001ab".into()));
        reply.set_uri("spotify:user:x".into());
        assert!(created(&reply.write_to_bytes().unwrap()).is_err());
        assert!(created(b"").is_err());
    }

    #[test]
    fn a_new_playlist_goes_first_in_the_library() {
        let req = rootlist_add("someone", "spotify:playlist:p1", 77);
        assert_eq!(req.path, "/playlist/v2/user/someone/rootlist/changes");
        assert!(!req.idempotent);
        let (changes, op) = one_op(&req.body);
        assert!(!changes.has_base_revision());
        assert_eq!(op.kind(), op::Kind::ADD);
        assert!(op.add.add_first() && !op.add.has_add_last() && !op.add.has_from_index());
        assert_eq!((op.add.items[0].uri(), op.add.items[0].attributes.timestamp()), ("spotify:playlist:p1", 77));
    }

    #[test]
    fn deleting_names_the_playlist_and_never_an_index() {
        let req = rootlist_remove("someone", "spotify:playlist:p1", 77);
        assert_eq!(req.path, "/playlist/v2/user/someone/rootlist/changes");
        let (_, op) = one_op(&req.body);
        assert_eq!(op.kind(), op::Kind::REM);
        assert!(op.rem.items_as_key());
        assert!(!op.rem.has_from_index() && !op.rem.has_length());
        assert_eq!(op.rem.items.iter().map(|i| i.uri()).collect::<Vec<_>>(), vec!["spotify:playlist:p1"]);
    }

    #[test]
    fn details_carry_only_what_changed() {
        let edit = |name: Option<&str>, description: Option<&str>| {
            let e = PlaylistEdit { name: name.map(Into::into), description: description.map(Into::into) };
            let req = playlist_edit("spotify:playlist:p1", &e, 5);
            assert_eq!(req.path, "/playlist/v2/playlist/p1/changes");
            let (_, op) = one_op(&req.body);
            assert_eq!(op.kind(), op::Kind::UPDATE_LIST_ATTRIBUTES);
            op.update_list_attributes.new_attributes.clone().unwrap()
        };
        let named = edit(Some("New"), None);
        assert_eq!(named.values.name(), "New");
        assert!(!named.values.has_description() && !named.values.has_picture() && named.no_value.is_empty(), "a rename leaves the description be");
        let described = edit(None, Some("Words"));
        assert!(!described.values.has_name());
        assert_eq!(described.values.description(), "Words");
        // Emptied: cleared, not set to ""
        let cleared = edit(None, Some(""));
        assert!(!cleared.values.has_description());
        assert_eq!(cleared.no_value[0].enum_value().unwrap(), ListAttributeKind::LIST_DESCRIPTION);
    }

    #[test]
    fn a_cover_is_registered_then_set() {
        assert_eq!(upload_token(br#"{"uploadToken":"tok"}"#).unwrap(), "tok");
        assert!(upload_token(br#"{"error":"no"}"#).is_err());
        let req = register_image("spotify:playlist:p1", "tok");
        assert_eq!(req.path, "/playlist/v2/playlist/p1/register-image");
        assert_eq!(req.content_type, "application/protobuf");
        assert_eq!(req.body, b"\x0a\x03tok");
        let id: Vec<u8> = (0..20).collect();
        let mut reply = RegisterPlaylistImageResponse::new();
        reply.set_picture(id.clone());
        assert_eq!(registered(&reply.write_to_bytes().unwrap()).unwrap(), id);
        reply.set_picture(crate::api::metadata::hex(&id).into_bytes());
        assert_eq!(registered(&reply.write_to_bytes().unwrap()).unwrap(), id, "hex reads the same");
        reply.set_picture(vec![1, 2]);
        assert!(registered(&reply.write_to_bytes().unwrap()).is_err());
        let (_, op) = one_op(&playlist_picture("spotify:playlist:p1", id.clone(), 5).body);
        let new = &op.update_list_attributes.new_attributes;
        assert_eq!(new.values.picture(), id);
        assert!(!new.values.has_name() && !new.values.has_description());
    }

    /// What Spotify would make of `ops`, counting `to_index` in the list
    /// before (`true`) or after the rows are taken out
    fn applied(n: usize, ops: &[MoveOp], before: bool) -> Vec<usize> {
        let mut list: Vec<usize> = (0..n).collect();
        for m in ops {
            let rows: Vec<usize> = list.drain(m.from..m.from + m.len).collect();
            let to = if before && m.to > m.from { m.to - m.len } else { m.to };
            list.splice(to..to, rows);
        }
        list
    }

    #[test]
    fn moves_reach_the_order_however_spotify_counts() {
        let orders: Vec<Vec<usize>> = vec![
            vec![0, 1, 2, 3, 4, 5],
            vec![3, 0, 1, 2, 4, 5],
            vec![1, 2, 3, 4, 5, 0],
            vec![0, 2, 5, 1, 3, 4],
            vec![1, 3, 4, 0, 2, 5],
            vec![5, 4, 3, 2, 1, 0],
        ];
        for order in orders {
            let ops = move_ops(&order);
            assert!(ops.iter().all(|m| m.to < m.from && m.len > 0), "only ever up: {ops:?}");
            assert_eq!(applied(6, &ops, true), order);
            assert_eq!(applied(6, &ops, false), order);
        }
        assert!(move_ops(&[0, 1, 2]).is_empty(), "nothing moved, nothing sent");
        // One song up; one down past five; three picked, brought together
        assert_eq!(move_ops(&[3, 0, 1, 2]), vec![MoveOp { from: 3, len: 1, to: 0 }]);
        assert_eq!(move_ops(&[1, 2, 3, 4, 5, 0]), vec![MoveOp { from: 1, len: 5, to: 0 }]);
        assert_eq!(move_ops(&[1, 4, 6, 0, 2, 3, 5]), vec![
            MoveOp { from: 1, len: 1, to: 0 },
            MoveOp { from: 4, len: 1, to: 1 },
            MoveOp { from: 6, len: 1, to: 2 },
        ]);
    }

    #[test]
    fn a_reorder_sends_its_moves_in_order_against_the_revision() {
        let req = playlist_move("spotify:playlist:p1", vec![9, 9], &move_ops(&[1, 4, 0, 2, 3]), 5);
        assert_eq!(req.path, "/playlist/v2/playlist/p1/changes");
        assert!(!req.idempotent);
        let changes = ListChanges::parse_from_bytes(&req.body).unwrap();
        assert_eq!(changes.base_revision(), [9, 9]);
        let ops: Vec<_> = changes.deltas[0].ops.iter().map(|o| (o.kind(), o.mov.from_index(), o.mov.length(), o.mov.to_index())).collect();
        assert_eq!(ops, vec![(op::Kind::MOV, 1, 1, 0), (op::Kind::MOV, 4, 1, 1)]);
    }

    #[test]
    fn writes_go_to_the_library_and_nowhere_else() {
        for ok in ["/collection/v2/write", "/playlist/v2/playlist", "/playlist/v2/playlist/p1/changes", "/playlist/v2/playlist/p1/register-image", "/playlist/v2/user/me/rootlist/changes"] {
            assert!(writable(ok), "{ok}");
        }
        for no in ["/connect-state/v1/x", "/playlist/v2/playlist/p1", "/playlist/v2/playlist//changes", "/playlist/v2/user/me/rootlist", "/playlist/v2/playlist/p1/x/changes"] {
            assert!(!writable(no), "{no}");
        }
    }
}
