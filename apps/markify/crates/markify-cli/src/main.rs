//! Checks Markify's live layer by hand.
//!
//! ```text
//! markify-cli whoami                       account, Premium or not
//! markify-cli library                      counts only (no titles)
//! markify-cli search <query>               the top catalog results
//! markify-cli page <uri> [--warm <uri>] [--twice]
//!                                          an album, artist or playlist page (counts and the first rows);
//!                                          --warm loads another artist first, --twice loads it again
//! markify-cli art <uri> [px]               fetch its cover through the artwork cache (sizes only)
//! markify-cli covers [n]                   covers for the first n playlists without a picture (kinds only)
//! markify-cli artist-covers <uri>         time an artist page's covers through an empty cache
//! markify-cli artist-sample                three followed artists: small, mid and big discography
//! markify-cli pathfinder <op> <json> <out> [warm-artist-uri]
//!                                          one persisted query's raw `data`, written to <out>
//!                                          (after another artist's overview, when given)
//! markify-cli play <uri> [--seconds N]     play silently (null sink) and log player events
//! markify-cli playback setup|status|update set up Spotify Soloist (the owner, once)
//! markify-cli connect watch [--seconds N]  Spotify Connect's cluster, as pushed (read-only)
//! ```
//!
//! Sound only with `MARKIFY_AUDIO=1` (then add `--volume 0..100`; it starts
//! at 0 unless given). Playback never touches the owner's other devices.

use anyhow::{anyhow, bail, Result};
use markify_core::api::Live;
use markify_core::Source;
use std::sync::Arc;
use std::time::{Duration, Instant};

mod connect;
mod play;
mod playback;

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn,librespot=error")).init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Err(e) = run(&args) {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}

fn usage() -> ! {
    eprintln!(
        "usage: markify-cli <whoami | library | search <query> | page <uri> | art <uri> [px] | covers [n] | play <uri> [--seconds N] [--volume 0-100] [--exercise] [--engine E] | playback <setup|status|update> | connect watch [--seconds N]>"
    );
    std::process::exit(2)
}

fn run(args: &[String]) -> Result<()> {
    let Some(cmd) = args.first() else { usage() };
    // Soloist's setup doesn't need the librespot session
    if cmd == "playback" {
        return playback::run(&args[1..]);
    }
    let started = Instant::now();
    let live = Live::connect()?;
    let result = match cmd.as_str() {
        "whoami" => whoami(&live),
        "library" => library(&live),
        "search" => search(&live, &args[1..].join(" ")),
        "page" => {
            let uri = args.get(1).ok_or_else(|| anyhow!("page needs a URI"))?;
            // `--warm <uri>`: load another page first, so connections and
            // tokens are ready as they are in the running app
            if let Some(w) = args.iter().position(|a| a == "--warm").and_then(|i| args.get(i + 1)) {
                let (_, t) = timed("warm-up", || live.artist(w))?;
                println!("(warm-up page {:.0} ms)", t.as_secs_f64() * 1e3);
            }
            page(&live, uri)?;
            if args.iter().any(|a| a == "--twice") {
                page(&live, uri)?;
            }
            Ok(())
        }
        "art" => art(&live, args.get(1).ok_or_else(|| anyhow!("art needs a URI"))?, args.get(2)),
        "covers" => covers(&live, args.get(1).map(|n| n.parse()).transpose()?.unwrap_or(3)),
        "artist-sample" => artist_sample(&live),
        "artist-covers" => artist_covers(&live, args.get(1).ok_or_else(|| anyhow!("artist-covers needs a URI"))?),
        "pathfinder" => match &args[1..] {
            // An artist overview first (connections, tokens), then the timed query
            [op, vars, out, warm] => {
                let warm = serde_json::json!({"uri": warm, "locale": "", "preReleaseV2": false, "includeMusicVideoPreviews": false});
                let (_, t) = timed("warm-up", || live.pathfinder().query("queryArtistOverview", warm))?;
                println!("(warm-up {:.0} ms)", t.as_secs_f64() * 1e3);
                let (data, t) = timed(op, || live.pathfinder().query(op, serde_json::from_str(vars)?))?;
                let bytes = serde_json::to_vec_pretty(&data)?;
                std::fs::write(out, &bytes)?;
                println!("{op}: {} KB in {:.0} ms -> {out}", bytes.len() / 1024, t.as_secs_f64() * 1e3);
                Ok(())
            }
            [op, vars, out] => {
                let (data, t) = timed(op, || live.pathfinder().query(op, serde_json::from_str(vars)?))?;
                let bytes = serde_json::to_vec_pretty(&data)?;
                std::fs::write(out, &bytes)?;
                println!("{op}: {} KB in {:.0} ms -> {out}", bytes.len() / 1024, t.as_secs_f64() * 1e3);
                Ok(())
            }
            _ => usage(),
        },
        "play" => play::run(&live, &args[1..]),
        "connect" => connect::run(&live, &args[1..]),
        _ => usage(),
    };
    live.session().shutdown();
    log::info!("done in {:.1}s", started.elapsed().as_secs_f32());
    result
}

