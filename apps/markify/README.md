# Markify

A native Spotify client written in Rust with GPUI, sharing a design language with Flint.
Personal use with a Premium account. See PLAN.md for the plan and AGENTS.md for working rules.

Use `script/app` to build and install the macOS app. To verify signing without
installing or launching, run `script/app --bundle-only`. See the
[macOS signing guide](docs/macos-signing.md) to use the same identity as Flint.

Sign in from the window: Markify opens Spotify's page in the browser and is ready when you've said
yes there. The sign-in is kept in `~/Library/Application Support/markify`.

**Local Files**, at the top of the sidebar's playlists, has the music in `~/Music/Spotify Local` and
its folders (MP3, M4A, FLAC, Ogg, WAV and AIFF). "…" on its page picks another folder, reads it again or shows it in
Finder; so does ⌘K. The files are only read. A playlist's own local songs are found in the same folder
by their artist, album, title and length; ones that aren't there, or could be several files, are
grey. They play on this Mac only, in turn with the playlist's Spotify songs, with or without Soloist.
Nothing about them is sent to Spotify or to anyone for lyrics. How it works:
`crates/markify-local-files` (the files) and `crates/markify-core/src/local_files` (playing them).

Spotify's device list names each Mac's Markify after the computer: "Sam’s MacBook Pro" is "Sam’s
MacBook Markify", and "juniper" is "Juniper Markify". Settings (⌘,) changes the name. Soloist takes a
new one only as it starts, so Markify restarts it at once, or, while a song may be playing on this
Mac, leaves it until Markify restarts unless you say so. `markify-cli playback status` says the name
Markify keeps. The rule, and the file that holds a name of your own, are in
`crates/markify-core/src/soloist/speaker_name.rs`.

An installed Markify finds newer builds itself and shows "Update ready" at the top right; a click
restarts into the new one (Kiln's `docs/updates.md`, and `crates/markify/src/updates.rs`). If that
doesn't come up, the old one is put back with the library, the recent searches, the open folders,
Spotify's name for Liked Songs, the volume, the speaker's name, and the Local Files folder. The sign-ins aren't put back
(`credentials.json`, Soloist's `data` and `paired`): one renewed since would be undone, and you'd be
signed out. Nor are Soloist's program, the Connect controller's id and the caches, which no build
changes the shape of.
