# Wiring the library mirror to core and the app

`markify-library` keeps a SQLite mirror of the owner's library: Liked Songs, saved albums, followed
artists, playlists and their items, recent plays, and "Made for you". The UI reads the mirror
(well under a millisecond per page, offline). A sync on a background thread keeps it current, and
only changed things are fetched again.

This document covers:

1. How sync reads Spotify through core's `Live` (the adapter).
2. Exactly how each field of core's model maps.
3. The app-side recipe.
4. One decision the owner needs to make: where the adapter lives.

The adapter and the app side are complete, checked sources:

- [`library-integration/live_source.rs`](library-integration/live_source.rs): `LiveLibrarySource`, the typed source over `Live`.
- [`library-integration/app_side.rs`](library-integration/app_side.rs): the database path, `start_sync`, and `MirrorSource`, a core `Source` that answers from the mirror.
- [`library-integration/check.sh`](library-integration/check.sh) compiles both against the real `markify-core` and `markify-library` and runs their offline tests. It uses a throwaway crate under `target/`; nothing connects to Spotify. It currently gives 4 passing tests and no clippy warnings.

## Where the adapter lives (decided: the app crate)

`live_source.rs` and `app_side.rs` go into the app crate, e.g.
`crates/markify/src/library/{live_source,app_side}.rs`, with `markify-library` as a dependency of
`markify`. The UI lead owns that move. `markify-library` stays free of librespot and of
`markify-core`. Until the move, `check.sh` keeps both files compiling and tested against the real crates.

## How sync reads Spotify through core

`Library::sync_typed(&LiveLibrarySource::new(live), &opts, &mut progress)` runs these phases. Each one
says what it costs on a no-change sync.

| Phase | Core call | Incremental how | No-change cost |
|---|---|---|---|
| Profile | `Source::me` (cached by `Live`) | An account change wipes the store | 0–1 |
| Made for you | `Live::made_for_you` (pathfinder home feed) | Marks feed playlists personalized; drops ones gone from the feed | 1 |
| Playlists | `Live::rootlist` (all of it, with revisions and folders) | Order, names, folders, revisions | 1 (+1 per 200 playlists) |
| Liked Songs + saved albums | `Live::collection_page("collection", token)`, read **once** for both | Adds new ones, removes ones gone (see below); looks up only URIs not stored | `(liked + albums) / 300` pages |
| Followed artists | `Live::collection_page("artist", token)` | Same | 1 |
| Recently played | `Live::recent_contexts` | New plays only (`played_at` after the last one) | 1 |
| Playlist items | `Spclient::playlist_contents(uri)` | Only playlists whose revision changed (feed mixes without a revision: every 12 h) | 0 |
| Lookups | `Metadata::tracks` / `albums_with_tracks` / `artists` | Only objects the store doesn't have | 0 |

The engine for this source works as follows:

- **No newest-first reads, and no change feed yet.** Core's collection pager is oldest first, and core has no "changes since" call. So each sync reads every collection page. Removals are found by generation: an entry not seen in a complete read is gone.
- **Cost of that read.** It's the one cost that grows with the library: about 60 pages at 17k liked songs. In the 20k benchmark through the core-shaped fake it took 63 requests and 0.8 s with no network latency.
- **How core could make it 1–2 requests.** The pager already returns a `sync_token`. If core adds the delta call that goes with it, the adapter can set `SourceCaps::saved_changes` and answer `PageAt::ChangesSince(token)`. The engine and its tests already support that (`a_change_feed_reads_one_page_per_collection`).
- **Resumable.** A sync interrupted mid-playlist, or mid-collection with a source whose tokens last, continues from the page it stopped at (`an_interrupted_sync_resumes_where_it_stopped`). For core's collection pager, the adapter only uses page tokens issued during the same sync, so an interrupted collection is read again from the top. See risk 1 under "Asks for core".
- **Lookups are skipped for stored objects.** Tracks match by URI or by the URI they were relinked from. Albums must be complete, and artists must have been seen as full objects. After the first sync, a resync with nothing new makes zero metadata requests.
- **Playlist revisions.** A rootlist revision equal to the stored one means no items request. In the 20k benchmark, the first sync made 422 requests and looked up 20,679 objects. The no-change resync made 63 requests (all collection pages), looked up nothing, and fetched no playlists.

