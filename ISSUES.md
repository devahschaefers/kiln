# Issues

Defects found while building Markify. Strike an item through (with the fixing commit) instead of deleting it.

- Shot windows take real input. A headless shot once came back with a song playing: the real cursor sat over the first row while the PopUp window was on screen, so a stray click reached it. Shots are otherwise deterministic (two re-runs came back idle). Work-around: re-run the shot. A fix would be to ignore mouse input while `MARKIFY_SHOT` is set.
- ~~The dev `palette:<q>` step didn't filter: `InputState::set_value` emits no change event, so the palette's query stayed empty (review round 1 read this as "⌘K doesn't filter").~~ Fixed in 2b0f0c1-era commit "⌘K ranks, groups and highlights".
- ~~The dev `keys:` step crashed the app ("cannot update MarkifyApp while it is already being updated"): it dispatched keystrokes inside the app's own update.~~ Fixed: keystrokes are dispatched with `window.defer`.
- ~~The dev `toast` step showed canned text ("Playing next: Under the Heart") that didn't match the queue (review P0-4).~~ Fixed: `toast:<n>` plays row n next for real.
- ~~Queue rows were squeezed by the panel's flex column (43 pt pitch instead of 52, review P1-13).~~ Fixed in 773fe9c (`flex_none`).
- The art wash follows the page's scroll offset, read during render. A scroll that doesn't re-render the app view would leave the wash where it was until the next render. Not seen in shots; check in the live app.
