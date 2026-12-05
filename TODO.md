# Todo

Features and ideas. Milestones live in PLAN.md.

## Lyrics

- Wire the live source when the app has a session: `views::lyrics::set_source(cx, live_source(api))`. See `reports/2026-12-05-lyrics.md`.
- Keyboard inside the lyrics view: up and down to move between lines, Return to seek.
- An immersive mode that hides the now-playing bar and shows the cover and title in the view.
- Translations and romanization. Spotify's reply carries `transliteratedWords` and `translationLanguages`.
- Glide to the new line after a seek instead of snapping.
- Duet sides for real songs. LRCLIB's lyricsfile has no voice field today.
- Check LRCLIB word times by ear on a few songs and tune `assemble::plausible`.