### Mapping, field by field

**Collections** (`CollectionPage { items: Vec<CollectionItem>, next_page_token, sync_token }`):

| Core | Library (`ingest::Saved<T>`) |
|---|---|
| `uri` (`spotify:track:` and `spotify:local:` → Liked Songs, `spotify:album:` → saved albums, `spotify:artist:` in set `artist`) | `uri` |
| `added_at` (seconds, 0 = unknown) | `added_at: Option<Millis>` (`secs * 1000`, `None` for 0) |
| `is_removed` | `removed` (ignored in full reads, applied in change reads) |
| `next_page_token` (empty on the last page) | `next: Option<String>` (pages without the wanted kind are skipped) |
| `sync_token` | `sync_token` (stored; used once core has a delta call) |

**Track** (`model::Track`, from `Metadata::tracks`, keyed by the URI asked for):

| Core | Library (`ingest::Track`) |
|---|---|
| `uri` | `uri` (the URI Spotify serves) |
| *the URI asked for*, when different | `linked_from`: relinked tracks keep matching Liked Songs and playlists that hold the old id |
| `name`, `artists[{uri,name}]`, `duration_ms`, `explicit`, `track_number`, `disc_number` (≥ 1) | same |
| `album {uri, name, art}` | `album: Some(AlbumRef { uri, name, images })`. Type, date and count come from the album lookup |
| `playable` (market restrictions, alternatives considered) | `playable` |
| local file: `spotify:local:artist:album:title:secs` (built by `metadata::local_track`) | uri kept; artist name without URI; album name without URI; `playable: false` |
| *(no popularity)* | `popularity: None` |

Tracks metadata doesn't know (taken down) come back missing. Their playlist entry keeps its
position but shows no row, and the playlist's track count still includes it.

**Album** (`Metadata::albums_with_tracks` → `(model::Album, Vec<track uri>)`; tracks via `Metadata::tracks`):

| Core | Library (`ingest::Album`) |
|---|---|
| `uri`, `name`, `artists`, `label` | same |
| `art: Art::Urls(Vec<(url, width)>)` (largest first) | `images: Vec<Image { url, width }>` (same order) |
| `kind: AlbumKind::{Album, Single, Ep, Compilation}` | `album_type: "album" / "single" / "ep" / "compilation"` |
| `year: Option<u16>` | `release_date: Some("YYYY")` |
| `total_tracks` (= number of track URIs) | `total_tracks`: the number of tracks found (so an album with a dead track still counts as complete) |
| track URIs | `tracks`: the looked-up tracks, in disc and track order. The album page is complete offline |

**Artist** (`Metadata::artists` → `ArtistMeta.artist`): `uri`, `name`, `art` → `images`, `followers`
and `genres` (both empty from core today; the store keeps what it has).

**Playlist in the rootlist** (`RootEntry { playlist, owner_id, revision, folders }`):

