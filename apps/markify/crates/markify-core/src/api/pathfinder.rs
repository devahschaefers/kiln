//! The web player's GraphQL API ("pathfinder",
//! `api-partner.spotify.com/pathfinder/v2/query`): catalog search and the
//! home feed, which has the owner's personalized playlists (Daily Mixes,
//! Discover Weekly, Release Radar and the other "Made for you" mixes). The
//! public Web API no longer serves those, and none of the spclient services
//! librespot knows lists them.
//!
//! Pathfinder only runs *persisted* queries: each operation is named by a
//! SHA-256 hash that ships inside the web player's JavaScript and changes
//! when Spotify redeploys it. Markify carries the hashes current at the time
//! of writing ([`DEFAULTS`]); when Spotify says one is unknown, it reads the
//! current ones from open.spotify.com's public bundles, keeps them in
//! `~/Library/Caches/markify/pathfinder.json`, and tries again.
//!
//! Read-only: only operations the bundle declares as `query` are ever sent
//! (never a `mutation`).

use super::http::{Http, Response, Ureq};
use super::spclient::Spclient;
use crate::model::*;
use crate::token::TokenSource;
use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

/// Persisted-query hashes as of 2026-12-05 (web player build f0cf2538)
pub const DEFAULTS: &[(&str, &str)] = &[
    ("home", "e8cedfc1aa7cc8bad7a83a3f39456164fbca7eb92dd626640a5910991ec898c0"),
    ("searchDesktop", "dd4baf2c2759133c5422531bda654eadd8363589991778e0496abb8b9d9a40bc"),
    ("searchTracks", "b02683192a98dde7966b5e6655a79eeb62713eab703eda9902c932818dd52751"),
    ("searchAlbums", "202cb3305e31e5a0767ba7925f28bd728cf8f8b0217e6da43909056071cd70e9"),
    ("searchArtists", "7bf95d754fdbe32c8b161fbbe54d1ae50974900df4dce4c8f1afcbcad153224d"),
    ("searchPlaylists", "d520014e748f9ea44f7707d8df1819867ac1205e8b7f3e28f22fe5fc858921b1"),
    ("queryArtistOverview", "eafb1620d783ece118e72fbfede2b0064483e029d3c1aafafa1c2de0e25a89e7"),
    ("queryArtistDiscographyAlbums", "5e07d323febb57b4a56a42abbf781490e58764aa45feb6e3dc0591564fc56599"),
    ("queryArtistDiscographySingles", "5e07d323febb57b4a56a42abbf781490e58764aa45feb6e3dc0591564fc56599"),
    ("queryArtistDiscographyCompilations", "5e07d323febb57b4a56a42abbf781490e58764aa45feb6e3dc0591564fc56599"),
];

/// Don't scrape the web player more often than this
const REFRESH_EVERY: Duration = Duration::from_secs(10 * 60);
/// A `Retry-After` longer than this is reported, not slept through
const MAX_RETRY_WAIT: Duration = Duration::from_secs(30);

/// Operation name → hash, for queries only
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Hashes(pub HashMap<String, String>);

impl Hashes {
    pub fn defaults() -> Self {
        Hashes(DEFAULTS.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect())
    }
}

/// Every `"<name>","query","<sha256>"` declaration in a bundle (mutations
/// are skipped)
pub fn scan_queries(js: &str, into: &mut HashMap<String, String>) {
    const MARK: &str = "\",\"query\",\"";
    let mut from = 0;
    while let Some(at) = js[from..].find(MARK) {
        let at = from + at;
        from = at + MARK.len();
        let hash = &js[from..js.len().min(from + 64)];
        if hash.len() != 64
            || !hash.bytes().all(|b| b.is_ascii_hexdigit())
            || js.as_bytes().get(from + 64) != Some(&b'"')
        {
            continue;
        }
        let Some(open) = js[..at].rfind('"') else { continue };
        let name = &js[open + 1..at];
        if !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric()) {
            into.insert(name.to_string(), hash.to_string());
        }
    }
}

