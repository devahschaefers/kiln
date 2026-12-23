//! The owner's playlists ("rootlist") and playlist contents, from spclient's
//! playlist service (`/playlist/v2/...`, protobuf `SelectedListContent`), the
//! same one librespot and the official clients use.

use super::metadata::{hex, IMAGE_BASE};
use super::spclient::Spclient;
use crate::model::*;
use anyhow::Result;
use librespot_protocol::playlist4_external::{ListAttributes, SelectedListContent};
use protobuf::Message;

/// Rootlist entries per request
const ROOTLIST_PAGE: usize = 200;
/// Playlist items per request when a playlist comes back truncated
const ITEMS_PAGE: usize = 500;

/// One playlist in the owner's library list
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RootEntry {
    pub playlist: Playlist,
    /// The owner's username (Spotify id)
    pub owner_id: String,
    /// Changes whenever the playlist does (hex); for incremental sync
    pub revision: String,
    /// The folders it sits in, outermost first
    pub folders: Vec<String>,
}

/// One item of a playlist, with when and by whom it was added
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlaylistItemRef {
    pub uri: String,
    /// Seconds since 1970 (0 when unknown)
    pub added_at: i64,
    pub added_by: String,
}

/// A playlist's own fields and its items, before track metadata
#[derive(Clone, Debug, Default)]
pub struct PlaylistContents {
    pub playlist: Playlist,
    pub owner_id: String,
    pub revision: String,
    pub items: Vec<PlaylistItemRef>,
}

/// A playlist's cover: its own picture, Spotify's rendered sizes, or none
/// (the caller can make a mosaic from the first covers)
pub fn playlist_art(attrs: &ListAttributes) -> Art {
    let mut urls: Vec<(String, u32)> = attrs
        .picture_size
        .iter()
        .filter(|p| !p.url().is_empty())
        .map(|p| {
            let width = match p.target_name() {
                "small" => 60,
                "default" => 300,
                "large" => 640,
                "xlarge" => 1000,
                _ => 0,
            };
            (p.url().to_string(), width)
        })
        .collect();
    if urls.is_empty() && !attrs.picture().is_empty() {
        urls.push((format!("{IMAGE_BASE}{}", hex(attrs.picture())), 0));
    }
    urls.sort_by_key(|u| std::cmp::Reverse(u.1));
    if urls.is_empty() {
        Art::None
    } else {
        Art::Urls(urls)
    }
}