fn whoami(live: &Live) -> Result<()> {
    let me = live.me()?;
    println!("connected:  yes");
    println!("premium:    {}", if live.session().is_premium() { "yes" } else { "no" });
    println!("product:    {}", me.product.as_deref().unwrap_or("?"));
    println!("country:    {}", me.country.as_deref().unwrap_or("?"));
    Ok(())
}

fn timed<T>(what: &str, f: impl FnOnce() -> Result<T>) -> Result<(T, Duration)> {
    let at = Instant::now();
    let v = f().map_err(|e| e.context(what.to_string()))?;
    Ok((v, at.elapsed()))
}

fn library(live: &Live) -> Result<()> {
    let (liked, t) = timed("liked songs", || live.liked_songs())?;
    let local = liked.iter().filter(|s| s.item.uri.starts_with("spotify:local:")).count();
    let unplayable = liked.iter().filter(|s| !s.item.playable).count();
    println!(
        "liked songs:       {:>5}  ({local} local files, {unplayable} not playable here)  {:.1}s",
        liked.len(),
        t.as_secs_f32()
    );
    let dated = liked.iter().filter(|s| s.added_at > 0).count();
    println!("  with added_at:   {dated:>5}");
    let (albums, t) = timed("saved albums", || live.saved_albums_dated())?;
    println!("saved albums:      {:>5}  {:.1}s", albums.len(), t.as_secs_f32());
    let (artists, t) = timed("followed artists", || live.followed_artists_dated())?;
    println!("followed artists:  {:>5}  {:.1}s", artists.len(), t.as_secs_f32());
    let (root, t) = timed("playlists", || live.rootlist())?;
    let me = live.me()?;
    let own = root.iter().filter(|e| e.owner_id == me.id).count();
    let in_folders = root.iter().filter(|e| !e.folders.is_empty()).count();
    let with_art = root.iter().filter(|e| !e.playlist.art.is_none()).count();
    println!(
        "playlists:         {:>5}  ({own} the owner's, {} followed, {in_folders} in folders, {with_art} with art)  {:.1}s",
        root.len(),
        root.len() - own,
        t.as_secs_f32()
    );
    if let Some(first) = root.first() {
        let (p, t) = timed("first playlist", || live.playlist(&first.playlist.uri))?;
        println!("  first playlist:  {:>5} tracks, art: {}  {:.1}s", p.tracks.len(), !p.art.is_none(), t.as_secs_f32());
    }
    let (recent, t) = timed("recently played", || live.recent_contexts())?;
    let mut kinds = std::collections::BTreeMap::new();
    for c in &recent {
        *kinds.entry(c.uri.split(':').nth(1).unwrap_or("?").to_string()).or_insert(0) += 1;
    }
    println!("recently played:   {:>5}  contexts {kinds:?}  {:.1}s", recent.len(), t.as_secs_f32());
    let (tracks, t) = timed("recent tracks", || live.recently_played())?;
    println!("  last tracks:     {:>5}  {:.1}s", tracks.len(), t.as_secs_f32());
    let (mixes, t) = timed("made for you", || live.made_for_you())?;
    let names: Vec<&str> = mixes
        .iter()
        .map(|p| p.name.as_str())
        .filter(|n| n.starts_with("Daily Mix") || *n == "Discover Weekly" || *n == "Release Radar")
        .collect();
    println!(
        "made for you:      {:>5}  (Spotify's generic names among them: {names:?})  {:.1}s",
        mixes.len(),
        t.as_secs_f32()
    );
    if let Some(m) = mixes.first() {
        let (p, t) = timed("first mix", || live.playlist(&m.uri))?;
        println!("  first mix:       {:>5} tracks, art: {}  {:.1}s", p.tracks.len(), !p.art.is_none(), t.as_secs_f32());
    }
    Ok(())
}