/// The main web-player bundle's URL in open.spotify.com's page: the first
/// `…/web-player/web-player.<hex>.js` (the page links the stylesheet,
/// `web-player.<hex>.css`, before it)
pub fn main_bundle(html: &str) -> Option<String> {
    const MARK: &str = "/web-player/web-player.";
    let mut from = 0;
    while let Some(i) = html[from..].find(MARK) {
        let end = from + i;
        from = end + MARK.len();
        let hex = html[from..].bytes().take_while(u8::is_ascii_hexdigit).count();
        if hex == 0 || !html[from + hex..].starts_with(".js\"") {
            continue;
        }
        let start = html[..end].rfind('"')? + 1;
        let url = &html[start..from + hex + 3];
        if url.starts_with("https://") && !url.contains(|c: char| c.is_whitespace() || c == '<' || c == '>') {
            return Some(url.to_string());
        }
    }
    None
}

/// A route's chunk file names (`route` like `xpui-routes-search`): the
/// bundle maps chunk ids to names (`4406:"xpui-routes-search"`) and to
/// content hashes (`4406:"0205293c"`, once for the script and once for its
/// stylesheet)
pub fn route_chunks(js: &str, route: &str) -> Vec<String> {
    let mut out = Vec::new();
    let Some(at) = js.find(&format!(":\"{route}\"")) else { return out };
    let id_start = js[..at].rfind(|c: char| !c.is_ascii_digit()).map(|i| i + 1).unwrap_or(0);
    let id = &js[id_start..at];
    if id.is_empty() {
        return out;
    }
    let pat = format!("{id}:\"");
    let mut from = 0;
    while let Some(i) = js[from..].find(&pat) {
        let at = from + i;
        let s = at + pat.len();
        from = s;
        if at == 0 || !matches!(js.as_bytes()[at - 1], b',' | b'{') {
            continue;
        }
        let h = &js[s..js.len().min(s + 8)];
        if h.len() == 8 && h.bytes().all(|b| b.is_ascii_hexdigit()) && js.as_bytes().get(s + 8) == Some(&b'"') {
            let name = format!("{route}.{h}.js");
            if !out.contains(&name) {
                out.push(name);
            }
        }
    }
    out
}

/// Route chunks whose queries Markify runs: search's, and the artist
/// page's (its overview, and its discography queries for the CLI)
const ROUTES: &[&str] = &["xpui-routes-search", "xpui-routes-artist"];

/// Read the current hashes from the public web player
pub fn scrape(http: &dyn Http) -> Result<Hashes> {
    let get = |url: &str| -> Result<String> {
        let res = http.get(url, None, &[("User-Agent", BROWSER_UA)])?;
        if res.status != 200 {
            bail!("{} from {url}", res.status);
        }
        Ok(String::from_utf8_lossy(&res.body).into_owned())
    };
    let html = get("https://open.spotify.com/")?;
    let main = main_bundle(&html).ok_or_else(|| anyhow!("no web-player bundle in open.spotify.com's page"))?;
    let base = main.rsplit_once('/').map(|(b, _)| b.to_string()).unwrap_or_default();
    let js = get(&main)?;
    let mut map = HashMap::new();
    scan_queries(&js, &mut map);
    for route in ROUTES {
        // The first name that loads is the script (the other is its stylesheet)
        for chunk in route_chunks(&js, route) {
            if let Ok(js) = get(&format!("{base}/{chunk}")) {
                if !js.is_empty() {
                    scan_queries(&js, &mut map);
                    break;
                }
            }
        }
    }
    if !map.contains_key("home") && !map.contains_key("searchDesktop") {
        bail!("no persisted queries found in the web player");
    }
    Ok(Hashes(map))
}

const BROWSER_UA: &str =
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Safari/537.36";

fn hashes_file() -> PathBuf {
    crate::session::cache_dir().join("pathfinder.json")
}

/// Persisted queries against pathfinder, with a self-refreshing hash list
#[derive(Clone)]
pub struct Pathfinder {
    sp: Spclient,
    tokens: Arc<dyn TokenSource>,
    web: Arc<dyn Http>,
    hashes: Arc<Mutex<Hashes>>,
    last_refresh: Arc<Mutex<Option<Instant>>>,
}

