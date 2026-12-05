//! Which library and which player this run gets: the fixture library with a
//! silent simulated player (`MARKIFY_FIXTURE=1`), or the owner's account.

use markify_core::player::{Backend, EventSink, SimBackend};
use markify_core::{fixture::Fixture, Source};
use std::sync::Arc;

pub type MakeBackend = Box<dyn FnOnce(EventSink) -> Box<dyn Backend> + Send>;

pub enum Mode {
    Fixture,
    Live,
    /// No account: the reason, shown on the empty pages
    SignedOut(String),
}

pub struct Start {
    pub mode: Mode,
    pub source: Arc<dyn Source>,
    pub make_backend: MakeBackend,
}

pub fn fixture_requested() -> bool {
    std::env::var("MARKIFY_FIXTURE").is_ok_and(|v| !v.is_empty() && v != "0")
}

pub fn start() -> Start {
    if fixture_requested() {
        return Start {
            mode: Mode::Fixture,
            source: Arc::new(Fixture::generate(1)),
            make_backend: Box::new(|sink| Box::new(SimBackend::new(sink))),
        };
    }
    Start {
        mode: Mode::SignedOut("Markify isn't connected to Spotify yet.".into()),
        source: Arc::new(Empty),
        make_backend: Box::new(|sink| Box::new(SimBackend::new(sink))),
    }
}

/// The library of a signed-out run
struct Empty;

impl Source for Empty {
    fn me(&self) -> anyhow::Result<markify_core::User> {
        anyhow::bail!("not signed in")
    }
    fn playlists(&self) -> anyhow::Result<Vec<markify_core::Playlist>> {
        Ok(Vec::new())
    }
    fn saved_albums(&self) -> anyhow::Result<Vec<markify_core::Album>> {
        Ok(Vec::new())
    }
    fn followed_artists(&self) -> anyhow::Result<Vec<markify_core::Artist>> {
        Ok(Vec::new())
    }
    fn recently_played(&self) -> anyhow::Result<Vec<markify_core::Track>> {
        Ok(Vec::new())
    }
    fn playlist(&self, _: &str) -> anyhow::Result<markify_core::Playlist> {
        anyhow::bail!("not signed in")
    }
    fn album(&self, _: &str) -> anyhow::Result<markify_core::Album> {
        anyhow::bail!("not signed in")
    }
    fn artist(&self, _: &str) -> anyhow::Result<markify_core::ArtistPage> {
        anyhow::bail!("not signed in")
    }
    fn search(&self, query: &str) -> anyhow::Result<markify_core::SearchResults> {
        Ok(markify_core::SearchResults { query: query.into(), ..Default::default() })
    }
}
