//! Instant search over the owner's library, for the ⌘K palette and Library
//! Search.
//!
//! **Index.** One document per track, album, artist and playlist in
//! `search_docs`, mirrored into an FTS5 table (`unicode61`, accents removed,
//! prefix indexes for 1–3 characters). Columns: `name` (the title), `extra`
//! (artists and album for a track, artists for an album, owner for a
//! playlist), `compact` (punctuation-joined forms like `acdc`). All text is
//! folded first ([`crate::normalize::fold`]). Sync marks changed items in
//! `search_dirty` and `reindex` rewrites just those.
//!
//! **Matching.** Every query word is a prefix (`"wor"*`), all words must
//! match somewhere. A word that matches nothing in the library is treated as
//! a typo: candidates come from a trigram index over the library's vocabulary
//! (`search_terms_fts`), filtered by edit distance (1 for short words, 2 for
//! longer ones). If a query with only known words still finds nothing, every
//! word is widened with its corrections.
//!
//! **Ranking.** Title match quality dominates: exact title, then title
//! prefix, then all words in the title, then some, then matches only through
//! artist/album/owner; a typo correction costs two tiers. Within a tier a
//! per-document boost decides: liked tracks, saved albums, followed artists,
//! owned playlists (most), followed playlists and recent plays
//! (exponentially decaying, half-life two weeks).
//!
//! **Scope.** The index holds everything the mirror stores, which includes
//! albums, artists and playlists that only come along with a song (an
//! unsaved album, an unfollowed artist, a "Made for you" mix outside the
//! library). [`SearchOptions::library_only`] keeps just what is in the
//! owner's library: liked songs and songs on saved albums or in library
//! playlists, saved albums, followed artists, library playlists.

use crate::error::Result;
use crate::model::*;
use crate::normalize::{compact_forms, edit_distance, fold};
use crate::queries::{album_by_id, artist_by_id, playlist_by_id, track_by_id};
use crate::store::{parse_artists, DOC_ALBUM, DOC_ARTIST, DOC_PLAYLIST, DOC_TRACK};
use crate::time::Millis;
use rusqlite::{Connection, OptionalExtension};
use std::collections::HashMap;

const HALF_LIFE_MS: f64 = 14.0 * 24.0 * 3600.0 * 1000.0;
const MAX_BOOST: f64 = 880.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SearchKind {
    Track,
    Album,
    Artist,
    Playlist,
}