impl Pathfinder {
    pub fn new(sp: Spclient, tokens: Arc<dyn TokenSource>) -> Self {
        let mut hashes = Hashes::defaults();
        if let Some(saved) =
            std::fs::read(hashes_file()).ok().and_then(|b| serde_json::from_slice::<HashMap<String, String>>(&b).ok())
        {
            hashes.0.extend(saved);
        }
        Pathfinder {
            sp,
            tokens,
            web: Arc::new(Ureq::new()),
            hashes: Arc::new(Mutex::new(hashes)),
            last_refresh: Arc::new(Mutex::new(None)),
        }
    }

    fn hash(&self, op: &str) -> Option<String> {
        self.hashes.lock().unwrap_or_else(|e| e.into_inner()).0.get(op).cloned()
    }

    /// Read the hashes again from the web player (at most every few minutes)
    fn refresh(&self) -> Result<bool> {
        {
            let mut last = self.last_refresh.lock().unwrap_or_else(|e| e.into_inner());
            if last.is_some_and(|at| at.elapsed() < REFRESH_EVERY) {
                return Ok(false);
            }
            *last = Some(Instant::now());
        }
        let fresh = scrape(&*self.web)?;
        log::info!("[pathfinder] refreshed {} query hashes from the web player", fresh.0.len());
        let _ = std::fs::create_dir_all(crate::session::cache_dir());
        let _ = std::fs::write(hashes_file(), serde_json::to_vec_pretty(&fresh.0).unwrap_or_default());
        let mut h = self.hashes.lock().unwrap_or_else(|e| e.into_inner());
        let changed = *h != fresh;
        h.0.extend(fresh.0);
        Ok(changed)
    }

    /// Run a persisted query and return its `data`
    pub fn query(&self, op: &str, variables: Value) -> Result<Value> {
        let mut refreshed = false;
        let mut new_token = false;
        let mut tries = 0;
        loop {
            tries += 1;
            let hash = match self.hash(op) {
                Some(h) => h,
                None if !refreshed => {
                    refreshed = true;
                    self.refresh()?;
                    continue;
                }
                None => bail!("pathfinder: the web player has no query named {op}"),
            };
            let body = json!({
                "variables": variables,
                "operationName": op,
                "extensions": {"persistedQuery": {"version": 1, "sha256Hash": hash}},
            })
            .to_string();
            let token = self.tokens.token()?;
            let Response { status, retry_after, body } = self.sp.pathfinder_post(body, &token)?;
            let parsed: Option<Value> = serde_json::from_slice(&body).ok();
            let stale_hash = parsed.as_ref().is_some_and(is_unknown_query) || (status == 400 && is_unknown_text(&body));
            match status {
                _ if stale_hash && !refreshed => {
                    log::info!("[pathfinder] {op}: hash is stale; reading the web player");
                    refreshed = true;
                    if !self.refresh()? {
                        bail!("pathfinder: Spotify no longer knows the {op} query and the web player has no newer one");
                    }
                }
                200 => {
                    let v = parsed.ok_or_else(|| anyhow!("pathfinder {op}: not JSON"))?;
                    if v.get("data").is_none_or(Value::is_null) {
                        bail!("pathfinder {op}: {}", graphql_errors(&v));
                    }
                    return Ok(v["data"].clone());
                }
                401 if !new_token => {
                    self.tokens.invalidate();
                    new_token = true;
                }
                429 => {
                    let wait = retry_after.unwrap_or(Duration::from_secs(5));
                    if wait > MAX_RETRY_WAIT || tries > 4 {
                        return Err(super::RateLimited { retry_after: wait }.into());
                    }
                    log::info!("[pathfinder] 429; waiting {}s", wait.as_secs());
                    std::thread::sleep(wait);
                }
                500..=599 if tries < 4 => std::thread::sleep(Duration::from_millis(500 * tries)),
                _ => {
                    let detail = parsed
                        .as_ref()
                        .map(graphql_errors)
                        .unwrap_or_else(|| String::from_utf8_lossy(&body[..body.len().min(200)]).into_owned());
                    bail!("pathfinder {op}: {status}: {detail}");
                }
            }
        }
    }

