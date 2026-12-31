# local-files-probe

An experiment, not part of Markify. The question: while a local file plays in Spotify, Markify's
row in Spotify's device list is greyed out ("Can't play this track"). Could another Connect device
be chosen there, and play the same file?

The probe is a silent Spotify Connect device that says it takes local files (`audio/local`), as
librespot-connect does. It logs what Spotify sends it, finds the file on this Mac by its tags, and
decodes it without sound. Nothing in Markify uses this crate, and the default build skips it.

## What is settled, and what only a live run can settle

Settled offline (`cargo test -p local-files-probe`), with made-up files and commands:

- A `transfer` or `play` command naming a `spotify:local:` song is read correctly: from a playlist,
  from the Local Files collection, or hand-queued.
- The file is found from the URI, also when Spotify's escapes, accents, rounding, missing album or
  choice of artist differ from librespot's. Two files that fit are refused, not guessed between.
- librespot's own player opens that file and decodes it.
- The state sent back keeps Spotify's URI, uid and playlist, and Markify's cluster parser reads it.
- Matching a playlist's songs to files changes nothing in the playlist.

The commands follow librespot's definitions. They weren't recorded from Spotify, so these are open:

1. Does Spotify let you choose a device that lists `audio/local` while a local file plays?
2. Is `audio/local` what decides it? (That's what the control run is for.)
3. Does Spotify then send the `spotify:local:` URI, or something else, or nothing?
4. Does Spotify's URI match the file, and does its app follow the state the probe sends back?

## The live run

About ten minutes, by hand. An agent can't do it: it needs a person at a terminal, who types a word
before anything touches the account.

```bash
apps/markify/script/test-local-files
```

It asks for the music folder (in a Finder window), signs the probe in if it isn't yet, and then
says what to do in Spotify at each step. Run it in Terminal on the Mac itself, not over ssh: the
sign-in comes back to this Mac's browser.

### What the Mac needs

- Spotify's desktop app, signed in to your Premium account. It's the controller; the probe runs
  beside it.
- One MP3 with title, artist and album tags, 44.1 kHz stereo. librespot's player takes nothing
  else, and it doesn't index `.m4a`. (With another file, the runs still show what Spotify sends.)
- That file's folder turned on in Spotify (Settings, Show Local Files), and the song in an
  **ordinary playlist** of yours.
- Markify open, if you want its own row compared. The guide asks which device it is, so its name
  doesn't matter. The probe doesn't use Markify's sign-in or Soloist.

### What it compares

1. **Probe: control** says it plays catalogue songs only. You look at its row while the local song
   plays, and don't choose it.
2. **Probe: local files** is the same device, plus `audio/local`. You choose it if you can.
3. If a local song arrived, you can try again from Spotify's own Local Files list.

| Control | Local files | It means |
|---|---|---|
| greyed out | selectable | `audio/local` decides it. Markify needs a device that lists it. |
| selectable | selectable | `audio/local` doesn't decide it. Something else about Markify's Soloist does. |
| greyed out | greyed out | Listing `audio/local` isn't enough. Look for a refusal reason in the report. |
| selectable | greyed out | Unexpected. Run both again. |

Receiving and playing are reported apart. **Received** means Spotify sent the `spotify:local:` song:
the half that nobody outside Spotify can promise. **Decoded** means the file was found here and at
least a second of sound came out of it, and was dropped.

### The two records

- **The report**, `~/Library/Logs/local-files-probe/report-….json`, has no song, playlist, device or
  account name or id in it. It's what an agent should read. It's saved after every run, so
  stopping halfway keeps what there was.
- **The private log**, `~/Library/Application Support/local-files-probe/evidence-….log`, has the
  names. It's next to the probe's sign-in, so agents stay out of that folder.

Keep both out of this public repo.

### What it does to your account

- It adds one device, under its own name, and removes it when it stops: on `q`, on Control-C, when
  the window closes, or after 15 minutes. After a crash, Spotify drops the device by itself.
- Choosing it moves playback to it, as with any device. It never moves or starts playback itself.
- It writes nothing to playlists or the library, and never touches Markify's sign-in.
- It reads the tags of the files in the folder you choose, and follows no links. librespot's player
  gets the one matched file, never the folder.
- `local-files-probe forget` deletes its sign-in from the Mac. To cancel it at Spotify too, use
  "Sign out everywhere" on Spotify's account page, which signs out your other devices as well.

### By hand

The guide's parts, for a second look. The binary is `~/Dev/.kiln-target/markify/debug/local-files-probe`.

```bash
local-files-probe files <folder>             # what each file is called, and what can't be played
local-files-probe find <folder> <uri>        # the file a spotify:local: URI means
local-files-probe sign-in
local-files-probe listen --control           # run 1
local-files-probe listen --music <folder>    # run 2
```

## If it works

This isn't yet a feature. Still to solve:

- Soloist plays Markify's catalogue songs, and Markify can't change what Soloist lists. Local files
  would need a second Connect device, or Markify taking over the whole receiver.
- A playlist that mixes both kinds would have to move between the two at each song. The probe plays
  one song and refuses skip, shuffle and queue commands.
- librespot's player would need 48 kHz, mono and `.m4a` support for many people's files.
- Every Mac that plays a file needs its own copy: Spotify sends a name, not the audio.