/// A mosaic of the first four distinct album covers, as Spotify draws one
/// for a playlist without its own picture
pub fn mosaic(tracks: &[Track]) -> Art {
    let mut ids: Vec<&str> = Vec::new();
    for t in tracks {
        // Cover URLs end in a 40-hex image id
        if let Some(id) = t.album.art.url_for(300).and_then(|u| u.strip_prefix(IMAGE_BASE)) {
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        if ids.len() == 4 {
            break;
        }
    }
    match ids.len() {
        0 => Art::None,
        1..=3 => tracks.iter().find_map(|t| Some(t.album.art.clone()).filter(|a| !a.is_none())).unwrap_or_default(),
        _ => {
            let joined = ids.concat();
            Art::Urls([640u32, 300, 60].iter().map(|w| (format!("https://mosaic.scdn.co/{w}/{joined}"), *w)).collect())
        }
    }
}

fn display_owner(owner_id: &str) -> String {
    match owner_id {
        "spotify" => "Spotify".into(),
        other => other.to_string(),
    }
}

/// The rootlist's entries, flattened, with folder names
pub fn parse_rootlist(content: &SelectedListContent, folders: &mut Vec<String>, out: &mut Vec<RootEntry>) {
    let Some(contents) = content.contents.as_ref() else { return };
    for (i, item) in contents.items.iter().enumerate() {
        let uri = item.uri();
        if let Some(rest) = uri.strip_prefix("spotify:start-group:") {
            // spotify:start-group:<id>:<name, URL-encoded>
            let name = rest.split_once(':').map(|(_, n)| super::metadata::url_decode(n)).unwrap_or_default();
            folders.push(name);
            continue;
        }
        if uri.starts_with("spotify:end-group:") {
            folders.pop();
            continue;
        }
        if !uri.starts_with("spotify:playlist:") {
            continue;
        }
        let meta = contents.meta_items.get(i);
        let attrs = meta.and_then(|m| m.attributes.as_ref());
        let owner_id = meta.map(|m| m.owner_username().to_string()).unwrap_or_default();
        out.push(RootEntry {
            playlist: Playlist {
                uri: uri.to_string(),
                name: attrs.map(|a| a.name().to_string()).unwrap_or_default(),
                owner: display_owner(&owner_id),
                description: attrs.map(|a| a.description().to_string()).unwrap_or_default(),
                art: attrs.map(playlist_art).unwrap_or_default(),
                track_count: meta.map(|m| m.length().max(0) as u32).unwrap_or(0),
                tracks: Vec::new(),
                editable: attrs.is_some_and(|a| a.collaborative()),
                owned: false,
                folders: folders.clone(),
            },
            owner_id,
            revision: meta.map(|m| hex(m.revision())).unwrap_or_default(),
            folders: folders.clone(),
        });
    }
}

pub fn parse_playlist(uri: &str, content: &SelectedListContent) -> PlaylistContents {
    let attrs = content.attributes.as_ref();
    let owner_id = content.owner_username().to_string();
    let items: Vec<PlaylistItemRef> = content
        .contents
        .as_ref()
        .map(|c| {
            c.items
                .iter()
                .map(|i| {
                    let a = i.attributes.as_ref();
                    PlaylistItemRef {
                        uri: i.uri().to_string(),
                        // Milliseconds in the protobuf
                        added_at: a.map(|a| a.timestamp() / 1000).unwrap_or(0),
                        added_by: a.map(|a| a.added_by().to_string()).unwrap_or_default(),
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    PlaylistContents {
        playlist: Playlist {
            uri: uri.to_string(),
            name: attrs.map(|a| a.name().to_string()).unwrap_or_default(),
            owner: display_owner(&owner_id),
            description: attrs.map(|a| a.description().to_string()).unwrap_or_default(),
            art: attrs.map(playlist_art).unwrap_or_default(),
            track_count: content.length().max(items.len() as i32) as u32,
            tracks: Vec::new(),
            editable: attrs.is_some_and(|a| a.collaborative()),
            owned: false,
            folders: Vec::new(),
        },
        owner_id,
        revision: hex(content.revision()),
        items,
    }
}

impl Spclient {
    /// The owner's playlists in their library order (folders flattened)
    pub fn rootlist(&self) -> Result<Vec<RootEntry>> {
        let user = self.session().username();
        let mut out = Vec::new();
        let mut folders = Vec::new();
        let mut from = 0;
        loop {
            let endpoint = format!(
                "/playlist/v2/user/{user}/rootlist?decorate=revision,attributes,length,owner&from={from}&length={ROOTLIST_PAGE}"
            );
            let bytes = self.get(&endpoint, false)?;
            let content = SelectedListContent::parse_from_bytes(&bytes)?;
            let got = content.contents.as_ref().map(|c| c.items.len()).unwrap_or(0);
            parse_rootlist(&content, &mut folders, &mut out);
            let truncated = content.contents.as_ref().is_some_and(|c| c.truncated());
            if !truncated || got == 0 {
                break;
            }
            from += got;
        }
        Ok(out)
    }

    /// A playlist's attributes and its first `n` items (one request)
    pub fn playlist_head(&self, uri: &str, n: usize) -> Result<PlaylistContents> {
        let id = uri_id(uri);
        let bytes = self.get(&format!("/playlist/v2/playlist/{id}?from=0&length={n}"), false)?;
        let mut out = parse_playlist(uri, &SelectedListContent::parse_from_bytes(&bytes)?);
        out.items.truncate(n);
        Ok(out)
    }

    /// A playlist's attributes and all of its items
    pub fn playlist_contents(&self, uri: &str) -> Result<PlaylistContents> {
        let id = uri_id(uri);
        let bytes = self.get(&format!("/playlist/v2/playlist/{id}"), false)?;
        let content = SelectedListContent::parse_from_bytes(&bytes)?;
        let mut out = parse_playlist(uri, &content);
        // Long playlists can come back in parts
        let mut truncated = content.contents.as_ref().is_some_and(|c| c.truncated());
        while truncated && out.items.len() < out.playlist.track_count as usize {
            let from = out.items.len();
            let bytes = self.get(&format!("/playlist/v2/playlist/{id}?from={from}&length={ITEMS_PAGE}"), false)?;
            let more = SelectedListContent::parse_from_bytes(&bytes)?;
            let page = parse_playlist(uri, &more);
            if page.items.is_empty() {
                break;
            }
            out.items.extend(page.items);
            truncated = more.contents.as_ref().is_some_and(|c| c.truncated());
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use librespot_protocol::playlist4_external::{Item, ItemAttributes, ListItems, MetaItem, PictureSize};

    fn meta(name: &str, owner: &str, length: i32) -> MetaItem {
        let mut attrs = ListAttributes::new();
        attrs.set_name(name.into());
        let mut m = MetaItem::new();
        m.attributes = Some(attrs).into();
        m.set_owner_username(owner.into());
        m.set_length(length);
        m.set_revision(vec![1, 2]);
        m
    }

    fn item(uri: &str) -> Item {
        let mut i = Item::new();
        i.set_uri(uri.into());
        i
    }

    #[test]
    fn rootlist_with_folders() {
        let mut items = ListItems::new();
        items.items = vec![
            item("spotify:playlist:aaa"),
            item("spotify:start-group:f1:Road+Trips"),
            item("spotify:playlist:bbb"),
            item("spotify:end-group:f1"),
            item("spotify:playlist:ccc"),
        ];
        items.meta_items = vec![
            meta("One", "me", 10),
            MetaItem::new(),
            meta("Two", "spotify", 50),
            MetaItem::new(),
            meta("Three", "me", 0),
        ];
        let mut content = SelectedListContent::new();
        content.contents = Some(items).into();
        let mut out = Vec::new();
        parse_rootlist(&content, &mut Vec::new(), &mut out);
        assert_eq!(out.len(), 3);
        assert_eq!(out[0].playlist.name, "One");
        assert_eq!(out[0].playlist.track_count, 10);
        assert_eq!(out[0].revision, "0102");
        assert!(out[0].folders.is_empty());
        assert_eq!(out[1].folders, vec!["Road Trips".to_string()]);
        assert_eq!(out[1].playlist.folders, out[1].folders, "the playlist itself knows its folders");
        assert_eq!(out[1].playlist.owner, "Spotify");
        assert!(out[2].folders.is_empty());
    }

    #[test]
    fn playlist_items_and_art() {
        let mut attrs = ListAttributes::new();
        attrs.set_name("Mix".into());
        let mut large = PictureSize::new();
        large.set_target_name("large".into());
        large.set_url("https://example.invalid/large".into());
        let mut small = PictureSize::new();
        small.set_target_name("small".into());
        small.set_url("https://example.invalid/small".into());
        attrs.picture_size = vec![small, large];
        let mut a = ItemAttributes::new();
        a.set_timestamp(1_700_000_000_123);
        a.set_added_by("someone".into());
        let mut i = item("spotify:track:t1");
        i.attributes = Some(a).into();
        let mut items = ListItems::new();
        items.items = vec![i, item("spotify:episode:e1")];
        let mut content = SelectedListContent::new();
        content.attributes = Some(attrs).into();
        content.contents = Some(items).into();
        content.set_owner_username("spotify".into());
        let p = parse_playlist("spotify:playlist:x", &content);
        assert_eq!(p.playlist.name, "Mix");
        assert_eq!(p.items.len(), 2);
        assert_eq!(p.items[0].added_at, 1_700_000_000);
        assert_eq!(p.items[0].added_by, "someone");
        assert_eq!(p.playlist.art.url_for(64), Some("https://example.invalid/large"));
        assert_eq!(p.playlist.art.url_for(40), Some("https://example.invalid/small"));
    }

    #[test]
    fn mosaic_of_four_covers() {
        let t = |id: &str| Track {
            uri: format!("spotify:track:{id}"),
            name: id.into(),
            artists: vec![],
            album: AlbumRef {
                uri: String::new(),
                name: String::new(),
                art: Art::Urls(vec![(format!("{IMAGE_BASE}{id}"), 300)]),
                artists: vec![],
            },
            duration_ms: 0,
            explicit: false,
            track_number: 1,
            disc_number: 1,
            playable: true,
        };
        let tracks = vec![t("a1"), t("a1"), t("b2"), t("c3"), t("d4"), t("e5")];
        assert_eq!(mosaic(&tracks).url_for(300), Some("https://mosaic.scdn.co/300/a1b2c3d4"));
        assert_eq!(mosaic(&tracks[..2]).url_for(300), Some(format!("{IMAGE_BASE}a1").as_str()));
        assert!(mosaic(&[]).is_none());
    }
}