    /// Catalog search: tracks, albums, artists, and playlists not made by
    /// Spotify's editors
    pub fn search(&self, query: &str, limit: u32) -> Result<SearchResults> {
        let data = self.query("searchDesktop", search_variables(query, limit))?;
        Ok(parse_search(query, &data))
    }

    /// "Fans also like": artists like `uri`'s, as their own page in
    /// Spotify's apps lists them (about 20, with pictures). A slow query
    /// (300-1100 ms): ask once the page is up.
    pub fn related_artists(&self, uri: &str) -> Result<Vec<Artist>> {
        let data = self.query("queryArtistOverview", artist_variables(uri))?;
        Ok(parse_related(uri, &data))
    }

    /// The home feed's sections (raw)
    pub fn home(&self) -> Result<Value> {
        let tz = std::env::var("TZ").ok().filter(|t| t.contains('/')).unwrap_or_else(local_time_zone);
        self.query(
            "home",
            json!({
                "timeZone": tz,
                "sp_t": "",
                "facet": "",
                "sectionItemsLimit": 20,
                "includeEpisodeContentRatingsV2": false,
                "includeHomeChapterVideoCards": false,
                "homeEndUserIntegration": "INTEGRATION_WEB_PLAYER",
            }),
        )
    }

    /// The owner's personalized playlists: the home feed's "Made For" shelf
    /// first, then other personal mixes it shows, then Discover Weekly and
    /// Release Radar from search if the feed didn't have them
    pub fn made_for_you(&self) -> Result<Vec<Playlist>> {
        let home = self.home()?;
        let mut out = parse_made_for_you(&home);
        for (name, prefix) in [("Discover Weekly", "37i9dQZEVXcX"), ("Release Radar", "37i9dQZEVXb")] {
            if out.iter().any(|p| p.name == name || uri_id(&p.uri).starts_with(prefix)) {
                continue;
            }
            // Search with Spotify's own playlists kept (parse_search drops them)
            match self.query("searchDesktop", search_variables(name, 10)) {
                Ok(data) => {
                    if let Some(p) = playlist_items(&data["searchV2"]["playlists"]["items"])
                        .into_iter()
                        .find(|p| uri_id(&p.uri).starts_with(prefix))
                    {
                        out.push(p);
                    }
                }
                Err(e) => log::warn!("[pathfinder] looking for {name}: {e:#}"),
            }
        }
        Ok(out)
    }
}

fn search_variables(query: &str, limit: u32) -> Value {
    json!({
        "searchTerm": query,
        "offset": 0,
        "limit": limit,
        "numberOfTopResults": 5,
        "includeAudiobooks": false,
        "includeArtistHasConcertsField": false,
        "includePreReleases": false,
        "includeLocalConcertsField": false,
        "includeAuthors": false,
        "includeEpisodeContentRatingsV2": false,
    })
}

fn artist_variables(uri: &str) -> Value {
    json!({"uri": uri, "locale": "", "preReleaseV2": false, "includeMusicVideoPreviews": false})
}

/// The IANA zone name macOS links `/etc/localtime` to
fn local_time_zone() -> String {
    std::fs::read_link("/etc/localtime")
        .ok()
        .and_then(|p| {
            let s = p.to_string_lossy().into_owned();
            s.split_once("zoneinfo/").map(|(_, z)| z.to_string())
        })
        .unwrap_or_else(|| "UTC".into())
}

fn is_unknown_query(v: &Value) -> bool {
    v["errors"].as_array().is_some_and(|errs| {
        errs.iter().any(|e| {
            let m = e["message"].as_str().unwrap_or_default();
            m.contains("PersistedQueryNotFound") || m.contains("persisted query")
        })
    })
}

fn is_unknown_text(body: &[u8]) -> bool {
    let s = String::from_utf8_lossy(body);
    s.contains("PersistedQueryNotFound") || s.contains("persistedQuery")
}

fn graphql_errors(v: &Value) -> String {
    v["errors"]
        .as_array()
        .map(|e| e.iter().filter_map(|e| e["message"].as_str()).collect::<Vec<_>>().join("; "))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "no data".into())
}

// --- Parsing: pathfinder JSON → model ---------------------------------------

