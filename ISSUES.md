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
- ~~Lyrics: a stamp past u32 milliseconds panicked debug builds (`[71582:47.00]Hello there`), at `lrc.rs:161`, `assemble.rs:124/202` and `lyricsfile.rs:98` (verifier, 2026-12-05).~~ Fixed: every parsed time is held under 24 h, `assemble` drops lines that start more than 10 s past the track's end, the arithmetic saturates, and `tests/hostile.rs` throws 12,000 generated and mangled documents at the three parsers.
- ~~Lyrics cache: expired files were never deleted and nothing capped the directory (verifier, 2026-12-05).~~ Fixed: `source::prune` removes expired files and then the oldest past 5,000 files or 64 MB, on its own thread, when a process first uses the cache and every 64 writes.
- ~~The dev step `lyrics:<seconds>` opens the lyrics but ignores its argument (verifier, 2026-12-05).~~ Fixed by the UI lead in `c555418`: the step seeks, decimals allowed.
