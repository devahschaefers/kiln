# 2026-12-06: Album artists for albums nobody saved

Branch: album-artists (from origin/main a9901ee)   Build: passing   Tests: workspace passing; clippy clean

## Done

- **Root cause.** A track's album reference had no artists in core's `AlbumRef`, so every album
  first stored from a track (every album the owner hasn't saved) got `artists_json = '[]'`.
  Spotify's metadata carries them: core now reads `Track.album.artist` (spclient) and
  `albumOfTrack.artists` (pathfinder, when the query has it; search's track hits don't). The
  fixture, the fakes, the live source and the mirror carry them through. Old serialized refs
  still load (`#[serde(default)]`).
- **Store.** A track's album reference only fills artists on a row that has none. A full album
  object (saved album, album lookup) stays the authority and replaces them. Credits
  (`album_artists`), `artist_sort` and the search document follow.
- **Existing mirrors.** The next sync on its own would *not* fix most of them: sync only looks
  up tracks it doesn't have yet (plays and playlist items), and only Liked Songs get a weekly
  full refresh. So sync now has a bounded backfill step: for albums with empty artists, it looks
  up one track of each, in batches, once (a watermark on the album row id; at most 3,000 albums
  per sync). For the owner's ~1,800 albums that's 3 source calls of 600 URIs, which core sends
  as ~9 extended-metadata requests of 200 (3 at a time), through sync's usual retries and
  rate-limit waits. Failures add a warning and are retried by the next sync; they don't fail it.
  No schema migration.
- **Home.** An album whose artists are still unknown borrows those of the song played from it.
  Without the mirror, a played song's card uses its album's artists, else the song's. A card
  with no artist known shows no stray " · " (an album shows nothing, per the no-filler rule; a
  single or EP shows its kind).
- **Other places checked.** Artist pages: albums with no credits were filed under "Appears on"
  instead of the artist's discography; fixed by the data. Library search: such albums didn't
  match their artist; fixed by the data (re-indexed). Palette: only saved albums (which have
  artists), but an empty subtitle is now dropped. Queue rows and Now Playing show the track's
  artists and the album's name only, so they weren't hiding this.

## Tests added

- Parsing: spclient track → album artists (a feature on the track, not on the album);
  pathfinder track with `albumOfTrack.artists`; fixture tracks carry their album's artists;
  old refs without the field deserialize; live source maps them into the mirror.
- Store: a reference fills empty artists, a sparse one keeps them; a reference never clobbers a
  saved album's artists (nor does the backfill); a full album replaces them.
- Sync: a fresh sync leaves no unsaved album without artists; an old mirror's empty rows are
  backfilled in one batched pass (one track per album), saved albums untouched, and the next
  sync looks nothing up.
- Home: the mirror's Recently played names an unsaved album's artist (and the card shows it);
  the played song's artists are the fallback; card subtitles with and without artists.

## Screenshots

Rendered on lemonstuff in a private lane (display :131), fixture Home with the fixture mirror
(`MARKIFY_FIXTURE_MIRROR=1`, the same sync and query path as the owner's mirror):

Before (origin/main a9901ee): four of five played albums have no artist line.
![before](2026-12-06-album-artists/home-mirror-before.png)

After:
![after](2026-12-06-album-artists/home-mirror.png)

Plain fixture Home (no mirror):
![fixture](2026-12-06-album-artists/home-fixture.png)

## Not done / notes

- lemonstuff's NVMe was full (0 bytes free) mid-run and broke the build; this branch's build
  cache was moved to the HDD (`/mnt/hdd/devah-home/markify-targets/album-artists`).
- Two tests failed once under load and passed on rerun (see ISSUES.md).