fn search(live: &Live, query: &str) -> Result<()> {
    if query.trim().is_empty() {
        bail!("search needs a query");
    }
    let (r, t) = timed("search", || live.search(query))?;
    println!(
        "{} tracks, {} albums, {} artists, {} playlists  ({:.1}s)",
        r.tracks.len(),
        r.albums.len(),
        r.artists.len(),
        r.playlists.len(),
        t.as_secs_f32()
    );
    for tr in r.tracks.iter().take(5) {
        println!("  track   {}  {} — {}  {}", tr.uri, tr.name, tr.artist_names(), mmss(tr.duration_ms));
    }
    for a in r.albums.iter().take(3) {
        println!(
            "  album   {}  {} — {} ({})",
            a.uri,
            a.name,
            a.artist_names(),
            a.year.map(|y| y.to_string()).unwrap_or_default()
        );
    }
    for a in r.artists.iter().take(3) {
        println!("  artist  {}  {}", a.uri, a.name);
    }
    Ok(())
}

fn page(live: &Live, uri: &str) -> Result<()> {
    use markify_core::{uri_kind, UriKind};
    match uri_kind(uri) {
        UriKind::Album => {
            let (a, t) = timed("album", || live.album(uri))?;
            println!(
                "{} — {} ({:?}, {:?}), {} tracks, art: {}  ({:.1}s)",
                a.name,
                a.artist_names(),
                a.kind,
                a.year,
                a.tracks.len(),
                !a.art.is_none(),
                t.as_secs_f32()
            );
            for tr in a.tracks.iter().take(5) {
                println!("  {:>2}. {}  {}", tr.track_number, tr.name, mmss(tr.duration_ms));
            }
        }
        UriKind::Artist => {
            let (p, t) = timed("artist", || live.artist(uri))?;
            println!(
                "{}: {} top tracks, {} albums, {} singles, art: {}  ({:.0} ms)",
                p.artist.name,
                p.top_tracks.len(),
                p.albums.len(),
                p.singles.len(),
                !p.artist.art.is_none(),
                t.as_secs_f64() * 1e3
            );
            for tr in p.top_tracks.iter().take(5) {
                println!("  {}  {}", tr.name, mmss(tr.duration_ms));
            }
        }
        UriKind::Playlist | UriKind::Collection => {
            let (p, t) = timed("playlist", || live.playlist(uri))?;
            println!("playlist: {} tracks, art: {}  ({:.1}s)", p.tracks.len(), !p.art.is_none(), t.as_secs_f32());
        }
        _ => bail!("not an album, artist or playlist URI"),
    }
    Ok(())
}

/// Cover art through the shared cache: cold, then warm (memory), sizes only
fn art(live: &Live, uri: &str, px: Option<&String>) -> Result<()> {
    use markify_core::artwork::{pick, Artwork};
    use markify_core::{uri_kind, UriKind};
    let px: u32 = px.map(|p| p.parse()).transpose()?.unwrap_or(300);
    let art = match uri_kind(uri) {
        UriKind::Album => live.album(uri)?.art,
        UriKind::Artist => live.artist(uri)?.artist.art,
        UriKind::Playlist | UriKind::Collection => live.playlist(uri)?.art,
        UriKind::Track => live.metadata().tracks(&[uri.to_string()])?.remove(0).album.art,
        _ => bail!("no art for {uri}"),
    };
    let url = pick(&art, px).ok_or_else(|| anyhow!("{uri} has no cover"))?.to_string();
    let artwork = Artwork::global();
    let (before, _) = artwork.disk_usage();
    let at = Instant::now();
    let img = artwork.load(&url, px).ok_or_else(|| anyhow!("couldn't fetch or decode the cover"))?;
    let first = at.elapsed();
    let at = Instant::now();
    let again = artwork.load(&url, px).ok_or_else(|| anyhow!("the second load failed"))?;
    let second = at.elapsed();
    let (after, files) = artwork.disk_usage();
    println!(
        "cover for {px}px: {}x{} decoded in {:.0} ms; again {:.2} ms (same image: {})",
        img.width(),
        img.height(),
        first.as_secs_f64() * 1e3,
        second.as_secs_f64() * 1e3,
        Arc::ptr_eq(&img, &again)
    );
    println!("art cache: {files} files, {:.1} MB (was {:.1} MB)", after as f64 / 1e6, before as f64 / 1e6);
    Ok(())
}

