# Issues

Defects found while building Markify. Strike an item through (with the fixing commit) instead of deleting it.

- Shot windows take real input. A headless shot once came back with a song playing: the real cursor sat over the first row while the PopUp window was on screen, so a stray click reached it. Shots are otherwise deterministic (two re-runs came back idle). Work-around: re-run the shot. A fix would be to ignore mouse input while `MARKIFY_SHOT` is set.
- ~~The dev `palette:<q>` step didn't filter: `InputState::set_value` emits no change event, so the palette's query stayed empty (review round 1 read this as "⌘K doesn't filter").~~ Fixed in a65cd4d.
- ~~The dev `keys:` step crashed the app ("cannot update MarkifyApp while it is already being updated"): it dispatched keystrokes inside the app's own update.~~ Fixed: keystrokes are dispatched with `window.defer`.
- ~~The dev `toast` step showed canned text ("Playing next: Under the Heart") that didn't match the queue (review P0-4).~~ Fixed: `toast:<n>` plays row n next for real.
- ~~Queue rows were squeezed by the panel's flex column (43 pt pitch instead of 52, review P1-13).~~ Fixed in 773fe9c (`flex_none`).
- The art wash follows the page's scroll offset, read during render. A scroll that doesn't re-render the app view would leave the wash where it was until the next render. Not seen in shots; check in the live app.
- **Spotify refuses audio keys for this account** (live layer, 2026-12-05). Every audio-key request from librespot 0.8 gets "error audio key 0 1", for every track, file format and retry, so no Spotify audio can be decrypted and nothing plays. This is server-side and matches librespot#1649 (open; Spotify is phasing out that key path). PR #1763's retries don't help with code 1. Mitigation in 488c73a: the live player checks one key before loading, then reports a clear error and stays on the track instead of downloading every file and skipping through the queue. Library, search and artwork are unaffected. Not fixed.
- **The public Web API answers 429 around the clock** with librespot's shared client id (Retry-After about 59 s on every call), so the live layer doesn't use it. Data comes from spclient and pathfinder instead (see `crates/markify-core/src/api/mod.rs`). Not a Markify bug; recorded so nobody switches back to the Web API.
- ~~Queue "Clear" showed when only the album or playlist's own songs were left, and cleared those too; it hid in some states where songs were queued (Neon P0-2).~~ Fixed in 72cbaf1: Clear sits on "Next in queue", shows only when something was queued by hand, and clears only that.
- ~~The scrubber drew an accent sliver at 0:00: a fill thinner than the line's rounded ends (Neon P2-1).~~ Fixed in 72cbaf1.
- ~~Long names broke page headers: titles clipped mid-word with no ellipsis, and a long artist list ran off the edge and wrapped the facts onto a line starting with "·".~~ Fixed in 79871b5.
- ~~A row whose title filled the line hid its explicit mark and lost the ellipsis.~~ Fixed in 79871b5.
- ~~The facts line padded a short lead ("You") to 60 pt.~~ Fixed in 3476c28.
- ~~**Library sync: an entry removed upstream while a sync is paused can survive one resumed sync.** The resumed sync starts the collection from the top but only sees the removal on the next full read; the next full sync drops it. Low impact (one stale row until then). From the library verifier, 2026-12-05.~~ Fixed in c37bba9: a read that starts over from the top takes a new scan generation.
- **Library sync: unknown or taken-down tracks cost extra requests on every sync.** Metadata lookups that come back empty aren't remembered, so each sync asks again. Fix in core: cache misses (with a TTL). From the library verifier, 2026-12-05.
- ~~Sidebar playlist rows squeezed to fit a long list instead of scrolling (seen with 24 playlists from the mirror's fake).~~ Fixed in aeb898e (`flex_none`).
- **The bar's sliders and the page's chevrons are untested by hand.** Shots can't drive a mouse: dragging the seek line and volume (c2a9088) and clicking back/forward over the drag band were checked by code and by the held state (`scrub:<permille>`) only. Same for the spring-loaded queue drop (5590147).
- ~~Playing from Liked Songs dropped its context: the queue said "Next from your selection", the sidebar row had no speaker, and the page's play button started over instead of pausing (Neon P2-11).~~ Fixed in 63d9412.
- ~~j/k, ⌘A and the header copied the whole page's track list to count it (17,000 clones per key press on a big Liked Songs).~~ Fixed in d319589 (`page_track_count`).
- ~~Ghost rows with art had a number column in front, 38 pt right of the real rows (playlist loading and search).~~ Fixed in fd7842d.
- ~~Now Playing: esc / F / L with the cover menu open left the menu floating over the page; the view drew 24 frames a second while paused.~~ Fixed in 40d6b25.
- ~~j/k scrolled to the row above the cursor: `rows_start` didn't count the band above the page, so at the bottom edge the cursor row could sit just out of view.~~ Fixed in f4878c7.
