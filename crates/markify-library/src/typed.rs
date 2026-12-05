//! [`TypedLibrarySource`]: where sync reads the owner's library from, in the
//! library's own neutral types ([`crate::ingest`]). Any backend fits:
//!
//! - **Spotify's own client endpoints** (what `markify_core::api::Live`
//!   uses): collection pages of URIs with `added_at` behind an opaque cursor,
//!   batched metadata lookups, the rootlist with playlist revisions, playlist
//!   contents as item references. Implement the paging methods without
//!   objects (`item: None`) plus [`TypedLibrarySource::tracks`] /
//!   [`albums`](TypedLibrarySource::albums) /
//!   [`artists`](TypedLibrarySource::artists); sync looks up only URIs it
//!   doesn't already have. See `docs/library-integration.md`.
//! - **The Web API**: [`WebShaped`] adapts any [`LibrarySource`] (e.g.
//!   [`crate::WebApiSource`]). Its pages carry full objects, offsets and totals,
//!   which sync uses for cheap incremental reads and bisection.
//!
//! Every call is read-only and may block; sync runs off the UI thread.

use crate::ingest::*;
use crate::source::{LibrarySource, SourceError, SourceResult};
use crate::time::{parse_timestamp, Millis};

/// Where a page starts
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageAt<'a> {
    /// The first page
    Start,
    /// At this index. Only asked of sources that say they take offsets
    /// ([`SourceCaps::saved_offsets`], [`SourceCaps::item_offsets`]).
    Offset(u32),
    /// The page after the one that returned this [`Page::next`]
    Cursor(&'a str),
    /// What changed since the read that returned this [`Page::sync_token`]:
    /// additions, and removals as entries with `removed: true`. Only asked of
    /// sources with [`SourceCaps::saved_changes`]; return
    /// [`SourceError::Unsupported`] (sync falls back to a full read) or
    /// [`SourceError::NotFound`] (the token expired: a full read too).
    ChangesSince(&'a str),
}

/// One page of a list
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Page<T> {
    /// May be shorter or longer than the `limit` asked for
    pub items: Vec<T>,
    /// Cursor for the next page (passed back as [`PageAt::Cursor`]); `None` on the last page
    pub next: Option<String>,
    /// Items in the whole list, when the source knows
    pub total: Option<u32>,
    /// Pass back as [`PageAt::ChangesSince`] next time (sources that support it;
    /// any page of a full read may carry it, the last one seen wins)
    pub sync_token: Option<String>,
}

impl<T> Page<T> {
    /// A whole list in one page
    pub fn all(items: Vec<T>) -> Self {
        let total = Some(items.len() as u32);
        Page {
            items,
            next: None,
            total,
            sync_token: None,
        }
    }
}

impl<T> Default for Page<T> {
    fn default() -> Self {
        Page {
            items: Vec::new(),
            next: None,
            total: None,
            sync_token: None,
        }
    }
}

/// What a source can do; sync picks its strategy from these
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SourceCaps {
    /// Liked Songs and saved albums take [`PageAt::Offset`] and report totals:
    /// sync can find removals by bisection instead of reading everything
    pub saved_offsets: bool,
    /// Liked Songs and saved albums come newest first: sync stops at the first
    /// entry it already has (otherwise it reads every page, URIs only)
    pub saved_newest_first: bool,
    /// Saved collections answer [`PageAt::ChangesSince`]
    pub saved_changes: bool,
    /// Playlist items and album tracks take [`PageAt::Offset`]
    pub item_offsets: bool,
    /// The most URIs per `tracks` / `albums` / `artists` call
    pub lookup_batch: usize,
}

impl Default for SourceCaps {
    /// A cursor-paged source with batched lookups (Spotify's client endpoints)
    fn default() -> Self {
        SourceCaps {
            saved_offsets: false,
            saved_newest_first: false,
            saved_changes: false,
            item_offsets: false,
            lookup_batch: 200,
        }
    }
}

/// The owner's library, typed and paged. How sync uses it is described in [`crate::sync`].
///
/// Paging: sync asks for [`PageAt::Start`], then passes each page's `next`
/// back as [`PageAt::Cursor`] until it's `None`. `limit` is a hint.
///
/// Entries the source couldn't read (a deleted track) should still be
/// returned with an empty `uri` where the list has offsets, so positions
/// and totals stay right; elsewhere they can be left out.
pub trait TypedLibrarySource {
    fn caps(&self) -> SourceCaps {
        SourceCaps::default()
    }

    fn me(&self) -> SourceResult<Profile>;

    /// Liked Songs (`spotify:track:` and `spotify:local:` URIs)
    fn liked_tracks(&self, at: PageAt<'_>, limit: u32) -> SourceResult<Page<Saved<Track>>>;

    fn saved_albums(&self, at: PageAt<'_>, limit: u32) -> SourceResult<Page<Saved<Album>>>;

    fn followed_artists(&self, at: PageAt<'_>, limit: u32) -> SourceResult<Page<Saved<Artist>>>;

    /// The owner's library playlists in sidebar order, with their revisions
    fn playlists(&self, at: PageAt<'_>, limit: u32) -> SourceResult<Page<Playlist>>;

    /// A playlist's items in order. [`SourceError::NotFound`] /
    /// [`SourceError::Forbidden`] for one Spotify won't serve (sync records it
    /// and moves on).
    fn playlist_items(
        &self,
        playlist_uri: &str,
        at: PageAt<'_>,
        limit: u32,
    ) -> SourceResult<Page<PlaylistItem>>;

    /// Tracks by URI, in any order; unknown ones left out. Local-file URIs may
    /// be answered from the URI itself.
    fn tracks(&self, _uris: &[String]) -> SourceResult<Vec<Track>> {
        Err(SourceError::Unsupported)
    }

    /// Albums by URI. Fill [`Album::tracks`] when it's cheap (it saves a call
    /// per saved album to [`TypedLibrarySource::album_tracks`]).
    fn albums(&self, _uris: &[String]) -> SourceResult<Vec<Album>> {
        Err(SourceError::Unsupported)
    }

    fn artists(&self, _uris: &[String]) -> SourceResult<Vec<Artist>> {
        Err(SourceError::Unsupported)
    }

    /// A saved album's tracks in order, for albums whose [`Album::tracks`]
    /// came back incomplete
    fn album_tracks(
        &self,
        _album_uri: &str,
        _at: PageAt<'_>,
        _limit: u32,
    ) -> SourceResult<Page<Track>> {
        Err(SourceError::Unsupported)
    }

    /// Plays newest first. Plays at or before `after` may be included (sync
    /// skips those); Spotify's client endpoint gives the last track of each
    /// recent context, which is fine.
    fn recently_played(&self, after: Option<Millis>, limit: u32) -> SourceResult<Vec<RecentPlay>>;

    /// Spotify's personalized playlists for the owner (Daily Mixes, Discover
    /// Weekly, …). A source with a real feed should return them with
    /// `personalized: Some(true)`; sync then trusts the feed (and the mix id
    /// ranges) instead of guessing from names.
    fn made_for_you(&self) -> SourceResult<Vec<Playlist>> {
        Err(SourceError::Unsupported)
    }
}

impl<T: TypedLibrarySource + ?Sized> TypedLibrarySource for &T {
    fn caps(&self) -> SourceCaps {
        (**self).caps()
    }
    fn me(&self) -> SourceResult<Profile> {
        (**self).me()
    }
    fn liked_tracks(&self, at: PageAt<'_>, limit: u32) -> SourceResult<Page<Saved<Track>>> {
        (**self).liked_tracks(at, limit)
    }
    fn saved_albums(&self, at: PageAt<'_>, limit: u32) -> SourceResult<Page<Saved<Album>>> {
        (**self).saved_albums(at, limit)
    }
    fn followed_artists(&self, at: PageAt<'_>, limit: u32) -> SourceResult<Page<Saved<Artist>>> {
        (**self).followed_artists(at, limit)
    }
    fn playlists(&self, at: PageAt<'_>, limit: u32) -> SourceResult<Page<Playlist>> {
        (**self).playlists(at, limit)
    }
    fn playlist_items(
        &self,
        uri: &str,
        at: PageAt<'_>,
        limit: u32,
    ) -> SourceResult<Page<PlaylistItem>> {
        (**self).playlist_items(uri, at, limit)
    }
    fn tracks(&self, uris: &[String]) -> SourceResult<Vec<Track>> {
        (**self).tracks(uris)
    }
    fn albums(&self, uris: &[String]) -> SourceResult<Vec<Album>> {
        (**self).albums(uris)
    }
    fn artists(&self, uris: &[String]) -> SourceResult<Vec<Artist>> {
        (**self).artists(uris)
    }
    fn album_tracks(&self, uri: &str, at: PageAt<'_>, limit: u32) -> SourceResult<Page<Track>> {
        (**self).album_tracks(uri, at, limit)
    }
    fn recently_played(&self, after: Option<Millis>, limit: u32) -> SourceResult<Vec<RecentPlay>> {
        (**self).recently_played(after, limit)
    }
    fn made_for_you(&self) -> SourceResult<Vec<Playlist>> {
        (**self).made_for_you()
    }
}

// ---- The Web API, as a typed source ----------------------------------------

/// Any Web-API-shaped [`LibrarySource`] as a [`TypedLibrarySource`]: offsets
/// for `/me/tracks`, `/me/albums`, playlist items and album tracks (cursors
/// are offsets as text), the `after` cursor for followed artists, full
/// objects embedded everywhere.
pub struct WebShaped<S>(pub S);

fn offset(at: PageAt<'_>) -> SourceResult<u32> {
    match at {
        PageAt::Start => Ok(0),
        PageAt::Offset(n) => Ok(n),
        PageAt::Cursor(c) => c
            .parse()
            .map_err(|_| SourceError::Parse(format!("bad cursor {c:?}"))),
        PageAt::ChangesSince(_) => Err(SourceError::Unsupported),
    }
}

fn offset_page<T>(items: Vec<T>, offset: u32, total: u32) -> Page<T> {
    let end = offset + items.len() as u32;
    Page {
        next: (!items.is_empty() && end < total).then(|| end.to_string()),
        items,
        total: Some(total),
        sync_token: None,
    }
}

fn spotify_id(uri: &str) -> &str {
    uri.rsplit(':').next().unwrap_or(uri)
}

impl<S: LibrarySource> TypedLibrarySource for WebShaped<S> {
    fn caps(&self) -> SourceCaps {
        SourceCaps {
            saved_offsets: true,
            saved_newest_first: true,
            saved_changes: false,
            item_offsets: true,
            lookup_batch: 50,
        }
    }

    fn me(&self) -> SourceResult<Profile> {
        let u = self.0.me()?;
        Ok(Profile {
            name: u
                .display_name
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| u.id.clone()),
            id: u.id,
        })
    }

    fn liked_tracks(&self, at: PageAt<'_>, limit: u32) -> SourceResult<Page<Saved<Track>>> {
        let off = offset(at)?;
        let page = self.0.saved_tracks(off, limit)?;
        let items = page
            .items
            .iter()
            .map(|st| {
                let track = st.track.as_ref().and_then(|t| t.to_ingest());
                let at = parse_timestamp(&st.added_at);
                Saved {
                    // A null track (or an unreadable date) still holds its place
                    uri: match (&track, at) {
                        (Some(t), Some(_)) => t.uri.clone(),
                        _ => String::new(),
                    },
                    added_at: at,
                    removed: false,
                    item: track,
                }
            })
            .collect();
        Ok(offset_page(items, off, page.total))
    }

    fn saved_albums(&self, at: PageAt<'_>, limit: u32) -> SourceResult<Page<Saved<Album>>> {
        let off = offset(at)?;
        let page = self.0.saved_albums(off, limit)?;
        let items = page
            .items
            .iter()
            .map(|sa| {
                let album = sa
                    .album
                    .as_ref()
                    .map(Album::from)
                    .filter(|a| !a.uri.is_empty());
                let at = parse_timestamp(&sa.added_at);
                Saved {
                    uri: match (&album, at) {
                        (Some(a), Some(_)) => a.uri.clone(),
                        _ => String::new(),
                    },
                    added_at: at,
                    removed: false,
                    item: album,
                }
            })
            .collect();
        Ok(offset_page(items, off, page.total))
    }

    fn followed_artists(&self, at: PageAt<'_>, limit: u32) -> SourceResult<Page<Saved<Artist>>> {
        let after = match at {
            PageAt::Start => None,
            PageAt::Cursor(c) => Some(c),
            _ => return Err(SourceError::Unsupported),
        };
        let page = self.0.followed_artists(after, limit)?;
        let next = page
            .cursors
            .as_ref()
            .and_then(|c| c.after.clone())
            .filter(|_| page.next.is_some() && !page.items.is_empty());
        Ok(Page {
            items: page
                .items
                .iter()
                .map(|a| {
                    let a = Artist::from(a);
                    Saved::new(a.uri.clone(), None).with(a)
                })
                .collect(),
            next,
            total: page.total,
            sync_token: None,
        })
    }

    fn playlists(&self, at: PageAt<'_>, limit: u32) -> SourceResult<Page<Playlist>> {
        let off = offset(at)?;
        let page = self.0.playlists(off, limit)?;
        let items = page
            .items
            .iter()
            .filter(|p| !p.id.is_empty())
            .map(Playlist::from)
            .collect::<Vec<_>>();
        // Ids-less entries are dropped above, so page on what Spotify sent
        let end = off + page.items.len() as u32;
        Ok(Page {
            items,
            next: (!page.items.is_empty() && end < page.total).then(|| end.to_string()),
            total: Some(page.total),
            sync_token: None,
        })
    }

    fn playlist_items(
        &self,
        playlist_uri: &str,
        at: PageAt<'_>,
        limit: u32,
    ) -> SourceResult<Page<PlaylistItem>> {
        let off = offset(at)?;
        let page = self
            .0
            .playlist_items(spotify_id(playlist_uri), off, limit)?;
        let items = page.items.iter().map(PlaylistItem::from).collect();
        Ok(offset_page(items, off, page.total))
    }

    fn album_tracks(
        &self,
        album_uri: &str,
        at: PageAt<'_>,
        limit: u32,
    ) -> SourceResult<Page<Track>> {
        let off = offset(at)?;
        let page = self.0.album_tracks(spotify_id(album_uri), off, limit)?;
        // Keep the slots of unusable entries so offsets line up
        let items: Vec<Track> = page
            .items
            .iter()
            .map(|t| t.to_ingest().unwrap_or_default())
            .collect();
        Ok(offset_page(items, off, page.total))
    }

    fn recently_played(&self, after: Option<Millis>, limit: u32) -> SourceResult<Vec<RecentPlay>> {
        let page = self.0.recently_played(after, limit)?;
        Ok(page
            .items
            .iter()
            .filter_map(|h| {
                let track = h.track.as_ref()?.to_ingest()?;
                Some(RecentPlay {
                    track_uri: track.uri.clone(),
                    played_at: parse_timestamp(&h.played_at)?,
                    context_uri: h
                        .context
                        .as_ref()
                        .map(|c| c.uri.clone())
                        .filter(|u| !u.is_empty()),
                    track: Some(track),
                })
            })
            .collect())
    }

    fn made_for_you(&self) -> SourceResult<Vec<Playlist>> {
        Ok(self
            .0
            .made_for_you()?
            .iter()
            .filter(|p| !p.id.is_empty())
            .map(|p| Playlist {
                personalized: Some(true),
                ..Playlist::from(p)
            })
            .collect())
    }
}
