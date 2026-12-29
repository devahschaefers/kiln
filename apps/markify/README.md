# Markify

A native Spotify client written in Rust with GPUI, sharing a design language with Flint.
Personal use with a Premium account. See PLAN.md for the plan and AGENTS.md for working rules.

Use `script/app` to build and install the macOS app. To verify signing without
installing or launching, run `script/app --bundle-only`. See the
[macOS signing guide](docs/macos-signing.md) to use the same identity as Flint.

An installed Markify finds newer builds itself and shows "Update ready" at the top right; a click
restarts into the new one (Kiln's `docs/updates.md`, and `crates/markify/src/updates.rs`). If that
doesn't come up, the old one is put back with the library, the recent searches, the open folders,
Spotify's name for Liked Songs, and the volume. The sign-ins aren't put back (`credentials.json`,
Soloist's `data` and `paired`): one renewed since would be undone, and you'd be signed out. Nor are
Soloist's program, the Connect controller's id and the caches, which no build changes the shape of.