| Core | Library (`ingest::Playlist`) |
|---|---|
| `playlist.uri`, `name`, `description`, `track_count`, `art` | same (`art` → `images`) |
| `owner_id` | `owner_id`: own vs followed comes from comparing it with `me().id` |
| `playlist.owner` (display name; `Live::rootlist` fills it for the owner's own) | `owner_name` (falls back to `owner_id`) |
| `revision` | `revision`: items are fetched again only when it changes |
| `folders` (outermost first) | `folders: Some(..)` (`Some(vec![])` = top level; `None` = source doesn't know, as on the Web API) |
| *(order in the rootlist)* | sidebar order |

**Playlist items** (`PlaylistContents.items: Vec<PlaylistItemRef { uri, added_at, added_by }>`; core follows truncated responses):

| Core | Library (`ingest::PlaylistItem`) |
|---|---|
| `uri` (track, local, episode) | `uri`: episodes are skipped (they keep their position) |
| `added_at` seconds | `added_at` ms |
| `added_by` (empty = unknown) | `added_by: Option` |

**Made for you** (`Live::made_for_you` → `Vec<model::Playlist>`, from pathfinder):

- `personalized: Some(true)`, `owner_id: "spotify"` (the feed lists only Spotify's own), and `revision: ""`.
- **No revision means a timer.** Their items are read when first seen, then again every 12 h (`SyncOptions::unknown_revision_refresh`). A re-read that finds the same items doesn't move the playlist in "recently changed".
- **The feed decides, not names.** Once a feed has been read, Spotify-owned playlists in the rootlist that aren't in it count as editorial, whatever their name. "Daily Mix"-style name guessing is only a fallback for sources without a feed (the Web API). The `37i9dQZF1E…`/`…EVX…`/`…F1F…` personal-mix id ranges still count as personalized.
- **Unsaved mixes.** A mix only in the feed (not saved to the library) is stored and shows on Home, but not in the sidebar.

**Recently played** (`Live::recent_contexts` → `RecentContext { uri, played_at_ms, last_track_uri }`).
Each context becomes one play: `track_uri = last_track_uri`, `played_at`, and `context_uri`. Contexts
without a last track are skipped. The owner's collection context (`spotify:user:…:collection`)
maps to Liked Songs.

**Errors** (`source_error`):

- Core's typed `api::NotFound` → `NotFound`, and `api::RateLimited { retry_after }` → `RateLimited`.
- Otherwise the status in librespot's message (`… { Response status code: 404 Not Found }`) or its kind text: 404 → `NotFound`, 401 → `Unauthorized`, 403 → `Forbidden`, 429 → `RateLimited` (5 s), any other ≥ 400 → `Http`.
- Anything else → `Network` (retried a few times).
- A playlist that fails with 404/403 becomes a warning, and the sync carries on. `Unauthorized` stops the sync; the next one resumes.

## App-side recipe

All of it is in [`app_side.rs`](library-integration/app_side.rs). In the app:

1. **One database, opened at `library_path()`.** That's `markify_core::session::support_dir().join("library.sqlite3")`, which is `~/Library/Application Support/markify/library.sqlite3`. It sits next to librespot's credentials cache, as its own file; it never reads or copies the credentials.

2. **One handle for the UI on the main path.** In `session::live()`, wrap the existing source:
   ```rust
   let live_source: Arc<dyn Source> = Arc::new(LiveSource { live: live.clone() });
   let mirror = Arc::new(MirrorSource::open(&library_path(), live_source)?);
   // Start { source: mirror.clone(), .. }
   ```
   - `MirrorSource` implements core's `Source`, so the views don't change.
   - Playlists, saved albums, followed artists, Liked Songs (and its preview), recent plays and Made for you come from SQLite once a sync has finished.
   - Albums and playlists come from SQLite when the mirror has them complete. Otherwise, and before the first sync finishes, it falls through to `Live`.
   - Catalog search and artist pages always go to `Live`.
   - `mirror.library()` gives the `Library` for what the trait doesn't cover: the command palette's `search()` (typo-tolerant, under 5 ms), `liked_uris()` for heart columns, `home()`, and `record_play()` (call it when a track starts, so "Jump back in" updates at once).
   - In fixture mode, skip the mirror (or sync it from `markify_library::fake`).

3. **Sync on a background thread.** At startup (and then, say, every 15 minutes and on window focus):
   ```rust
   let sync = start_sync(library_path(), move || live.get()); // live: Arc<Shared<Live>>
   ```
   It opens its own `Library` (its own SQLite connection). In WAL mode the UI's reads never wait for it. Run one sync at a time.

4. **Progress and done signals to the UI.** `sync.events` is an `mpsc::Receiver<SyncEvent>`.
   - Drain it from a GPUI task, e.g. `cx.spawn` polling `try_recv` every 100 ms, or a `smol` channel if the app prefers.
   - `Progress(SyncProgress { phase, done, total, detail })` arrives after every page. Show it as a quiet status line ("Syncing your library: Liked Songs 3,000 / 17,000").
   - `Done(Ok(report))`: call `mirror.mark_synced()`, then reload the views (sidebar, Home, open page). `report.warnings` lists skipped playlists.
   - `Done(Err(_))`: keep showing the mirror. A failed or cancelled sync picks up next time: a playlist from the page it stopped at, a collection from the top. Map "unauthorized" to the app's `Problem::SignedOut`.

5. **Cancel on quit.** Call `sync.cancel.store(true, Relaxed)`, then `sync.thread.join()`. The sync stops at the next page boundary, with the database consistent.

6. **Sign-out.** Call `mirror.library().clear()`. A different account on the next sync wipes the store by itself.

## Asks for core

### 1. A collection delta call

Today every sync reads every page of the collection pager: about 60 requests at 17k liked songs,
even when nothing changed. The pager already returns a `sync_token`. The call that goes with it
returns only what changed since that token.

What librespot-protocol 0.8.0 defines (`proto/collection2v2.proto`, from Spotify 1.2.52):

```proto
message DeltaRequest {
    string username = 1;
    string set = 2;              // "collection" (tracks + albums) or "artist"
    string last_sync_token = 3;  // the sync_token of the last PageResponse or DeltaResponse
}

message DeltaResponse {
    bool delta_update_possible = 1;     // false: the token is too old, read the pages again
    repeated CollectionItem items = 2;  // what changed: uri, added_at (s), is_removed, context_uri (4)
    string sync_token = 3;              // hand back next time
}
```

**The ask.** In `api/collection.rs`, next to `encode_page_request`/`decode_page_response`:

```rust
pub struct CollectionDelta { pub possible: bool, pub items: Vec<CollectionItem>, pub sync_token: String }

impl Spclient {
    /// What changed in a collection set since `last_sync_token`
    pub fn collection_delta(&self, set: &str, last_sync_token: &str) -> Result<CollectionDelta>;
}
impl Live {
    pub fn collection_delta(&self, set: &str, last_sync_token: &str) -> Result<CollectionDelta>;
}
```

The details:

- **Endpoint: `POST /collection/v2/delta` on spclient.** This is an inference: it follows the sibling `POST /collection/v2/paging` (the path core already calls). It is not confirmed. The proto names the messages, but neither librespot nor any source on this machine calls the endpoint. Confirm it with one read-only call on the Mac.
- **Content type: `application/vnd.collection-v2.spotify.proto`**, the same as paging. Add it to `ReadEndpoint` as `CollectionDelta`, so the read allowlist stays explicit.
- **Request:** the three `DeltaRequest` fields, encoded by hand like `PageRequest`.
- **Response:** field 1 is a varint bool; field 2 holds repeated items with the same decoder as paging (field 4 can be ignored); field 3 is a string.

The first real call should answer four questions:

1. Does the path answer?
2. Does a fresh token with no changes give `possible = true` and no items?
3. After a like and an unlike made in the official client (not by Markify), do the items show one added entry with its `added_at`, and one with `is_removed = true`?
4. How old can a token get before `possible = false`, or before the call errors?

**What the library side does with it.** The engine and its tests are ready (`a_change_feed_reads_one_page_per_collection`). The adapter change is small:

- `caps().saved_changes = true`.
- In `collection()`, answer `PageAt::ChangesSince(token)` with one `collection_delta(set, token)`, cached per sync like the pages. Liked Songs and saved albums share the set.
- Filter by prefix, and return `Page { items, next: None, sync_token }`.
- Return `SourceError::NotFound` when `possible` is false. The engine then reads that collection in full, as it does today.

### 2. Two things to check on the first real sync

Neither can be tested from lemonstuff. Both are handled so that the app degrades instead of breaking.

**Risk 1: page tokens staying valid between syncs.** If a sync stops mid-collection (quit, sign-out, network), the engine saves the next page token to resume with. We don't know how long the pager's tokens last. An expired one might fail, or worse, return a short or empty page that looks like the end of the collection; the engine would then treat everything after it as removed.

- *Handled:* `LiveLibrarySource` uses only page tokens issued during the same sync, and refuses older ones with `NotFound` without asking Spotify. The engine then reads that collection from the top (`an_interrupted_collection_restarts_instead_of_reusing_old_tokens`).
- *Cost:* one full read (about 60 pages) after an interrupted sync.
- *Removals while paused:* reading from the top starts a new scan generation. An entry read before the pause and removed during it is dropped by that read (`a_collection_read_again_from_the_top_drops_what_was_removed_meanwhile`).
- *Degrade:* nothing for the app to do. Playlists still resume at their page, since their reads don't use these tokens.
- *Within one sync:* if a token fails with a 4xx other than 401, the engine also restarts that collection from the top.
- *Check on the Mac:* the first sync's log has no `resuming failed` lines, and Liked Songs' count matches the official client's.

**Risk 2: the playlist endpoint serving the feed's mixes.** Made for you mixes (`spotify:playlist:37i9dQZF1E…`, and `37i9dQZEVX…`/`37i9dQZF1F…`) come from the pathfinder feed. Their items are read with `Spclient::playlist_contents` (`/playlist/v2/playlist/{id}`). Spotify might not serve some of its own mixes there.

- *Handled for 404/403:*
  - The mix gets a warning in `SyncReport.warnings` (`playlist "Daily Mix 1": not found`), and the rest of the sync carries on.
  - It isn't asked for again until its revision changes. Feed mixes have no revision, so that's after 12 h.
  - It stays on Home (the feed listed it). Its page reports `complete = false`: a playlist whose last fetch failed never counts as complete, even with items stored from before.
- *Handled for 5xx:*
  - The sync retries with backoff (`SyncOptions::max_retries`, 5 by default).
  - If it still fails, the playlist keeps its old items and is marked incomplete. The sync records a warning (`…: trying again later`) and carries on, so later playlists, cleanup and the search index still run.
  - It's asked for again after an hour.
  - This applies to any playlist, not only mixes (`server_errors_on_one_playlist_dont_stop_the_sync`).
- *Degrade in the app:*
  - Opening such a playlist, `MirrorSource::playlist` sees the page isn't complete and asks `Live::playlist`, which uses the same endpoint.
  - If that fails too, show the playlist's header with an empty state ("Spotify doesn't list this mix's tracks here"), not an error page.
  - If every mix fails, hide the Made for you section rather than show cards that can't open.
- *The better fix, if mixes do fail:* read their items through pathfinder's playlist query (the web player's way), and pass that to the library as the items of feed mixes.
- *Check on the Mac:* `SyncReport.warnings` after the first sync, and that a Daily Mix opens from Home with its tracks.

## The other way in: the Web API

`Library::sync(&WebApiSource(api), ..)` still works. It reads `api.spotify.com/v1` newest first with
offsets, and stops at the first known item, so a no-change sync costs about 12 requests. It's of no
use here, because Spotify answers librespot's client id with 429 around the clock (see core's
`api` module docs). It stays as the reference implementation and test path. Both paths run the
same engine and the same tests, and the 20k benchmark runs through both.

## Writing another source

Implement `markify_library::TypedLibrarySource`:

- Seven required methods: `me`, `liked_tracks`, `saved_albums`, `followed_artists`, `playlists`, `playlist_items`, `recently_played`.
- Optional lookups: `tracks`, `albums`, `artists`, `album_tracks`, `made_for_you`. They default to `Unsupported`; without lookups, only objects the pages carry are stored.
- `caps()` tells the engine how to read:
  - offsets or cursors;
  - newest first (enables early stop and bisection);
  - a change feed;
  - the lookup batch size.
- `fake::FakeClient` is a complete example that behaves like core's endpoints.