/// `{"sources": [{"url", "width"}]}` → art, largest first
fn art(sources: &Value) -> Art {
    let mut urls: Vec<(String, u32)> = sources["sources"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| Some((s["url"].as_str()?.to_string(), s["width"].as_u64().unwrap_or(0) as u32)))
        .collect();
    urls.sort_by_key(|u| std::cmp::Reverse(u.1));
    if urls.is_empty() {
        Art::None
    } else {
        Art::Urls(urls)
    }
}

fn str_of(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_string()
}

fn artist_refs(v: &Value) -> Vec<ArtistRef> {
    v["items"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|a| ArtistRef { uri: str_of(&a["uri"]), name: str_of(&a["profile"]["name"]) })
        .collect()
}

pub fn parse_track(t: &Value) -> Option<Track> {
    let uri = t["uri"].as_str()?;
    if !uri.starts_with("spotify:track:") {
        return None;
    }
    let album = &t["albumOfTrack"];
    Some(Track {
        uri: uri.to_string(),
        name: str_of(&t["name"]),
        artists: artist_refs(&t["artists"]),
        album: AlbumRef {
            uri: str_of(&album["uri"]),
            name: str_of(&album["name"]),
            art: art(&album["coverArt"]),
            // Present in most queries (not in search's track hits)
            artists: artist_refs(&album["artists"]),
        },
        duration_ms: t["duration"]["totalMilliseconds"].as_u64().unwrap_or(0),
        explicit: t["contentRating"]["label"].as_str() == Some("EXPLICIT"),
        track_number: t["trackNumber"].as_u64().unwrap_or(0) as u32,
        disc_number: t["discNumber"].as_u64().unwrap_or(1) as u32,
        playable: t["playability"]["playable"].as_bool().unwrap_or(true),
    })
}

pub fn parse_album(a: &Value) -> Option<Album> {
    let uri = a["uri"].as_str()?;
    if !uri.starts_with("spotify:album:") {
        return None;
    }
    let kind = match a["type"].as_str().unwrap_or_default() {
        "SINGLE" => AlbumKind::Single,
        "EP" => AlbumKind::Ep,
        "COMPILATION" => AlbumKind::Compilation,
        _ => AlbumKind::Album,
    };
    Some(Album {
        uri: uri.to_string(),
        name: str_of(&a["name"]),
        artists: artist_refs(&a["artists"]),
        art: art(&a["coverArt"]),
        year: a["date"]["year"].as_u64().map(|y| y as u16),
        kind,
        total_tracks: a["tracks"]["totalCount"].as_u64().unwrap_or(0) as u32,
        tracks: Vec::new(),
        label: None,
    })
}

pub fn parse_artist(a: &Value) -> Option<Artist> {
    let uri = a["uri"].as_str()?;
    if !uri.starts_with("spotify:artist:") {
        return None;
    }
    Some(Artist {
        uri: uri.to_string(),
        name: str_of(&a["profile"]["name"]),
        art: art(&a["visuals"]["avatarImage"]),
        followers: a["stats"]["followers"].as_u64(),
        genres: Vec::new(),
    })
}

pub fn parse_playlist(p: &Value) -> Option<Playlist> {
    let uri = p["uri"].as_str()?;
    if !uri.starts_with("spotify:playlist:") {
        return None;
    }
    let image = p["images"]["items"].as_array().and_then(|i| i.first()).map(art).unwrap_or_default();
    Some(Playlist {
        uri: uri.to_string(),
        name: str_of(&p["name"]),
        owner: str_of(&p["ownerV2"]["data"]["name"]),
        description: str_of(&p["description"]),
        art: image,
        track_count: p["content"]["totalCount"].as_u64().unwrap_or(0) as u32,
        tracks: Vec::new(),
        editable: false,
    })
}

fn owner_is_spotify(p: &Value) -> bool {
    p["ownerV2"]["data"]["uri"].as_str() == Some("spotify:user:spotify")
}

/// Search hits are `{item: {data}}` (tracks) or `{data}` (the rest)
fn hit(v: &Value) -> &Value {
    if v["item"]["data"].is_object() {
        &v["item"]["data"]
    } else {
        &v["data"]
    }
}

