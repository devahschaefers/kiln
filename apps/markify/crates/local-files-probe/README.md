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
- The file is found from the URI, also when Spotify's escapes, accents, rounding or missing album
  differ from librespot's. Two files that fit are refused, not guessed between.
- librespot's own player opens that file and decodes it.
- The state sent back keeps Spotify's URI, uid and playlist, and Markify's cluster parser reads it.
- Matching a playlist's songs to files changes nothing in the playlist.

The commands follow librespot's definitions. They weren't recorded from Spotify, so these are open:

1. Does Spotify let you choose a device that lists `audio/local` while a local file plays?
2. Is `audio/local` what decides it? (That's what the control run is for.)
3. Does Spotify then send the `spotify:local:` URI, or something else, or nothing?
4. Does Spotify's URI match the file, and does its app follow the state the probe sends back?

## The live run

About ten minutes, by hand. An agent can't do it: the commands stop unless a person at a terminal
types a word.

### What the Mac needs

- Spotify's desktop app, signed in to your Premium account.
- One MP3 with title, artist and album tags, 44.1 kHz stereo. librespot's player takes nothing
  else, and it doesn't index `.m4a`.
- That file's folder turned on in Spotify (Settings, Your Library, Show Local Files), and the song
  in an **ordinary playlist** of yours.
- A browser on the same Mac, for the sign-in.
- The `local-files-probe` binary (Apple silicon). No Rust, Soloist or installed Markify.

One Mac does it all: Spotify and the probe can run side by side. To compare with Markify's own
row, have Markify open somewhere on the same account.

### Steps

```bash
./local-files-probe files ~/Music/test     # is the file listed, with no "can't be played"?
./local-files-probe sign-in                # once, in the browser
```

**Run 1, the control.** Play the local song in Spotify **from the playlist**, and leave it playing.

```bash
./local-files-probe listen --control
```

When it says "registered", open Spotify's device list and look at **Probe: control**. Don't choose
it. Type `q`, then answer how the row looked.

**Run 2, local files.** With the song still playing from the playlist:

```bash
./local-files-probe listen --music ~/Music/test
```

Look at **Probe: local files**. If you can choose it, do. Spotify goes quiet, because the probe
makes no sound. Look for a `HANDOFF` line, then pause, resume and seek in Spotify. Choose your Mac
again, type `q`, and answer.

**Run 3, the other road.** The same as run 2, with the song started from Spotify's **Local Files**
list instead of the playlist.

Anything you type during a run goes into the log as your note.

### Reading the result

| Control | Local files | It means |
|---|---|---|
| greyed out | selectable | `audio/local` decides it. Markify needs a device that lists it. |
| selectable | selectable | `audio/local` doesn't decide it. Something else about Markify's Soloist does: compare its `device` line. |
| greyed out | greyed out | Listing `audio/local` isn't enough. This road is closed unless a `can't be…` reason in the log says why. |
| selectable | greyed out | Unexpected. Run both again. |

- **Selectable, and `HANDOFF spotify:local:…`**: the whole idea works. Whether the file was found
  and decoded is in the summary.
- **Selectable, no `HANDOFF`**: Spotify offers the row and doesn't hand the song over. If the
  summary counts commands librespot couldn't read, one of those may have been the handoff.
- **Playlist works, Local Files doesn't** (or the reverse): the log names the road each time.
  librespot-connect 0.8.0 itself refuses the Local Files collection.
- The `device "Markify"` line shows what Soloist says it plays. If `audio/local` isn't there, that
  is the likely reason for its grey row.

The log is in `~/Library/Application Support/local-files-probe/evidence-….log`. It has song and
device names, so read it before sharing it, and keep it out of this public repo.

### What it does to your account

- It adds one device, under its own name, and removes it when it stops (at most 15 minutes;
  `--minutes` changes that).
- Choosing it moves playback to it, as with any device. It never moves or starts playback itself.
- It writes nothing to playlists or the library, and never touches Markify's sign-in.
- `./local-files-probe forget` deletes its sign-in from the Mac. To cancel it at Spotify too, use
  "Sign out everywhere" on Spotify's account page, which signs out your other devices as well.

## If it works

This isn't yet a feature. Still to solve:

- Soloist plays Markify's catalogue songs, and Markify can't change what Soloist lists. Local files
  would need a second Connect device, or Markify taking over the whole receiver.
- A playlist that mixes both kinds would have to move between the two at each song. The probe plays
  one song and refuses skip, shuffle and queue commands.
- librespot's player would need 48 kHz, mono and `.m4a` support for many people's files.
- Every Mac that plays a file needs its own copy: Spotify sends a name, not the audio.
