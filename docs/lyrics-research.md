# Lyrics research

What Beautiful Lyrics does, which sources Markify can use, and what follows for the design.
Written 2026-12-05. Facts marked "source" were read from code or docs that night. Facts marked
"live" come from `examples/live_check.rs` against the owner's own session.

## 1. Beautiful Lyrics (Spicetify extension by surfbryce)

Read from the public repo `github.com/surfbryce/beautiful-lyrics` (branch `main`). The repo has
no license file, so nothing is copied from it: the numbers below are observations that Markify's
own implementation is tuned against.

### Data model (source: `Universal/Types/Lyrics.ts`, `LyricUtilities.ts`)

- Three kinds of lyrics: `Static` (text only), `Line` (start and end per line), `Syllable`
  (start and end per syllable, `IsPartOfWord` joins syllables into written words).
- A syllable-timed vocal group has a `Lead` and optional `Background` vocals, each with its own
  syllables and times. `OppositeAligned` puts a group on the other side (duets).
- Interludes are added on the client: a gap of at least 2 s between vocal groups (and before
  the first one) becomes an interlude that ends 0.25 s before the next line.
- The words come from the author's own server (`beautiful-lyrics.socalifornian.live/lyrics/<id>`,
  called with the user's Spotify token). Its code isn't public and nothing says where its
  syllable timing comes from. **Markify does not use it**: it is another project's private
  backend.

### Look and motion (source: `SyllableVocals.ts`, `LineVocals.ts`, `Interlude.ts`, `Lyrics.scss`)

| Piece | What it does |
|---|---|
| Line states | idle 0.51 opacity, active 1, sung 0.497; 0.25 s ease between them |
| Distance blur | lines blur by 1.25 px per line of distance from the active one, up to 5 px (done with `text-shadow`, the text itself is transparent) |
| Fill | a moving gradient clipped to the text: white 0.85 behind the edge, white 0.5 ahead, the edge about 20% of the syllable wide |
| Syllable scale | 0.95 → 1.025 (at 70% of the syllable) → 1, through a spring (0.7 Hz, damping 0.6) |
| Syllable lift | starts 1/100 of the font size low, rises to 1/60 above at 90%, back to 0; spring 1.25 Hz, damping 0.4 |
| Glow | text-shadow 4–6 px, opacity up to 35%, rising in the first 15% and gone by the end |
| Held syllables | ≥ 1 s and ≤ 12 characters: split into letters, each lifting twice as far with a glow up to 100% |
| Line-timed lyrics | the whole line scales to 1.05 and glows (4–12 px, up to 50%) while the gradient crosses it |
| Interlude | three dots, each taking about a third of the gap to rise (scale 0.75 → 1, opacity 0.35 → 1); the group pulses every 2.25 s between 0.95 and 1.05 and shrinks away before the next line |
| Background vocals | 0.75 of the lead size, weight 500, dimmer (idle ≈ 0.28, active 0.8) |
| Duets | opposite-aligned groups hug the other edge; every line then gets 75% of the width instead of 95% |
| Type | bold, `clamp(1.85rem, 7% of the container width, 3.5rem)`, line-height 1.18 |
| Scroll | sets `scrollTop` with CSS `scroll-behavior: smooth`, active line centered; manual scrolling pauses auto-scroll for 0.75 s |
| Background | WebGL: the cover, cropped to a circle and blurred 40 px, drawn four times (one large, three smaller in the center and two corners), each rotating at its own slow speed |

### Where Markify can do better