/// An artist page's covers as the page asks for them (header, the first
/// five songs, then every card), through an empty cache in a temporary
/// folder: when the first screen's are in, and when all are
fn artist_covers(live: &Live, uri: &str) -> Result<()> {
    use markify_core::artwork::{fetch_http, Artwork};
    let page = live.artist(uri)?;
    // Display sizes at 2x: header 200, rows 40, cards about 180
    let mut want: Vec<(markify_core::Art, u32)> = vec![(page.artist.art.clone(), 400)];
    want.extend(page.top_tracks.iter().take(5).map(|t| (t.album.art.clone(), 80)));
    want.extend(page.albums.iter().chain(&page.singles).map(|a| (a.art.clone(), 360)));
    let first_screen = 1 + 5.min(page.top_tracks.len()) + 6;
    let dir = std::env::temp_dir().join(format!("markify-cover-bench-{}", std::process::id()));
    let art = Artwork::open(dir.clone(), 1 << 30, 1 << 30, fetch_http);
    let (tx, rx) = std::sync::mpsc::channel();
    let at = Instant::now();
    let mut asked = 0;
    for (i, (a, px)) in want.iter().enumerate() {
        let tx = tx.clone();
        if art.get(a, *px, Box::new(move |img| {
            let _ = tx.send((i, img.is_some(), Instant::now()));
        })).is_none() {
            asked += 1;
        }
    }
    drop(tx);
    let mut done: Vec<(usize, bool, Instant)> = rx.iter().take(asked).collect();
    done.sort_by_key(|d| d.0);
    let by = |n: usize| done.iter().take(n).map(|d| d.2).max().map(|t| (t - at).as_secs_f64() * 1e3).unwrap_or(0.);
    println!(
        "{} covers: first screen ({first_screen}) in {:.0} ms, all in {:.0} ms ({} failed)",
        want.len(),
        by(first_screen),
        by(done.len()),
        done.iter().filter(|d| !d.1).count()
    );
    let _ = std::fs::remove_dir_all(dir);
    Ok(())
}

/// Followed artists with the smallest, middle and biggest discography
/// (by release count in their metadata)
fn artist_sample(live: &Live) -> Result<()> {
    let followed = live.followed_artists_dated()?;
    let uris: Vec<String> = followed.iter().map(|s| s.item.uri.clone()).collect();
    let mut metas = live.metadata().artists(&uris)?;
    metas.retain(|m| !m.albums.is_empty() || !m.singles.is_empty());
    metas.sort_by_key(|m| m.albums.len() + m.singles.len() + m.compilations.len());
    if metas.is_empty() {
        bail!("no followed artists with releases");
    }
    for (label, m) in [("small", &metas[0]), ("mid", &metas[metas.len() / 2]), ("big", &metas[metas.len() - 1])] {
        println!(
            "{label:<6}{}  {}: {} albums, {} singles, {} compilations, {} top tracks",
            m.artist.uri,
            m.artist.name,
            m.albums.len(),
            m.singles.len(),
            m.compilations.len(),
            m.top_tracks.len()
        );
    }
    Ok(())
}

pub fn mmss(ms: u64) -> String {
    format!("{}:{:02}", ms / 60_000, (ms / 1000) % 60)
}

/// `Live::playlist_cover` for the first `n` playlists without a picture:
/// what kind of cover came back, how long it took, and whether the image
/// loads (no names or URLs printed)
fn covers(live: &Live, n: usize) -> Result<()> {
    use markify_core::artwork::{pick, Artwork};
    let root = live.rootlist()?;
    let bare: Vec<_> = root.iter().filter(|e| e.playlist.art.is_none()).take(n).collect();
    println!(
        "{} of {} playlists have no picture; checking {}",
        root.iter().filter(|e| e.playlist.art.is_none()).count(),
        root.len(),
        bare.len()
    );
    for (i, e) in bare.iter().enumerate() {
        let at = Instant::now();
        let cover = live.playlist_cover(&e.playlist.uri)?;
        let cold = at.elapsed();
        let at = Instant::now();
        live.playlist_cover(&e.playlist.uri)?;
        let warm = at.elapsed();
        let url = pick(&cover.image, 300);
        let kind = match url {
            Some(u) if u.starts_with("https://mosaic.scdn.co/") => "mosaic",
            Some(_) => "single cover",
            None => "none",
        };
        let loads =
            url.and_then(|u| Artwork::global().load(u, 300)).map(|img| format!("{}x{}", img.width(), img.height()));
        println!(
            "  #{}: {kind}, {} tiles, image {}; {:.0} ms cold, {:.2} ms cached",
            i + 1,
            cover.tiles.len(),
            loads.as_deref().unwrap_or("-"),
            cold.as_secs_f64() * 1e3,
            warm.as_secs_f64() * 1e3
        );
    }
    Ok(())
}
