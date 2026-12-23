# Other devices' volume, "Fans also like", signing out 2026-12-23
Branch: `t3/gap-markify`: playlist management (reports/2026-12-22-playlist-management.md) with these
three merged in. Not merged to `main`. Everything ran on the fixture and throwaway folders.

## Done
- **Volume on another device.** The slider, mute and ⌘↑/⌘↓ act on the device that plays. A drag
  sends one request at a time, at most one every 150 ms, and always its last value; the slider stays
  where it was let go while Spotify catches up. It's greyed out when the device says its volume is
  fixed, or once Spotify has said it isn't allowed (403); other errors only put the slider back.
- **"Fans also like"** at the foot of an artist's page: one row, "Show all" when there are more. It
  loads after the page, and isn't there when nothing (or an error) comes back.
- **Sign out**: "Sign Out…" in the app menu and "Sign out" in ⌘K, which ask first (↩ / esc).
  Markify's own speaker stops (another device plays on), the sync and the session end, then the
  sign-in, the library mirror, recent searches, open folders, Soloist's sign-in and the caches are
  deleted. The window turns to the signed-out screen and picks up a new sign-in by itself.
- **Signing out with playlist edits on their way.** Those already made get up to 5 s to reach
  Spotify, one still waiting for its ⌥↑↓ to settle too; none is taken after that, and what's left is
  dropped for good, which the signed-out window says. An open dialog closes. The new account starts with an empty app: no queue of
  edits, folders, history or covers carried over.
- Cut short (a crash, a quit), it's finished at the next launch; a sign-in made since stays.

## Found while joining the branches, and fixed
- In the real app, creating, renaming, giving a cover, deleting and moving would all have failed:
  `LiveSource` never handed them to Spotify. A test now sends every write through it.
- `cargo test` could have rewritten the owner's `open-folders.json`.
- The open folders weren't deleted at sign-out, and Now Playing stayed open over the signed-out screen.

## Fixed after the verifier's round on 423a351
A held ↩ deleting a playlist, changes lost at quit, a queue held up by one request without an answer,
a playlist made twice, esc during a drag, a 404 greying the volume, and an empty or relative
`XDG_CACHE_HOME`/`XDG_CONFIG_HOME` (in `crates/kiln-core/src/dirs.rs`: they now count as unset, in
Flint and Folio too). ISSUES.md has what's left of each.

## Checked
- Tests after the second round: 614 passed, 0 failed, 3 ignored; with `--features markify/screenshots`: 636
  passed, 0 failed, 3 ignored. The test programs were run one by one, three at a time, not through a
  single `cargo test`. Kiln's root `crates/`: 177 passed, 0 failed, 9 ignored,
  clippy clean; Flint and Folio build with the changed `kiln-core` (their tests weren't run).
- Clippy (`--workspace --all-targets`, with and without that feature): no errors, one warning, an
  unused method `route` (`app.rs`), which 46e2b7f has too.
- Four whole-app tests sign out, among them with edits on their way.
- A fixture sign-out in a throwaway folder left only `volume` there; after a new sign-in there were
  `credentials.json` and `volume`.
- With real keys: ↩ held from ⌘K doesn't sign out, nor with a modifier tapped or the focus lost during it. Signing out with a change that hangs ends after 5 s
  on the signed-out screen, with "Some playlist changes didn't reach Spotify".
- Looked at in renders: the question, "Signing out…", the signed-out screen, signed in again without
  a restart, the artist page (1440 and 900 wide, "Show all", 200% zoom), the slider on another
  device, moved and greyed out.

## Not checked
- With a real pointer: the volume slider, "Show all" and a related artist (dev steps and tests only).
- Nothing was sent to Spotify, and no real sign-in, Keychain or Soloist was touched: ISSUES.md lists
  what to look at on the first real use of each.
- The "Markify" app menu itself (Linux draws none), and macOS altogether.

## Decisions for the owner
- What stays after signing out: Soloist's program and its API key (Keychain), the speaker's volume,
  the Connect controller's id, and the logs.
- Edits that don't reach Spotify in 5 s are dropped, at sign-out (the window says so) and at quit (the
  window is gone: a line in the log only).
- Signing in is still the Terminal command; the window only notices it (TODO.md).

## Screenshots
![Fans also like, all of them](2026-12-23-volume-related-sign-out/fans-also-like-all.png)
![The question before signing out](2026-12-23-volume-related-sign-out/sign-out.png)
![Signed out](2026-12-23-volume-related-sign-out/signed-out.png)
![Volume on another device](2026-12-23-volume-related-sign-out/volume-elsewhere.png)
![A device with a fixed volume](2026-12-23-volume-related-sign-out/volume-fixed.png)
