# Issues

Defects found while building Markify. Strike an item through (with the fixing commit) instead of deleting it.

- Shot windows take real input. A headless shot once came back with a song playing: the real cursor sat over the first row while the PopUp window was on screen, so a stray click reached it. Shots are otherwise deterministic (two re-runs came back idle). Work-around: re-run the shot. A fix would be to ignore mouse input while `MARKIFY_SHOT` is set.