fn playlist_items(items: &Value) -> Vec<Playlist> {
    items.as_array().into_iter().flatten().filter_map(|i| parse_playlist(hit(i))).collect()
}

pub fn parse_search(query: &str, data: &Value) -> SearchResults {
    let s = &data["searchV2"];
    let list = |key: &str| s[key]["items"].as_array().cloned().unwrap_or_default();
    SearchResults {
        query: query.to_string(),
        tracks: list("tracksV2")
            .iter()
            .map(hit)
            .filter(|t| t["trackMediaType"].as_str().is_none_or(|m| m == "AUDIO"))
            .filter_map(parse_track)
            .collect(),
        albums: list("albumsV2").iter().filter_map(|a| parse_album(hit(a))).collect(),
        artists: list("artists").iter().filter_map(|a| parse_artist(hit(a))).collect(),
        // No editorial playlists (spec: the owner's library, not Spotify's advertising)
        playlists: list("playlists")
            .iter()
            .map(hit)
            .filter(|p| !owner_is_spotify(p))
            .filter_map(parse_playlist)
            .collect(),
    }
}

/// An artist overview's related artists: each once, with a name, and never
/// the artist themself (`of`). Anything missing is an empty list.
pub fn parse_related(of: &str, data: &Value) -> Vec<Artist> {
    let mut out: Vec<Artist> = Vec::new();
    for a in data["artistUnion"]["relatedContent"]["relatedArtists"]["items"].as_array().into_iter().flatten() {
        if let Some(a) = parse_artist(a).filter(|a| a.uri != of && !a.name.is_empty()) {
            if !out.iter().any(|o| o.uri == a.uri) {
                out.push(a);
            }
        }
    }
    out
}

/// Spotify's personal playlists have ids in a few families; editorial ones
/// (`37i9dQZF1DX…`, `37i9dQZF1DW…`) are not personal
pub fn is_personal_mix(uri: &str) -> bool {
    let id = uri_id(uri);
    id.starts_with("37i9dQZF1E") || id.starts_with("37i9dQZEVX") || id.starts_with("37i9dQZF1F")
}

/// The "Made For …" shelf of the home feed, then any other personal mixes
/// the feed shows; editorial playlists, podcasts and everything else left out
pub fn parse_made_for_you(home: &Value) -> Vec<Playlist> {
    let sections = home["home"]["sectionContainer"]["sections"]["items"].as_array().cloned().unwrap_or_default();
    let is_made_for = |s: &Value| s["data"]["title"]["translatedBaseText"].as_str() == Some("Made For {0}");
    let mut ordered: Vec<&Value> = sections.iter().filter(|s| is_made_for(s)).collect();
    ordered.extend(sections.iter().filter(|s| !is_made_for(s)));
    let mut out: Vec<Playlist> = Vec::new();
    for section in ordered {
        for item in section["sectionItems"]["items"].as_array().into_iter().flatten() {
            let data = &item["content"]["data"];
            if !owner_is_spotify(data) {
                continue;
            }
            let Some(p) = parse_playlist(data) else { continue };
            if (is_made_for(section) || is_personal_mix(&p.uri)) && !out.iter().any(|o| o.uri == p.uri) {
                out.push(p);
            }
        }
    }
    out
}

