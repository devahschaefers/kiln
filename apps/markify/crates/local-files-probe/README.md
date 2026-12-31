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
- That file's folder turned on in Spotify (Settings, Show Local Files), and the song
  in an **ordinary playlist** of yours.
- A browser on the same Mac, for the sign-in.
- The `local-files-probe` binary (Apple silicon). The probe doesn't use Markify's sign-in or
  Soloist, so neither has to be ready.

One Mac does it all: Spotify's app is the controller, and the probe runs beside it in Terminal. To
compare with Markify's own row, have Markify open on the same account.

### Steps

In Terminal, on the Mac itself (not over ssh: the sign-in comes back to this Mac's browser):

```bash
cd ~/Dev/.kiln-target/markify/debug
./local-files-probe files <music folder>   # drag the folder in for its path
./local-files-probe sign-in                # type: sign in
```

`files` should list your song with no "can't be played". If it doesn't, runs 1 and 2 still show
whether Spotify offers and sends it, only not whether it plays.

**Run 1, the control.**

1. In Spotify, open the ordinary playlist, double-click the local song, and leave it playing. Turn
   on repeat for the song if it's short.
2. `./local-files-probe listen --control`, then type `register`.
3. When it says "registered", click Spotify's **Connect to a device** button (bottom right). Look
   at **Probe: control**, and at **Markify** if it's there. Don't choose either.
4. Back in Terminal, type `q` and Return, then `s`, `g` or `n` for how the row looked.

**Run 2, local files.** The song still plays from the playlist.

1. `./local-files-probe listen --music <music folder>`, then type `register`.
2. Open the device list and look at **Probe: local files**. If you can, choose it. The music goes
   quiet, because the probe makes no sound.
3. In Terminal, look for a `HANDOFF` line. In Spotify, pause, resume and seek once each.
4. In Spotify's device list, choose **This computer** to take the music back.
5. Type `q` and Return, and answer.

**Run 3, only if run 2 worked.** Run 2 again, with the song started from Spotify's **Local Files**
list.

Anything else you type during a run goes into the log as your note.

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
