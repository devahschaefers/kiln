//! The owner's collection as the official clients page through it:
//! `POST /collection/v2/paging` on spclient, with a `PageRequest` protobuf
//! (`collection2v2.proto` in librespot-protocol's sources, not compiled into
//! the crate, so the two small messages are encoded by hand here).
//!
//! Sets: `collection` holds Liked Songs (track URIs) and saved albums (album
//! URIs) together, `artist` the followed artists. Each item carries the time
//! it was added (seconds since 1970).

use super::proto::{Reader, Writer};
use super::spclient::{ReadEndpoint, Spclient};
use anyhow::Result;

/// Liked Songs and saved albums
pub const SET_COLLECTION: &str = "collection";
/// Followed artists
pub const SET_ARTISTS: &str = "artist";

/// Items per page (the official clients ask for 300)
pub const PAGE_SIZE: i32 = 300;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CollectionItem {
    pub uri: String,
    /// Seconds since 1970
    pub added_at: i64,
    pub is_removed: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CollectionPage {
    pub items: Vec<CollectionItem>,
    /// Empty on the last page
    pub next_page_token: String,
    /// Hand back to ask what changed since (delta sync)
    pub sync_token: String,
}

pub fn encode_page_request(username: &str, set: &str, token: &str, limit: i32) -> Vec<u8> {
    let mut w = Writer::default();
    w.string(1, username);
    w.string(2, set);
    if !token.is_empty() {
        w.string(3, token);
    }
    w.varint(4, limit as u64);
    w.finish()
}

pub fn decode_page_response(bytes: &[u8]) -> Result<CollectionPage> {
    let mut page = CollectionPage::default();
    let mut r = Reader::new(bytes);
    while let Some((field, value)) = r.next()? {
        match field {
            1 => {
                let mut item = CollectionItem { uri: String::new(), added_at: 0, is_removed: false };
                let mut ir = Reader::new(value.bytes()?);
                while let Some((f, v)) = ir.next()? {
                    match f {
                        1 => item.uri = v.string()?,
                        2 => item.added_at = v.varint()? as i32 as i64,
                        3 => item.is_removed = v.varint()? != 0,
                        _ => {}
                    }
                }
                page.items.push(item);
            }
            2 => page.next_page_token = value.string()?,
            3 => page.sync_token = value.string()?,
            _ => {}
        }
    }
    Ok(page)
}

impl Spclient {
    /// One page of a collection set
    pub fn collection_page(&self, set: &str, token: &str, limit: i32) -> Result<CollectionPage> {
        let username = self.session().username();
        let body = encode_page_request(&username, set, token, limit);
        let bytes = self.query(ReadEndpoint::CollectionPage, body)?;
        decode_page_response(&bytes)
    }

    /// A whole collection set, newest first, without removed items
    pub fn collection(&self, set: &str) -> Result<Vec<CollectionItem>> {
        let mut out = Vec::new();
        let mut token = String::new();
        loop {
            let page = self.collection_page(set, &token, PAGE_SIZE)?;
            out.extend(page.items.into_iter().filter(|i| !i.is_removed));
            if page.next_page_token.is_empty() || page.next_page_token == token {
                break;
            }
            token = page.next_page_token;
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_request_round_trip() {
        let bytes = encode_page_request("someone", SET_COLLECTION, "", 300);
        let mut r = Reader::new(&bytes);
        let mut fields = Vec::new();
        while let Some((f, v)) = r.next().unwrap() {
            fields.push((f, if f == 4 { v.varint().unwrap().to_string() } else { v.string().unwrap() }));
        }
        assert_eq!(fields, vec![(1, "someone".into()), (2, "collection".into()), (4, "300".into())]);
    }

    #[test]
    fn decodes_a_page() {
        let mut item = Writer::default();
        item.string(1, "spotify:track:abc");
        item.varint(2, 1_700_000_000);
        let mut removed = Writer::default();
        removed.string(1, "spotify:album:def");
        removed.varint(3, 1);
        let mut page = Writer::default();
        page.bytes(1, &item.finish());
        page.bytes(1, &removed.finish());
        page.string(2, "next");
        page.string(3, "sync");
        let page = decode_page_response(&page.finish()).unwrap();
        assert_eq!(page.items.len(), 2);
        assert_eq!(
            page.items[0],
            CollectionItem { uri: "spotify:track:abc".into(), added_at: 1_700_000_000, is_removed: false }
        );
        assert!(page.items[1].is_removed);
        assert_eq!(page.next_page_token, "next");
        assert_eq!(page.sync_token, "sync");
    }
}
