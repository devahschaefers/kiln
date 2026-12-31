# The speaker's name, 2026-12-31

Branch: `markify-device-name`, from 483f792. Tests and clippy pass in `apps/markify`; the exceptions are below.

## Done

- **Each Mac's Markify is named after the computer** in Spotify's device list (`soloist/speaker_name.rs`):
  "Sam’s MacBook Pro" is "Sam’s MacBook Markify", "juniper" is "Juniper Markify". "Pro" or "Air" goes
  when it follows "MacBook", so one person's Pro and Air get the same name. No usable name: "Markify".
  On Linux it's the host name.
- **A name of the owner's own** is kept in `speaker-name` in the data folder. It is cleaned in one place:
  one line, no control characters, no hyphen at the start, at most 63 bytes. Signing out keeps it.
- **The app and `markify-cli` read the same name**, and what they say to pick is the name Soloist has.
- **The ready line** is read against the name Soloist was started with, so `a=b` or `x device_id=y` works
  and another device's id still can't pass as Markify's.
- **A rename while Markify runs** (`Command::RenameSpeaker`) restarts Soloist at once when this Mac is
  idle or paused, or another device plays. While a song plays here it waits for Soloist's next start,
  unless told to go ahead. The same name never restarts it.
- The device menu widens to show a long name whole; "(this Mac)" was cut off.

## Screenshots

![The device menu](2026-12-31-speaker-name/devices-menu.png)

## Not done

- **No screen changes the name yet.** Markify has no settings, and Flint (a page) and Folio (a sheet)
  don't agree on what they look like. The owner picks.
- **Nothing ran against a real Soloist** (ISSUES.md).
- Built and tested on a Mac only; the Linux host name code wasn't compiled there.
- With `--features screenshots`, `return_held_from_before_never_answers_a_dialog` and
  `an_open_dialog_closes_and_esc_stays_signed_in` fail on a Mac. They fail on 483f792 too.

## What a restart keeps

Soloist's docs: the data folder holds "the device identity, saved API key, and Spotify Connect session",
and a restart restores the session. Markify restarts it on the same folder already, and its id stays. That
a *new name* keeps both follows from this, but hasn't been seen. If the id did change, Markify reads the
new one from the ready line after a rename.

## Every Mac signs in to Spotify with one device id (not changed)

`librespot_config` in `session.rs` uses sha1("Markify"). librespot 0.8 sends it with the access point
login, the client token, the login5 token and the keymaster token. It isn't used for the push channel
(Spotify hands out a connection id per connection) or the hidden controller (a random id per install), so
two Macs don't replace each other there. One Mac's log had one login and no dropped connection in two
hours; whether the other was online all that time wasn't checked. Likely harmless, then. The risk is that
Spotify counts both as one device when it limits or revokes sign-ins. Suggested fix: a random id per
install, made once and kept, as `install_observer_id` does. The sign-in should survive that: it was
made by librespot's own program, which has another id.
