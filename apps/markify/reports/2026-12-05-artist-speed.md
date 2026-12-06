# Artist pages, faster (2026-12-05)
Branch: artist-speed   Build: passing   Tests: workspace passing (`MARKIFY_FIXTURE=1 MARKIFY_NO_SYNC=1`), clippy clean

The owner asked: "how are we fetching artists rn? its kinda slow? is it mostly waiting for the api?"

Yes, it was all waiting. An artist page made four or five metadata lookups one after another
(artist, top tracks, albums, compilations, singles), each one a 70-110 ms round trip. Decoding
the protobuf took under 2 ms per page, and no request was rate limited (no 429s or retries in
any run). After the data arrived, covers took as long again or longer.

## Measured

Three followed artists (`markify-cli artist-sample`): Kian Parikh (13 singles), Lana Del Rey
(12 albums, 64 singles) and Ed Sheeran (21 albums, 128 singles). All runs used
`markify-cli page <uri>` with `MARKIFY_NO_SYNC=1`, three runs each, nothing else running.

**Warm** means the page was loaded after another artist's, so connections and tokens were
ready, as in the running app (`--warm <uri>`):

| Artist | Before | After |
|---|---|---|
| small (13 releases) | 230, 230, 232 ms | 166, 145, 143 ms |
| mid (76 releases) | 407, 331, 335 ms | 188, 192, 193 ms |
| big (149 releases) | 360, 350, 372 ms | 260, 208, 237 ms |
| any, fetched in the last 10 min | 0 ms (metadata cache) | 0 ms, and drawn without a loading frame |
| any, after resting on its link | full fetch on click | usually 0 ms (prefetched) |

Before, one warm load broke down as: artist 69-106 ms, top tracks 71-86 ms, albums 76-105 ms,
compilations 0 ms (none of the three had any), singles 75-124 ms. After: artist 66-109 ms,
then top tracks and every release side by side in 77-154 ms.

**Cold** means the first request of a fresh process. It includes about 450 ms of
connection setup (spclient address, login token, client token, TLS). The app pays this once,
on its first request to Spotify:

| Artist | Before | After |
|---|---|---|
| small | 605, 612, 621 ms | 619, 600, 600 ms |
| mid | 780, 751, 712 ms | 666, 624, 625 ms |
| big | 729, 828, 766 ms | 624, 628, 690 ms |

**Covers**, cold, through an empty cache (`markify-cli artist-covers <uri>`). The first
screen is the picture, five songs and six cards.

| Artist | First screen | Whole page, 4 fetchers (before) | Whole page, 8 fetchers (after) |
|---|---|---|---|
| small (19 covers) | 204-227 ms | 268-287 ms | 207-257 ms |
| mid (78 covers) | 171-197 ms | 732-1170 ms | 572-709 ms |
| big (87 covers) | 112-467 ms | 1402-2394 ms | 785-854 ms |

### Why not pathfinder's `queryArtistOverview`

It's one request, but a slow one. Warm, it took 301-528 ms (small), 371-567 ms (mid) and
417-1087 ms (big), while pathfinder's base round trip is about 100 ms
(`queryArtistDiscographySingles`, limit 10: 92-105 ms). The server builds related artists,
appears-on, playlists, merch and concerts for that answer. It also has only 10 albums and 10
singles, and its top tracks have no album name or cover sizes, so a page would still need more
requests. The metadata path in two round trips is faster.

## Done

- `1680cf7` Pathfinder's hash scraper works again (see ISSUES.md: the page now links the
  stylesheet first, so every stale-hash refresh failed). It also reads the artist route's chunk.
  `queryArtistOverview` and the discography queries are in the defaults.
- `7e8482d` `Live::artist` looks up the artist, then fetches the top tracks and all releases
  (up to 60 of each kind, at most 180, one metadata batch) side by side. That's two round trips
  instead of four or five.
- `e1c992a` Eight cover fetchers instead of four.
- `e5bcaf6` In the app:
  - Artist pages fetched in the last 10 minutes (24 kept) draw at once, with no loading frame,
    on Back, Forward or a second visit.
  - Resting the pointer on an artist's name (in song rows, the bar, Now Playing) or card, or
    moving the keyboard's card to one, for 150 ms fetches their page. One prefetch runs at a
    time, at most 12 a minute. It also warms the first screen's covers.
  - A click while that prefetch runs waits for it instead of fetching again.
  - hearth's `LinkText` gained `on_hover_link` (from, to).
- `0e55be2`, `6ad9335` Measurement: debug-level timing per round trip and per decode;
  `markify-cli artist-sample`, `artist-covers`, `pathfinder <op> <json> <out> [warm-uri]` and
  `page --warm --twice`; debug logs for how a page was had.

Checked on lemonstuff with `MARKIFY_FIXTURE_PAGE_DELAY=800` and `RUST_LOG=markify=debug`. The run
hovered then clicked after the prefetch finished, hovered then clicked during it, reopened a
visited page, and clicked without resting. The log showed `fetched lately`,
`waiting for its prefetch` → `ready, showing it`, `fetched lately`, and `loading`. Nothing on
the page looks different.

Not done on purpose:
- **Showing the header and top tracks before the discography.** The discography now arrives in
  the same round trip as the top tracks, 0-50 ms apart. Drawing them separately would make the
  grids pop in under the songs for no visible gain.
- **A disk cache for artist pages.** The data is 150-250 ms warm, and prefetching hides most of
  that. Covers are already on disk. Not worth the staleness and the serializing.

## Screenshots

![artist page](2026-12-05/artist-speed-artist.png)
![after the prefetch run](2026-12-05/artist-speed-prefetched.png)

## What pathfinder's artist overview has that Markify doesn't use yet

- Monthly listeners, followers, world rank and top cities.
- Related artists ("Fans also like"): 20 of about 40, with pictures.
- Appears on: 20 releases, with the total.
- Popular releases (10 of 20), and the latest release with day precision.
- The header image (wide, up to 1920×1080), the avatar's extracted colour, a gallery, and a
  colour set for the page.
- Biography, external links, the pinned item, the artist's own playlists, and "Featuring" and
  "Discovered on" playlists.
- Verified status, music videos, and merch and concerts.

## Questions for the owner

- Should the first artist click after launch pay connection setup (~450 ms)? It does only when
  nothing else has asked Spotify for anything yet (no sync running, Home from the mirror).
  Warming the session at startup would remove it.

## Next run should start with

- "Fans also like" (TODO.md): fetch `queryArtistOverview` after the page draws.
