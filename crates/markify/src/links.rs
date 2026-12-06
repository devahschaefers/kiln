//! Artist and album names as links to their pages, wherever a track shows
//! them: the track rows, the queue, the bar and Now Playing. A name without
//! a page (a local file's) stays plain text.

use crate::app::{MarkifyApp, Route};
use gpui_kit::{Context, ElementId, SharedString};
use hearth::link::{link_text, LinkText};
use markify_core::{uri_kind, AlbumRef, ArtistRef, UriKind};
use std::ops::Range;
use std::rc::Rc;

/// The artist's page, if it has one
pub fn artist_route(a: &ArtistRef) -> Option<Route> {
    (uri_kind(&a.uri) == UriKind::Artist).then(|| Route::Artist(a.uri.clone()))
}

/// The album's page, if it has one
pub fn album_route(a: &AlbumRef) -> Option<Route> {
    (uri_kind(&a.uri) == UriKind::Album).then(|| Route::Album(a.uri.clone()))
}

/// A line of names and the pages its links open: `ranges[i]` opens `routes[i]`
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Linked {
    pub text: SharedString,
    pub ranges: Vec<Range<usize>>,
    pub routes: Vec<Route>,
}

impl Linked {
    /// "A, B" after `prefix` ("with " on an album's own page), the same text
    /// as `artist_names`, each artist with a page its own link
    pub fn artists<'a>(prefix: &str, artists: impl IntoIterator<Item = &'a ArtistRef>) -> Linked {
        let mut text = String::from(prefix);
        let (mut ranges, mut routes) = (Vec::new(), Vec::new());
        for (i, a) in artists.into_iter().enumerate() {
            if i > 0 {
                text.push_str(", ");
            }
            let start = text.len();
            text.push_str(&a.name);
            if let Some(route) = artist_route(a).filter(|_| !a.name.is_empty()) {
                ranges.push(start..text.len());
                routes.push(route);
            }
        }
        Linked { text: text.into(), ranges, routes }
    }

    /// The album's name, all of it a link when the album has a page
    pub fn album(album: &AlbumRef) -> Linked {
        let text: SharedString = album.name.clone().into();
        match album_route(album).filter(|_| !text.is_empty()) {
            Some(route) => Linked { ranges: std::iter::once(0..text.len()).collect(), routes: vec![route], text },
            None => Linked { text, ..Default::default() },
        }
    }

    /// The route the link at byte `ix` opens
    #[cfg(test)]
    pub fn route_at(&self, ix: usize) -> Option<&Route> {
        hearth::link::link_index(&self.ranges, ix).map(|i| &self.routes[i])
    }
}

impl MarkifyApp {
    /// What following one of `routes` does: Now Playing (and the lyrics)
    /// close, and the page opens through the history, so ⌘[ comes back
    pub fn on_link(routes: Vec<Route>, cx: &mut Context<Self>) -> hearth::link::OnLink {
        let app = cx.entity().downgrade();
        Rc::new(move |i, window, cx| {
            let Some(route) = routes.get(i).cloned() else { return };
            app.update(cx, |this, cx| {
                if this.now_playing_open(cx) {
                    this.close_now_playing(window, cx);
                }
                this.navigate(route, cx);
            })
            .ok();
        })
    }

    /// The pointer moving over links to `routes`: an artist's page is
    /// fetched if it rests on their name (see `prefetch`)
    pub fn on_link_hover(routes: Vec<Route>, cx: &mut Context<Self>) -> hearth::link::OnHoverLink {
        let app = cx.entity().downgrade();
        Rc::new(move |from, to, _window, cx| {
            let artist = |i: Option<usize>| match i.and_then(|i| routes.get(i)) {
                Some(Route::Artist(uri)) => Some(uri.clone()),
                _ => None,
            };
            let (left, entered) = (artist(from), artist(to));
            if left.is_none() && entered.is_none() {
                return;
            }
            app.update(cx, |this, cx| {
                if let Some(uri) = left {
                    this.artist_hover(&uri, false, cx);
                }
                if let Some(uri) = entered {
                    this.artist_hover(&uri, true, cx);
                }
            })
            .ok();
        })
    }

    /// `line` as text whose links open their pages, brightening to `hover`
    pub fn link_line(id: impl Into<ElementId>, line: Linked, hover: u32, cx: &mut Context<Self>) -> LinkText {
        let text = link_text(id, line.text).hover(hover);
        if line.ranges.is_empty() {
            return text;
        }
        let on_hover = Self::on_link_hover(line.routes.clone(), cx);
        text.links(line.ranges, Self::on_link(line.routes, cx)).on_hover_link(on_hover)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use markify_core::Art;

    fn artist(name: &str, uri: &str) -> ArtistRef {
        ArtistRef { uri: uri.into(), name: name.into() }
    }

    #[test]
    fn each_artist_is_its_own_link() {
        let a = artist("Franz Ferdinand", "spotify:artist:aaa");
        let b = artist("SZA", "spotify:artist:bbb");
        let line = Linked::artists("", [&a, &b]);
        assert_eq!(line.text, "Franz Ferdinand, SZA");
        assert_eq!(line.ranges, vec![0..15, 17..20]);
        assert_eq!(line.route_at(0), Some(&Route::Artist("spotify:artist:aaa".into())));
        assert_eq!(line.route_at(14), Some(&Route::Artist("spotify:artist:aaa".into())));
        assert_eq!(line.route_at(15), None, "the comma isn't a link");
        assert_eq!(line.route_at(16), None, "nor the space");
        assert_eq!(line.route_at(17), Some(&Route::Artist("spotify:artist:bbb".into())));
    }

    #[test]
    fn the_text_matches_artist_names() {
        let f = markify_core::fixture::Fixture::generate(1);
        let t = f.tracks().find(|t| t.artists.len() > 1).expect("a song with features");
        assert_eq!(Linked::artists("", &t.artists).text, t.artist_names());
        assert_eq!(Linked::artists("", &t.artists).routes.len(), t.artists.len());
    }

    #[test]
    fn a_prefix_shifts_the_links() {
        let a = artist("Bee", "spotify:artist:b");
        let line = Linked::artists("with ", [&a]);
        assert_eq!(line.text, "with Bee");
        assert_eq!(line.ranges, vec![5..8]);
        assert_eq!(line.route_at(2), None);
        assert_eq!(line.route_at(5), Some(&Route::Artist("spotify:artist:b".into())));
    }

    #[test]
    fn names_without_a_page_stay_plain() {
        // A local file's artist and album have no uri
        let local = artist("The Band", "");
        let real = artist("Someone", "spotify:artist:s");
        let line = Linked::artists("", [&local, &real]);
        assert_eq!(line.text, "The Band, Someone");
        assert_eq!(line.ranges, vec![10..17]);
        assert_eq!(line.routes, vec![Route::Artist("spotify:artist:s".into())]);
        assert_eq!(artist_route(&artist("X", "spotify:album:x")), None);

        let album = AlbumRef { uri: String::new(), name: "An Album".into(), art: Art::None, artists: Vec::new() };
        assert_eq!(Linked::album(&album).ranges, Vec::<Range<usize>>::new());
        assert_eq!(Linked::album(&album).text, "An Album");
    }

    #[test]
    fn the_album_links_to_its_page() {
        let album = AlbumRef { uri: "spotify:album:zehn".into(), name: "zehnvonzehn".into(), art: Art::None, artists: Vec::new() };
        let line = Linked::album(&album);
        assert_eq!(line.ranges, vec![0..11]);
        assert_eq!(line.route_at(4), Some(&Route::Album("spotify:album:zehn".into())));
    }
}