- **Scroll.** A CSS smooth scroll moves every line as one rigid block. Markify gives each line
  its own spring and starts the lines below the active one 32 ms later each (the lines above,
  12 ms), so the page moves like a wave (Apple Music does this; Beautiful Lyrics doesn't).
- **Depth.** Beautiful Lyrics blurs by distance and stops there. In Markify a line also dims
  and shrinks with distance, lines already sung sit further back than lines to come, and all
  three ride the scroll's spring, so a line comes into focus as it arrives.
- **Handoff.** The next line lights to its unsung tone 250 ms before its first word. Nothing
  in Beautiful Lyrics tells the eye where to go before the line starts.
- **Line-timed lyrics.** Beautiful Lyrics sweeps one gradient across a line-timed line at
  constant speed. Markify used to estimate each word's time and fill word by word; the owner
  found that it felt wrong (2026-12-05), so a line-timed line now lights as a whole, on the same
  spring as any line, and nothing on the page moves at a finer grain than the source timed
  (see §3).
- **Position.** Interpolated on a monotonic clock between player reports and eased toward the
  player when they drift apart, so the fill never jumps or runs backwards.
- **Ground.** Blurred copies of the cover average to mud when the cover has two strong colors.
  Markify takes three distinct colors from the cover in OKLab, caps their lightness at 0.30
  (white text clears 10:1 on any cover) and floats them as separate pools on a dark field.
- **The stage.** The now-playing bar fades away after 2.5 s without input and the page takes
  the whole window, with the cover, title and artist beside the words on a wide window.

### What GPUI can't do the way a browser does, and the stand-ins

- No blur filter on text → a far line is painted twelve times on two small rings around its
  place (radius up to 2.4 pt), each copy at the alpha that makes them add up to the line's own.
  At these radii it reads as a soft focus, not as doubled text.
- No gradient-clipped text → the fill is painted as the bright text clipped to the sung part,
  with a soft edge made of strips one or two device pixels wide.
- No text-shadow → the glow is the whole word painted again on three rings around itself at
  low opacity, in white with a fifth of the cover's liveliest color.
- No per-glyph transform → the lift is a y offset per word (per letter for held words); scale is
  per line, in half-point font-size steps.
- No letter-spacing → display type keeps the font's own tracking. Both critiques asked for
  tighter tracking at these sizes; it needs per-glyph positioning that would give up kerning.
- No rotation or radial gradients → each pool of the ground is a 96 px texture of one color
  with a radial alpha falloff, stretched over more than the window and moved on a slow path
  (periods 47, 61 and 73 s). A vignette texture and a tile of grain lie over them.
- A stretched texture's outermost texel blends with its neighbor in the GPU atlas, which showed
  as a bright seam along the top of the window. Stretched images are drawn one texel larger all
  round and clipped.

### The values, after two design critiques (2026-12-05)

| Piece | Value |
|---|---|
| Line alpha by distance, to come | 0.50 at the focus, then 0.46, 0.36, 0.30, 0.26 |
| Line alpha by distance, sung | 0.34, 0.30, 0.22, 0.18 |
| Active line | unsung 0.58, sung 1.0, size 1.04 of resting; far lines 0.97 |
| Soft focus | 0 for the neighbors, 0.9 pt at two lines, 1.6 at three, 2.4 from four (at 48 pt type) |
| Fill edge | 0.35 em or 12% of the word, whichever is wider |
| Lift | starts 0.010 em low, peaks 0.017 em up at 85%, settles; held letters 1.9 times that |
| Glow | rings at 0.042, 0.083 and 0.146 em, eight copies each; a word peaks at 35% of a held letter's |
| Background vocals | 0.72 of the lead size, Medium; resting 0.62 of a lead line, unsung 0.42, sung 0.78 |
| Leading and gaps | rows 1.12, 0.72 em between lines, measure 780 pt, type 28 to 48 pt |
| Dots | 0.36 em, 0.26 em apart, breathing 5% every 2.25 s; gaps of 6 s or more dim the lines to 60% |
| Scroll | spring 1.5 Hz, damping 0.84; anchor at 36% of the height; starts 180 ms early |
| Line light | on in about 250 ms (2.3 Hz), off in about 500 ms (1.3 Hz) |
| Ground | OKLab L at most 0.30, pools' chroma 0.045 to 0.095, vignette to #151515 |

## 2. Sources

| Source | Reachable with | Timing | Notes |
|---|---|---|---|
| Spotify `color-lyrics/v2` (spclient) | the owner's session | line (start per line) or none | what the official clients show; licensed from Musixmatch and others |
| LRCLIB (`lrclib.net`) | nobody's account: open and keyless | line (LRC); word-level on many well-known songs (`lyricsfile`) | community database |
| Beautiful Lyrics' server | a Spotify token | syllable | **not used**: another project's private backend |
| Musixmatch "richsync", Apple Music TTML | their own accounts / tokens | word / syllable | **not used**: not reachable with the owner's Spotify session |

### Spotify (source: librespot 0.8 `spclient.rs`, `librespot-metadata/src/lyrics.rs`)

- `GET /color-lyrics/v2/track/<base62 id>` on the spclient host, as JSON. librespot's session
  calls it with `session.spclient().get_lyrics(&id)`; over plain HTTPS it needs
  `Authorization: Bearer <token>` and `App-Platform: WebPlayer`.
- Reply: `lyrics.syncType` (`LINE_SYNCED` or `UNSYNCED`), `lyrics.lines[]` with `startTimeMs`
  (a string), `words`, `syllables` (an array), `endTimeMs` (usually `"0"`), plus `provider`,
  `providerDisplayName`, `language`, `isRtlLanguage`, and `colors` (`background`, `text`,
  `highlightText` as signed ARGB). 404 when Spotify has no lyrics.
- Instrumental passages come as a line whose text is `♪`; the song usually ends with an empty
  line that marks the end of the last sung one.
- Word or syllable timing: librespot's own type has only `Unsynced` and `LineSynced` and a TODO
  for `syllables`. No public client documents a filled `syllables` array. The parser accepts one
  if it ever shows up (`SYLLABLE_SYNCED`), and falls back to line timing when the label is there
  but the data isn't. See §4 for what the live check saw.

### LRCLIB (source: `lrclib.net/docs.md`)

- `GET /api/get?track_name=&artist_name=&album_name=&duration=`: the record whose length is
  within ±2 s. `GET /api/search?track_name=&artist_name=` returns up to 20 candidates.
- Record: `plainLyrics`, `syncedLyrics` (LRC, `[mm:ss.xx] text` per line), `instrumental`,
  `hasWordSync`, and `lyricsfile`, a YAML document. Records with `hasWordSync: true` time every
  word there. The docs don't describe the YAML. §4 has what the live check saw, and
  `markify_lyrics::lyricsfile` reads it.
- No key. "We require you to identify your client": a `User-Agent` with the application's name,
  version and a link or email. About 45 requests a minute per IP without one, 90 with one.
  A 429 carries `Retry-After`, which clients must honor.
- The docs give no license for the lyrics themselves. Markify treats what it fetches as
  copyrighted: cached under `~/Library/Caches/markify/lyrics`, never committed.

### Order and privacy

Spotify first: it is the owner's own session and what the official client would show. Then
LRCLIB, for word timing. The chain keeps Spotify's lines unless LRCLIB's are finer and at
least 60% of them start within 0.7 s of one of Spotify's, so a radio edit or a remaster with
a longer intro can't replace the right timing with a precise wrong one.

This means LRCLIB hears the title, artist, album and length of every track whose lyrics the
owner opens. Nothing else goes out: no account, no id, a generic `User-Agent`. Two switches:
`MARKIFY_LRCLIB=fallback` asks LRCLIB only when Spotify has nothing synced, and
`MARKIFY_LRCLIB=0` never asks it. Which one should be the default is a question for the owner
(see the report).

## 3. Timing when the source only times lines

No word times are made up. A line the source timed only as a whole keeps no words, and the page
lights it whole: it comes up to the sung tone on the line's spring at its start (250 ms early,
like any line) and lets go at its end, while the page scrolls to it as usual. An earlier version
estimated each word's time from syllables and the song's pace and filled word by word; the owner
found the made-up sweep felt wrong (2026-12-05), and it was removed.

