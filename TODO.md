# Todo

Features and ideas. Milestones live in PLAN.md.

- Playback while Spotify refuses audio keys: decide between waiting for librespot#1649 and an official-client route (Markify as a Spotify Connect remote for the Spotify desktop app on this Mac). Needs the owner's call, see reports/2026-12-05-core.md.
- Live player: retry the key check on a timer and tell the UI when keys come back (today it asks again on the next load after 5 minutes).
- Pathfinder: ship the scraped query hashes in a small file the app can update, and show "search is updating" while it refreshes them.
- Queue: undo for play now and new contexts (needs the previous track and position), and editing of tracks that are only upcoming because repeat wraps around.
- Artwork: let the UI pass its scale factor and prefetch the next screen of covers while scrolling.
- Recently played: per-track history (spclient gives 50 contexts with their last track; the Recents shelf may give more).
