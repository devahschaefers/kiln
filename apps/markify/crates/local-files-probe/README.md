# local-files-probe

An experiment, not part of Markify. The question: while a local file plays in Spotify, Markify's
row in Spotify's device list is greyed out ("Can't play this track"). Could another Connect device
be chosen there, and play the same file?

The probe is a silent Spotify Connect device that says it takes local files (`audio/local`), as
librespot-connect does. It logs what Spotify sends it, finds the file on this Mac by its tags, and
decodes it without sound. Nothing in Markify uses this crate, and the default build skips it.

Finding and decoding files is a crate of its own, [`markify-local-files`](../markify-local-files),
with nothing of Spotify's or the probe's in it, so Markify can use it as it is.

## Without anybody, and without Spotify

Two commands need no account, network, audio device or person, and end with an error if anything is
wrong. Both run from the built binary; neither builds anything.

```bash
~/Dev/.kiln-target/markify/debug/local-files-probe simulate          # about 6 seconds
~/Dev/.kiln-target/markify/debug/local-files-probe verify <folder>   # 2 seconds for 75 songs
```

- **`simulate`** plays a whole handoff against a pretend Spotify, in real time, on made-up music. The
  playlist mixes catalogue songs, an MP3, a 48 kHz M4A, a song with no file here, one that fits two
  files, and the same song twice. The probe's real device gets real Connect messages (librespot's
  types, as JSON and protobuf bytes): transfer, play, pause, resume, seek, skip, and taking it back.
  After each, the check is what the pretend Spotify then shows: which device, song, playlist entry
  and position, and whether the player is there too. `cargo test` runs it as well.
- **`verify`** takes a folder of real music and only reads it. Every song has to have a name that can
  be read, be found by its URI and by another spelling of it, decode to its last frame, sound the same
  after a seek as when played straight through, play to its end, and survive a simulated transfer. It
  prints counts and no names. `files <folder>` lists the names.

**What `simulate` can't show:** its Spotify is our guess. That Spotify greys out a device without
`audio/local`, and that it sends these commands for a local song, is written into the simulation, not
found out by it. That takes the live run.

## What is settled, and what only a live run can settle

Settled offline (`cargo test -p local-files-probe`), with made-up files and commands:

- A `transfer` or `play` command naming a `spotify:local:` song is read correctly: from a playlist,
  from the Local Files collection, or hand-queued.
- The file is found from the URI, also when Spotify's escapes, accents, rounding, missing album or
  choice of artist differ from the file's. Two files that fit are refused, not guessed between.
- That file is decoded at its own sample rate, mono or stereo, and pauses, seeks and ends on time.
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
- A song on this Mac: MP3, M4A (AAC or Apple Lossless), FLAC, Ogg Vorbis, WAV or AIFF, at any sample
  rate, mono or stereo. `verify` says whether yours work. Opus, HE-AAC and protected files don't.
- That song's folder turned on in Spotify (Settings, Show Local Files), and the song in an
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
- It reads the files in the folder you choose, changes nothing in them, and follows no links.
- `local-files-probe forget` deletes its sign-in from the Mac. To cancel it at Spotify too, use
  "Sign out everywhere" on Spotify's account page, which signs out your other devices as well.

### By hand

The guide's parts, for a second look. The binary is `~/Dev/.kiln-target/markify/debug/local-files-probe`.

```bash
local-files-probe files <folder>             # each song's name and URI, and what can't be played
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
- `markify-local-files` needs an output that makes sound: a `StereoOutput` over Markify's audio
  device, which resamples when the file's rate isn't the device's.
- HE-AAC files, which the decoder can't play in full and so refuses. macOS's own decoder could.
- Every Mac that plays a file needs its own copy: Spotify sends a name, not the audio.