- Lines are timed start to next start, so a line before an instrumental break would stay lit
  through the break. The song's median pace (ms per syllable, `derive::median_pace`) is the
  yardstick: a line more than 1.5× slower than the median is taken to be sung at about the median
  pace, and when that leaves 4.8 s or more of its span, the line ends there and the rest becomes
  an interlude. This guesses only where a line ends, never anything inside it.
- `♪` and empty stamped lines become interludes directly; gaps the source gives (ends, word
  times) become interludes at 3 s.
- A trailing `(…)` on a line becomes a background vocal over the same span as its lead.
- Word times from a source that can't be right (below) are dropped, and that line lights whole.

## 4. What the live check found

`MARKIFY_LIVE=1 cargo run -p markify-lyrics --features live --example live_check`, run
2026-12-05 against four well-known tracks. It plays nothing, registers no Connect device and
prints counts and shapes only, never text.

### Spotify

- All four came back `LINE_SYNCED` from Musixmatch, 40 to 60 lines each.
- No line had a filled `syllables` array and no line had an end time. Spotify's own lyrics
  give line starts and nothing finer, on every track tried.
- Both routes work and return the same bytes: librespot's `spclient().get_lyrics` and plain
  HTTPS with the session's login5 token plus `App-Platform: WebPlayer`.
- Top-level keys seen: `alternatives`, `capStatus`, `isDenseTypeface`, `isRtlLanguage`,
  `language`, `lines`, `previewLines`, `provider`, `providerDisplayName`, `providerLyricsId`,
  `syncLyricsUri`, `syncType`, `translationLanguages`. Line keys: `startTimeMs`, `endTimeMs`,
  `words`, `syllables`, `transliteratedWords`.
- The Web API (`api.spotify.com/v1/tracks`) answered 429 all night, so the check carries the
  four tracks' titles and lengths itself.

### LRCLIB

- All four had an exact match on `/api/get`. Three of the four records had
  `hasWordSync: true` with real word times in `lyricsfile`. The fourth had line times only.
- The file's shape: `version: '1.0'`, `metadata` (`title`, `artist`, `album`, `duration_ms`,
  `instrumental`, `language`), sometimes `plain`, and `lines[]` with `text`, `start_ms`,
  `end_ms` and `words[]`. A word has `text` (with its trailing space) and `start_ms`. Some
  records add `end_ms` per word, some don't.
- No record used inline `<mm:ss.xx>` stamps in `syncedLyrics`. Word timing lives only in the
  lyricsfile.
- No field marks a second voice or a background vocal. A trailing `(…)` is the only hint, and
  the reader turns that into a background line with the words' own times.
- Quality varies inside one record. On one track, 2 of 49 lines pinned the first word to the
  line's start and crammed the rest into the last half second, which looks like machine
  alignment gone wrong. `assemble::plausible` catches that pattern and lights those lines whole.
  I could not listen, so nothing here checks the times against the audio.
- All three word-timed records passed the same-recording check against Spotify's lines. The
  line-timed fourth did not, and Spotify's lines were kept for it.

## 5. Open questions for the owner

Collected in `reports/2026-12-05-lyrics.md`.