/// How a result's title relates to the query
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum MatchKind {
    /// Only through artist, album or owner
    Other,
    /// Some query words are in the title, the rest elsewhere
    Partial,
    /// Every query word starts a word of the title
    Words,
    /// The title starts with the query
    Prefix,
    /// The title is the query
    Exact,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Hit<T> {
    pub item: T,
    pub score: f64,
    pub matched: MatchKind,
    /// Found through a typo correction
    pub fuzzy: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SearchItem {
    Track(TrackRow),
    Album(AlbumSummary),
    Artist(ArtistSummary),
    Playlist(PlaylistSummary),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SearchResults {
    pub query: String,
    pub tracks: Vec<Hit<TrackRow>>,
    pub albums: Vec<Hit<AlbumSummary>>,
    pub artists: Vec<Hit<ArtistSummary>>,
    pub playlists: Vec<Hit<PlaylistSummary>>,
    /// Non-empty groups, best group first (by each group's top score)
    pub order: Vec<SearchKind>,
    /// The single best result
    pub best: Option<Hit<SearchItem>>,
    /// Some words were corrected (the UI can say "Showing results for …")
    pub corrected: Option<String>,
}

impl SearchResults {
    pub fn is_empty(&self) -> bool {
        self.tracks.is_empty()
            && self.albums.is_empty()
            && self.artists.is_empty()
            && self.playlists.is_empty()
    }

    pub fn len(&self) -> usize {
        self.tracks.len() + self.albums.len() + self.artists.len() + self.playlists.len()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SearchOptions {
    pub tracks: usize,
    pub albums: usize,
    pub artists: usize,
    pub playlists: usize,
    /// Only what is in the owner's library (see the module docs)
    pub library_only: bool,
}

impl Default for SearchOptions {
    fn default() -> Self {
        SearchOptions {
            tracks: 10,
            albums: 6,
            artists: 6,
            playlists: 6,
            library_only: false,
        }
    }
}

// ---- Index maintenance --------------------------------------------------

fn doc_text(c: &Connection, kind: i64, id: i64) -> Result<Option<(String, String, String)>> {
    let row: Option<(String, String, String)> = match kind {
        DOC_TRACK => c
            .prepare_cached(
                "SELECT t.name, t.artists_json, COALESCE(al.name, '') FROM tracks t
                 LEFT JOIN albums al ON al.id = t.album_id WHERE t.id = ?1",
            )?
            .query_row([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .optional()?,
        DOC_ALBUM => c
            .prepare_cached("SELECT name, artists_json, '' FROM albums WHERE id = ?1")?
            .query_row([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .optional()?,
        DOC_ARTIST => c
            .prepare_cached("SELECT name, '[]', '' FROM artists WHERE id = ?1")?
            .query_row([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .optional()?,
        DOC_PLAYLIST => c
            .prepare_cached("SELECT name, '[]', owner_name FROM playlists WHERE id = ?1")?
            .query_row([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .optional()?,
        _ => None,
    };
    Ok(row.map(|(name, artists_json, other)| {
        let artists: Vec<String> = parse_artists(&artists_json)
            .into_iter()
            .map(|a| a.name)
            .collect();
        let artists = artists.join(" ");
        let extra = [fold(&artists), compact_forms(&artists), fold(&other)]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        (fold(&name), extra, compact_forms(&name))
    }))
}

/// Rewrite the documents of everything marked dirty. Returns how many changed.
pub(crate) fn reindex(c: &Connection) -> Result<usize> {
    let dirty: Vec<(i64, i64)> = {
        let mut stmt = c.prepare_cached("SELECT kind, item_id FROM search_dirty")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    if dirty.is_empty() {
        return Ok(0);
    }
    let mut upsert = c.prepare_cached(
        "INSERT INTO search_docs(kind, item_id, name, extra, compact) VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(kind, item_id) DO UPDATE SET name = excluded.name, extra = excluded.extra, compact = excluded.compact
         WHERE name != excluded.name OR extra != excluded.extra OR compact != excluded.compact",
    )?;
    let mut delete =
        c.prepare_cached("DELETE FROM search_docs WHERE kind = ?1 AND item_id = ?2")?;
    for &(kind, id) in &dirty {
        match doc_text(c, kind, id)? {
            Some((name, extra, compact)) => {
                upsert.execute((kind, id, name, extra, compact))?;
            }
            None => {
                delete.execute((kind, id))?;
            }
        }
    }
    c.execute("DELETE FROM search_dirty", [])?;
    refresh_terms(c)?;
    Ok(dirty.len())
}

/// Drop the documents of items that no longer exist (after garbage collection)
pub(crate) fn drop_orphans(c: &Connection) -> Result<()> {
    c.execute_batch(
        "DELETE FROM search_docs WHERE kind = 0 AND NOT EXISTS (SELECT 1 FROM tracks WHERE id = item_id);
         DELETE FROM search_docs WHERE kind = 1 AND NOT EXISTS (SELECT 1 FROM albums WHERE id = item_id);
         DELETE FROM search_docs WHERE kind = 2 AND NOT EXISTS (SELECT 1 FROM artists WHERE id = item_id);
         DELETE FROM search_docs WHERE kind = 3 AND NOT EXISTS (SELECT 1 FROM playlists WHERE id = item_id);",
    )?;
    Ok(())
}

/// Keep the vocabulary (for typo correction) in step with the index
pub(crate) fn refresh_terms(c: &Connection) -> Result<()> {
    c.execute_batch(
        "INSERT OR IGNORE INTO search_terms(term) SELECT term FROM search_vocab;
         DELETE FROM search_terms WHERE term NOT IN (SELECT term FROM search_vocab);",
    )?;
    Ok(())
}

/// Rebuild every document from scratch (after a schema change, or to repair)
pub(crate) fn rebuild(c: &Connection) -> Result<()> {
    c.execute_batch(
        "DELETE FROM search_docs;
         INSERT INTO search_fts(search_fts) VALUES ('delete-all');
         INSERT OR IGNORE INTO search_dirty(kind, item_id) SELECT 0, id FROM tracks;
         INSERT OR IGNORE INTO search_dirty(kind, item_id) SELECT 1, id FROM albums;
         INSERT OR IGNORE INTO search_dirty(kind, item_id) SELECT 2, id FROM artists;
         INSERT OR IGNORE INTO search_dirty(kind, item_id) SELECT 3, id FROM playlists;",
    )?;
    reindex(c)?;
    Ok(())
}

/// Recompute every document's ranking boost from the library state and play history
/// A document's boost from library state alone (liked, saved, followed, playlist kind)
const BASE_BOOST: &str = "CASE kind
    WHEN 0 THEN COALESCE((SELECT CASE WHEN liked_at IS NOT NULL THEN 120 ELSE 0 END FROM tracks WHERE id = item_id), 0)
    WHEN 1 THEN COALESCE((SELECT CASE WHEN saved_at IS NOT NULL THEN 120 ELSE 0 END FROM albums WHERE id = item_id), 0)
    WHEN 2 THEN COALESCE((SELECT CASE WHEN followed_rank IS NOT NULL THEN 120 ELSE 0 END FROM artists WHERE id = item_id), 0)
    WHEN 3 THEN COALESCE((SELECT CASE kind WHEN 0 THEN 160 WHEN 1 THEN 90 WHEN 2 THEN 70 ELSE 30 END
                           - CASE WHEN library_rank IS NULL THEN 40 ELSE 0 END
                          FROM playlists WHERE id = item_id), 0)
    ELSE 0 END";

/// Recompute every document's ranking boost from the library state and play history
pub(crate) fn recompute_boosts(c: &Connection, now: Millis) -> Result<()> {
    c.execute(&format!("UPDATE search_docs SET boost = {BASE_BOOST}"), [])?;
    let mut add = c.prepare_cached(
        "UPDATE search_docs SET boost = boost + ?3 WHERE kind = ?1 AND item_id = ?2",
    )?;
    for ((kind, id), b) in play_boosts(c, now)? {
        add.execute((kind, id, b))?;
    }
    Ok(())
}

/// Recompute the boosts of the documents one play of `track_id` touches:
/// the track, its album and artists, and the playlist it was played from
pub(crate) fn refresh_boosts_for_play(
    c: &Connection,
    now: Millis,
    track_id: i64,
    context: Option<&str>,
) -> Result<()> {
    let mut docs = vec![(DOC_TRACK, track_id)];
    if let Some(album) = c
        .prepare_cached("SELECT album_id FROM tracks WHERE id = ?1")?
        .query_row([track_id], |r| r.get::<_, Option<i64>>(0))
        .optional()?
        .flatten()
    {
        docs.push((DOC_ALBUM, album));
    }
    for a in c
        .prepare_cached("SELECT artist_id FROM track_artists WHERE track_id = ?1")?
        .query_map([track_id], |r| r.get(0))?
    {
        docs.push((DOC_ARTIST, a?));
    }
    if let Some(uri) = context {
        if let Some(pl) = c
            .prepare_cached("SELECT id FROM playlists WHERE uri = ?1")?
            .query_row([uri], |r| r.get(0))
            .optional()?
        {
            docs.push((DOC_PLAYLIST, pl));
        }
    }
    let plays = play_boosts(c, now)?;
    let mut set = c.prepare_cached(&format!(
        "UPDATE search_docs SET boost = {BASE_BOOST} + ?3 WHERE kind = ?1 AND item_id = ?2"
    ))?;
    for d in docs {
        set.execute((d.0, d.1, plays.get(&d).copied().unwrap_or(0.0)))?;
    }
    Ok(())
}

/// Boost from recent plays, decaying: a play now is worth 1, two weeks ago 0.5,
/// with diminishing returns (one fresh play ≈ 90, many ≈ 250)
fn play_boosts(c: &Connection, now: Millis) -> Result<HashMap<(i64, i64), f64>> {
    let mut recency: HashMap<(i64, i64), f64> = HashMap::new();
    let mut stmt = c.prepare_cached(
        "SELECT p.played_at, p.track_id, t.album_id, pl.id
         FROM plays p JOIN tracks t ON t.id = p.track_id
         LEFT JOIN playlists pl ON pl.uri = p.context_uri
         ORDER BY p.played_at DESC LIMIT 5000",
    )?;
    let mut artists =
        c.prepare_cached("SELECT artist_id FROM track_artists WHERE track_id = ?1")?;
    let mut rows = stmt.query([])?;
    while let Some(r) = rows.next()? {
        let at: Millis = r.get(0)?;
        let w = 0.5f64.powf(((now - at).max(0)) as f64 / HALF_LIFE_MS);
        if w < 0.01 {
            continue;
        }
        let track: i64 = r.get(1)?;
        *recency.entry((DOC_TRACK, track)).or_default() += w;
        if let Some(album) = r.get::<_, Option<i64>>(2)? {
            *recency.entry((DOC_ALBUM, album)).or_default() += w * 0.5;
        }
        if let Some(pl) = r.get::<_, Option<i64>>(3)? {
            *recency.entry((DOC_PLAYLIST, pl)).or_default() += w * 0.5;
        }
        for a in artists.query_map([track], |r| r.get::<_, i64>(0))? {
            *recency.entry((DOC_ARTIST, a?)).or_default() += w * 0.3;
        }
    }
    Ok(recency
        .into_iter()
        .map(|(k, score)| (k, 250.0 * (1.0 - (-score * 0.45).exp())))
        .collect())
}

// ---- Querying -----------------------------------------------------------

/// One query word and what it may match
struct Group {
    original: String,
    /// What actually goes into the FTS query
    alts: Vec<String>,
    /// `alts` are corrections, not the word itself
    corrected: bool,
}

fn upper_bound(prefix: &str) -> String {
    let mut s = prefix.to_string();
    s.push(char::MAX);
    s
}

fn has_prefix(c: &Connection, token: &str) -> Result<bool> {
    Ok(
        c.prepare_cached("SELECT 1 FROM search_terms WHERE term >= ?1 AND term < ?2 LIMIT 1")?
            .exists((token, upper_bound(token)))?,
    )
}

/// Library words within a small edit distance of `token` (as a whole word,
/// or as the start of a longer word), closest first
fn corrections(c: &Connection, token: &str) -> Result<Vec<String>> {
    let chars: Vec<char> = token.chars().collect();
    let n = chars.len();
    if n < 3 {
        return Ok(Vec::new());
    }
    let max = if n <= 5 { 1 } else { 2 };
    let mut candidates: Vec<String> = Vec::new();
    // Words sharing a trigram with the token
    let trigrams: Vec<String> = chars
        .windows(3)
        .map(|w| format!("\"{}\"", w.iter().collect::<String>().replace('"', "\"\"")))
        .collect();
    {
        let mut stmt = c.prepare_cached(
            "SELECT term FROM search_terms_fts WHERE search_terms_fts MATCH ?1 ORDER BY rank LIMIT 300",
        )?;
        let rows = stmt.query_map([trigrams.join(" OR ")], |r| r.get::<_, String>(0))?;
        for r in rows {
            candidates.push(r?);
        }
    }
    // Short words share few trigrams with their typos ("teh"/"the"): also try
    // words with the same first letter and a similar length
    if n <= 5 {
        let first: String = chars[..1].iter().collect();
        let mut stmt = c.prepare_cached(
            "SELECT term FROM search_terms WHERE term >= ?1 AND term < ?2 AND length(term) BETWEEN ?3 AND ?4 LIMIT 2000",
        )?;
        let rows = stmt.query_map(
            (&first, upper_bound(&first), n as i64 - 1, n as i64 + 4),
            |r| r.get::<_, String>(0),
        )?;
        for r in rows {
            candidates.push(r?);
        }
    }
    let mut scored: Vec<(usize, bool, String)> = Vec::new();
    for term in candidates {
        if term == token {
            continue;
        }
        let whole = edit_distance(token, &term, max);
        let prefix = {
            let tc: Vec<char> = term.chars().collect();
            if tc.len() > n {
                // The token may be the start of the word, typed with a typo
                [n, n + 1]
                    .iter()
                    .filter(|&&k| k <= tc.len())
                    .filter_map(|&k| edit_distance(token, &tc[..k].iter().collect::<String>(), max))
                    .min()
            } else {
                None
            }
        };
        let best = match (whole, prefix) {
            (Some(w), Some(p)) if p < w => Some((p, true)),
            (Some(w), _) => Some((w, false)),
            (None, Some(p)) => Some((p, true)),
            (None, None) => None,
        };
        if let Some((d, is_prefix)) = best {
            scored.push((d, is_prefix, term));
        }
    }
    scored.sort();
    scored.dedup_by(|a, b| a.2 == b.2);
    Ok(scored.into_iter().take(5).map(|s| s.2).collect())
}

fn fts_query(groups: &[Group]) -> String {
    groups
        .iter()
        .map(|g| {
            let alts: Vec<String> = g
                .alts
                .iter()
                .map(|a| format!("\"{}\"*", a.replace('"', "\"\"")))
                .collect();
            if alts.len() == 1 {
                alts[0].clone()
            } else {
                format!("({})", alts.join(" OR "))
            }
        })
        .collect::<Vec<_>>()
        // FTS5 has no implicit AND next to a parenthesized group
        .join(" AND ")
}

/// A one- or two-letter query matches most of the library through artist
/// and album names, which is noise: match titles only, and for one letter,
/// only titles that start with it (what a palette user means by "s").
fn fts_query_for(groups: &[Group]) -> String {
    if let [g] = groups {
        if !g.corrected && g.alts.len() == 1 {
            let t = g.original.replace('"', "\"\"");
            match g.original.chars().count() {
                1 => return format!("name : ^\"{t}\"*"),
                2 => return format!("{{name compact}} : \"{t}\"*"),
                _ => {}
            }
        }
    }
    fts_query(groups)
}

struct Candidate {
    kind: i64,
    item_id: i64,
    score: f64,
    matched: MatchKind,
    fuzzy: bool,
}

/// `a` with spaces removed equals / starts with `b` (already space-free)
fn nospace_cmp(a: &str, b: &str, prefix: bool) -> bool {
    let mut it = a.chars().filter(|c| *c != ' ');
    for bc in b.chars() {
        if it.next() != Some(bc) {
            return false;
        }
    }
    prefix || it.next().is_none()
}

struct QueryShape {
    joined: String,
    nospace: String,
    /// The query with each corrected word replaced by its best correction
    corrected_joined: Option<String>,
    corrected_nospace: Option<String>,
}

fn title_match(name: &str, compact: &str, groups: &[Group], q: &QueryShape) -> (MatchKind, bool) {
    if name == q.joined || nospace_cmp(name, &q.nospace, false) {
        return (MatchKind::Exact, false);
    }
    if name.starts_with(&q.joined) || nospace_cmp(name, &q.nospace, true) {
        return (MatchKind::Prefix, false);
    }
    if let (Some(cj), Some(cn)) = (&q.corrected_joined, &q.corrected_nospace) {
        if name == cj || nospace_cmp(name, cn, false) {
            return (MatchKind::Exact, true);
        }
        if name.starts_with(cj.as_str()) || nospace_cmp(name, cn, true) {
            return (MatchKind::Prefix, true);
        }
    }
    let words = || {
        name.split(' ')
            .chain(compact.split(' '))
            .filter(|w| !w.is_empty())
    };
    let mut in_title = 0;
    let mut fuzzy = false;
    for g in groups {
        if !g.corrected && words().any(|w| w.starts_with(&g.original)) {
            in_title += 1;
        } else if g
            .alts
            .iter()
            .any(|a| a != &g.original && words().any(|w| w.starts_with(a.as_str())))
        {
            in_title += 1;
            fuzzy = true;
        }
    }
    let any_corrected = groups.iter().any(|g| g.corrected);
    if in_title == groups.len() {
        (MatchKind::Words, fuzzy)
    } else if in_title > 0 {
        (MatchKind::Partial, fuzzy || any_corrected)
    } else {
        (MatchKind::Other, any_corrected)
    }
}

fn tier(m: MatchKind) -> f64 {
    match m {
        MatchKind::Exact => 6.0,
        MatchKind::Prefix => 5.0,
        MatchKind::Words => 4.0,
        MatchKind::Partial => 3.0,
        MatchKind::Other => 2.0,
    }
}

fn score(matched: MatchKind, fuzzy: bool, boost: f64, name: &str, q: &QueryShape) -> f64 {
    let t = if fuzzy {
        (tier(matched) - 2.0).max(1.0)
    } else {
        tier(matched)
    };
    // Among title matches, titles close to the query's length come first
    let closeness = if matched >= MatchKind::Words {
        100.0 * (q.joined.len() as f64 / name.len().max(1) as f64).min(1.0)
    } else {
        0.0
    };
    t * 1000.0 + boost.clamp(0.0, MAX_BOOST) + closeness
}

/// A document is in the owner's library (`library_only`)
const IN_LIBRARY: &str = "CASE d.kind
    WHEN 0 THEN EXISTS (SELECT 1 FROM tracks t WHERE t.id = d.item_id AND t.liked_at IS NOT NULL)
        OR EXISTS (SELECT 1 FROM playlist_items pi JOIN playlists p ON p.id = pi.playlist_id
                   WHERE pi.track_id = d.item_id AND p.library_rank IS NOT NULL)
        OR EXISTS (SELECT 1 FROM tracks t JOIN albums al ON al.id = t.album_id
                   WHERE t.id = d.item_id AND al.saved_at IS NOT NULL)
    WHEN 1 THEN EXISTS (SELECT 1 FROM albums WHERE id = d.item_id AND saved_at IS NOT NULL)
    WHEN 2 THEN EXISTS (SELECT 1 FROM artists WHERE id = d.item_id AND followed_rank IS NOT NULL)
    WHEN 3 THEN EXISTS (SELECT 1 FROM playlists WHERE id = d.item_id AND library_rank IS NOT NULL)
    ELSE 0 END";

fn run_query(
    c: &Connection,
    groups: &[Group],
    q: &QueryShape,
    library_only: bool,
) -> Result<Vec<Candidate>> {
    let sql = format!(
        "SELECT d.kind, d.item_id, d.name, d.compact, d.boost
         FROM search_fts JOIN search_docs d ON d.id = search_fts.rowid
         WHERE search_fts MATCH ?1{}",
        if library_only {
            format!(" AND ({IN_LIBRARY})")
        } else {
            String::new()
        }
    );
    let mut stmt = c.prepare_cached(&sql)?;
    let mut rows = stmt.query([fts_query_for(groups)])?;
    let mut out = Vec::new();
    while let Some(r) = rows.next()? {
        // Borrowed straight from SQLite's row buffer: no allocation per row
        let name = r.get_ref(2)?.as_str().unwrap_or_default();
        let compact = r.get_ref(3)?.as_str().unwrap_or_default();
        let (matched, fuzzy) = title_match(name, compact, groups, q);
        let score = score(matched, fuzzy, r.get(4)?, name, q);
        out.push(Candidate {
            kind: r.get(0)?,
            item_id: r.get(1)?,
            score,
            matched,
            fuzzy,
        });
    }
    Ok(out)
}

/// The best `k` by score (ties by id, so results are stable)
fn top(mut v: Vec<Candidate>, k: usize) -> Vec<Candidate> {
    let cmp = |a: &Candidate, b: &Candidate| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.item_id.cmp(&b.item_id))
    };
    if v.len() > k && k > 0 {
        v.select_nth_unstable_by(k - 1, cmp);
        v.truncate(k);
    }
    v.truncate(k);
    v.sort_by(cmp);
    v
}

pub(crate) fn search(c: &Connection, query: &str, opts: &SearchOptions) -> Result<SearchResults> {
    let mut results = SearchResults {
        query: query.to_string(),
        ..Default::default()
    };
    let folded = fold(query);
    let tokens: Vec<&str> = folded
        .split(' ')
        .filter(|t| !t.is_empty())
        .take(8)
        .collect();
    if tokens.is_empty() {
        return Ok(results);
    }
    let mut groups = Vec::with_capacity(tokens.len());
    // A word that matches nothing, not even as a typo: no library results
    // (only Liked Songs can still match, below)
    let mut impossible = false;
    for t in &tokens {
        if has_prefix(c, t)? {
            groups.push(Group {
                original: t.to_string(),
                alts: vec![t.to_string()],
                corrected: false,
            });
        } else {
            let fixes = corrections(c, t)?;
            if fixes.is_empty() {
                impossible = true;
                break;
            }
            groups.push(Group {
                original: t.to_string(),
                alts: fixes,
                corrected: true,
            });
        }
    }
    let shape = |groups: &[Group]| {
        let joined = tokens.join(" ");
        let nospace = tokens.concat();
        let corrected = groups
            .iter()
            .any(|g| g.corrected || g.alts.len() > 1)
            .then(|| {
                groups
                    .iter()
                    .map(|g| {
                        if g.corrected {
                            g.alts[0].clone()
                        } else {
                            g.alts
                                .iter()
                                .find(|a| **a != g.original)
                                .cloned()
                                .unwrap_or_else(|| g.original.clone())
                        }
                    })
                    .collect::<Vec<_>>()
            });
        QueryShape {
            joined,
            nospace,
            corrected_nospace: corrected.as_ref().map(|w| w.concat()),
            corrected_joined: corrected.map(|w| w.join(" ")),
        }
    };
    let mut q = shape(&groups);
    let mut candidates = if impossible {
        Vec::new()
    } else {
        run_query(c, &groups, &q, opts.library_only)?
    };
    if candidates.is_empty() && !impossible {
        // Every word is known but they don't meet: widen each with its typo corrections
        let mut widened = false;
        for g in groups.iter_mut().filter(|g| !g.corrected) {
            let fixes = corrections(c, &g.original)?;
            if !fixes.is_empty() {
                g.alts.extend(fixes);
                widened = true;
            }
        }
        if widened {
            q = shape(&groups);
            candidates = run_query(c, &groups, &q, opts.library_only)?;
            for cand in &mut candidates {
                if !cand.fuzzy {
                    cand.fuzzy = true;
                    cand.score -= 2000.0;
                }
            }
        }
    }
    if groups.iter().any(|g| g.corrected) || candidates.iter().any(|c| c.fuzzy) {
        results.corrected = q.corrected_joined.clone();
    }

    // Liked Songs, as a playlist
    let name = "liked songs";
    if q.joined.len() >= 2 && (name.starts_with(&q.joined) || q.joined == "songs") {
        let matched = if q.joined == name {
            MatchKind::Exact
        } else if name.starts_with(&q.joined) {
            MatchKind::Prefix
        } else {
            MatchKind::Words
        };
        candidates.push(Candidate {
            kind: DOC_PLAYLIST,
            item_id: -1,
            score: score(matched, false, 400.0, name, &q),
            matched,
            fuzzy: false,
        });
    }

    let mut by_kind: [Vec<Candidate>; 4] = Default::default();
    for cand in candidates {
        if let Some(bucket) = by_kind.get_mut(cand.kind as usize) {
            bucket.push(cand);
        }
    }
    let [tracks, albums, artists, playlists] = by_kind;
    let hit = |cand: &Candidate| (cand.score, cand.matched, cand.fuzzy);
    for cand in top(tracks, opts.tracks) {
        if let Some(item) = track_by_id(c, cand.item_id)? {
            let (score, matched, fuzzy) = hit(&cand);
            results.tracks.push(Hit {
                item,
                score,
                matched,
                fuzzy,
            });
        }
    }
    for cand in top(albums, opts.albums) {
        if let Some(item) = album_by_id(c, cand.item_id)? {
            let (score, matched, fuzzy) = hit(&cand);
            results.albums.push(Hit {
                item,
                score,
                matched,
                fuzzy,
            });
        }
    }
    for cand in top(artists, opts.artists) {
        if let Some(item) = artist_by_id(c, cand.item_id)? {
            let (score, matched, fuzzy) = hit(&cand);
            results.artists.push(Hit {
                item,
                score,
                matched,
                fuzzy,
            });
        }
    }
    for cand in top(playlists, opts.playlists) {
        let item = if cand.item_id == -1 {
            liked_songs(c)?
        } else {
            playlist_by_id(c, cand.item_id)?
        };
        if let Some(item) = item {
            let (score, matched, fuzzy) = hit(&cand);
            results.playlists.push(Hit {
                item,
                score,
                matched,
                fuzzy,
            });
        }
    }

    // Group order and the overall best (on equal scores: artist, playlist, album, track)
    let mut heads: Vec<(f64, u8, SearchKind)> = Vec::new();
    if let Some(h) = results.artists.first() {
        heads.push((h.score, 0, SearchKind::Artist));
    }
    if let Some(h) = results.playlists.first() {
        heads.push((h.score, 1, SearchKind::Playlist));
    }
    if let Some(h) = results.albums.first() {
        heads.push((h.score, 2, SearchKind::Album));
    }
    if let Some(h) = results.tracks.first() {
        heads.push((h.score, 3, SearchKind::Track));
    }
    heads.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    results.order = heads.iter().map(|h| h.2).collect();
    results.best = results.order.first().and_then(|k| match k {
        SearchKind::Track => results
            .tracks
            .first()
            .map(|h| wrap(h, SearchItem::Track(h.item.clone()))),
        SearchKind::Album => results
            .albums
            .first()
            .map(|h| wrap(h, SearchItem::Album(h.item.clone()))),
        SearchKind::Artist => results
            .artists
            .first()
            .map(|h| wrap(h, SearchItem::Artist(h.item.clone()))),
        SearchKind::Playlist => results
            .playlists
            .first()
            .map(|h| wrap(h, SearchItem::Playlist(h.item.clone()))),
    });
    Ok(results)
}

fn wrap<T>(h: &Hit<T>, item: SearchItem) -> Hit<SearchItem> {
    Hit {
        item,
        score: h.score,
        matched: h.matched,
        fuzzy: h.fuzzy,
    }
}

fn liked_songs(c: &Connection) -> Result<Option<PlaylistSummary>> {
    let count: u32 = c.query_row(
        "SELECT COUNT(*) FROM tracks WHERE liked_at IS NOT NULL",
        [],
        |r| r.get(0),
    )?;
    let owner_id = crate::db::get_meta(c, "owner_id")?.unwrap_or_default();
    let owner_name = crate::db::get_meta(c, "owner_name")?.unwrap_or_else(|| owner_id.clone());
    Ok(Some(PlaylistSummary {
        uri: LIKED_SONGS.to_string(),
        name: "Liked Songs".to_string(),
        description: String::new(),
        owner_id,
        owner_name,
        images: Vec::new(),
        cover_albums: Vec::new(),
        total_tracks: count,
        kind: PlaylistKind::LikedSongs,
        owned: true,
        collaborative: false,
        in_library: true,
        snapshot_id: String::new(),
        folders: Vec::new(),
        modified_at: None,
    }))
}