/// When the hash list on disk was written (for the CLI)
pub fn hashes_age() -> Option<Duration> {
    std::fs::metadata(hashes_file()).ok()?.modified().ok().and_then(|m| SystemTime::now().duration_since(m).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_query_hashes_and_skips_mutations() {
        let h = "a".repeat(64);
        let m = "b".repeat(64);
        let js = format!(
            r#"x=new i.l("home","query","{h}",null),y=new i.l("addToLibrary","mutation","{m}",null),z=new i.l("bad","query","123",null)"#
        );
        let mut map = HashMap::new();
        scan_queries(&js, &mut map);
        assert_eq!(map.len(), 1);
        assert_eq!(map["home"], h);
    }

    #[test]
    fn finds_bundles() {
        let html = r#"<script src="https://cdn.example/cdn/build/web-player/web-player.f0cf2538.js"></script>"#;
        assert_eq!(
            main_bundle(html).as_deref(),
            Some("https://cdn.example/cdn/build/web-player/web-player.f0cf2538.js")
        );
        // The stylesheet comes first in today's page
        let html = r#"<link rel="stylesheet" href="https://cdn.example/cdn/build/web-player/web-player.5013af30.css"/><link rel="preconnect" href="https://i.example"/><script src="https://cdn.example/cdn/build/web-player/web-player.f0cf2538.js"></script>"#;
        assert_eq!(
            main_bundle(html).as_deref(),
            Some("https://cdn.example/cdn/build/web-player/web-player.f0cf2538.js")
        );
        assert_eq!(main_bundle(r#"<link href="https://x/web-player/web-player.5013af30.css"/>"#), None);
        let js = r#"u.u=e=>""+({1328:"xpui-pip",4406:"xpui-routes-search"}[e]),({395:"df4720d6",4406:"0205293c"})[e]+".js",css=({4406:"fda6e8b6"})"#;
        assert_eq!(
            route_chunks(js, "xpui-routes-search"),
            vec!["xpui-routes-search.0205293c.js", "xpui-routes-search.fda6e8b6.js"]
        );
        assert!(route_chunks(js, "xpui-routes-artist").is_empty());
    }

    fn synthetic_search() -> Value {
        json!({"searchV2": {
            "tracksV2": {"items": [
                {"item": {"data": {"uri": "spotify:track:t1", "name": "Song", "trackMediaType": "AUDIO",
                    "artists": {"items": [{"uri": "spotify:artist:a1", "profile": {"name": "Band"}}]},
                    "albumOfTrack": {"uri": "spotify:album:b1", "name": "Record",
                        "coverArt": {"sources": [{"url": "https://i.example/64", "width": 64}, {"url": "https://i.example/640", "width": 640}]}},
                    "duration": {"totalMilliseconds": 180000}, "contentRating": {"label": "EXPLICIT"},
                    "playability": {"playable": true}}}},
                {"item": {"data": {"uri": "spotify:track:v1", "name": "Video", "trackMediaType": "VIDEO"}}}
            ]},
            "albumsV2": {"items": [{"data": {"uri": "spotify:album:b1", "name": "Record", "type": "EP", "date": {"year": 2001},
                "artists": {"items": [{"uri": "spotify:artist:a1", "profile": {"name": "Band"}}]}, "coverArt": {"sources": []}}}]},
            "artists": {"items": [{"data": {"uri": "spotify:artist:a1", "profile": {"name": "Band"},
                "visuals": {"avatarImage": {"sources": [{"url": "https://i.example/a", "width": 320}]}}}}]},
            "playlists": {"items": [
                {"data": {"uri": "spotify:playlist:p1", "name": "Someone's", "ownerV2": {"data": {"name": "Someone", "uri": "spotify:user:someone"}},
                    "images": {"items": [{"sources": [{"url": "https://mosaic.example/300", "width": 300}]}]}}},
                {"data": {"uri": "spotify:playlist:37i9dQZF1DXeditorial", "name": "Editorial", "ownerV2": {"data": {"name": "Spotify", "uri": "spotify:user:spotify"}}}}
            ]}
        }})
    }

    #[test]
    fn parses_search() {
        let r = parse_search("band", &synthetic_search());
        assert_eq!(r.tracks.len(), 1, "videos are left out");
        let t = &r.tracks[0];
        assert_eq!((t.name.as_str(), t.duration_ms, t.explicit), ("Song", 180_000, true));
        assert_eq!(t.artist_names(), "Band");
        assert_eq!(t.album.art.url_for(300), Some("https://i.example/640"));
        assert_eq!(r.albums[0].kind, AlbumKind::Ep);
        assert_eq!(r.albums[0].year, Some(2001));
        assert_eq!(r.artists[0].art.url_for(100), Some("https://i.example/a"));
        assert_eq!(r.playlists.len(), 1, "editorial playlists are left out");
        assert_eq!(r.playlists[0].owner, "Someone");
        // Search's track hits don't name the album's artists
        assert!(t.album.artists.is_empty());
    }

    #[test]
    fn a_tracks_album_carries_its_artists_when_the_query_has_them() {
        let t = parse_track(&json!({"uri": "spotify:track:t1", "name": "Marvins Room",
            "artists": {"items": [{"uri": "spotify:artist:drake", "profile": {"name": "Drake"}},
                                  {"uri": "spotify:artist:guest", "profile": {"name": "Guest"}}]},
            "albumOfTrack": {"uri": "spotify:album:tc", "name": "Take Care (Deluxe)",
                "artists": {"items": [{"uri": "spotify:artist:drake", "profile": {"name": "Drake"}}]},
                "coverArt": {"sources": []}}}))
        .unwrap();
        assert_eq!(t.album.name, "Take Care (Deluxe)");
        assert_eq!(
            t.album.artists,
            vec![ArtistRef { uri: "spotify:artist:drake".into(), name: "Drake".into() }]
        );
        assert_eq!(t.artist_names(), "Drake, Guest");
    }

    #[test]
    fn related_artists_from_an_overview() {
        let a = |id: &str, name: &str| {
            json!({"id": id, "uri": format!("spotify:artist:{id}"), "profile": {"name": name},
                "visuals": {"avatarImage": {"sources": [{"url": "https://i.example/160", "width": 160, "height": 160}, {"url": "https://i.example/640", "width": 640, "height": 640}]}}})
        };
        let bare = json!({"uri": "spotify:artist:bare", "profile": {"name": "No Picture"}, "visuals": {"avatarImage": null}});
        let data = json!({"artistUnion": {"uri": "spotify:artist:me", "relatedContent": {"relatedArtists": {"totalCount": 40, "items": [
            a("one", "One"), a("me", "Me"), a("one", "One"), a("nameless", ""), {"uri": "spotify:playlist:p", "profile": {"name": "Not an artist"}}, null, bare
        ]}}}});
        let r = parse_related("spotify:artist:me", &data);
        assert_eq!(r.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), ["One", "No Picture"]);
        assert_eq!(r[0].art.url_for(640), Some("https://i.example/640"));
        assert!(r[1].art.is_none());
        // Missing at any depth: no shelf, not an error
        for data in [json!({}), json!({"artistUnion": null}), json!({"artistUnion": {"relatedContent": null}}), json!({"artistUnion": {"relatedContent": {"relatedArtists": {"items": []}}}}), json!({"artistUnion": {"__typename": "NotFound"}})] {
            assert!(parse_related("spotify:artist:me", &data).is_empty(), "{data}");
        }
    }

    #[test]
    fn made_for_you_from_home() {
        let pl = |id: &str, name: &str, spotify: bool| {
            json!({"content": {"data": {"uri": format!("spotify:playlist:{id}"), "name": name,
                "ownerV2": {"data": {"name": if spotify {"Spotify"} else {"x"}, "uri": if spotify {"spotify:user:spotify"} else {"spotify:user:x"}}},
                "content": {"totalCount": 50}, "format": "daily-mix"}}})
        };
        let home = json!({"home": {"sectionContainer": {"sections": {"items": [
            {"data": {"title": {"translatedBaseText": null, "transformedLabel": "Recently played"}},
             "sectionItems": {"items": [pl("37i9dQZF1E4aaaa", "Artist Mix", true), pl("mine", "Mine", false)]}},
            {"data": {"title": {"translatedBaseText": "Made For {0}", "transformedLabel": "Made For You"}},
             "sectionItems": {"items": [pl("37i9dQZF1E38dm1", "Daily Mix 1", true), pl("37i9dQZEVXcDW", "Discover Weekly", true)]}},
            {"data": {"title": {"translatedBaseText": null, "transformedLabel": "More like X"}},
             "sectionItems": {"items": [pl("37i9dQZF1DXeditorial", "Editorial", true), {"content": {"data": {"uri": "spotify:show:s"}}}]}}
        ]}}}});
        let names: Vec<String> = parse_made_for_you(&home).into_iter().map(|p| p.name).collect();
        assert_eq!(names, vec!["Daily Mix 1", "Discover Weekly", "Artist Mix"]);
    }
}
