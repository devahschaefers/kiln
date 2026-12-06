# Markify

A native Spotify client written in Rust with GPUI, sharing a design language with Flint.
Personal use with a Premium account. See PLAN.md for the plan and AGENTS.md for working rules.

Use `script/app` to build and install the macOS app. To verify signing without
installing or launching, run `script/app --bundle-only --auto-sign`. See the
[macOS signing guide](docs/macos-signing.md) to use the same identity as Flint.
