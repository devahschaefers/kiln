# Kiln

One codebase for three GPUI desktop apps and the crates they share:

- **Flint** (`apps/flint`): a mail client.
- **Markify** (`apps/markify`): a Spotify client.
- **Folio** (`apps/folio`): a fast PDF viewer.
- **Shared crates** (`crates/`): app basics, theme and UI primitives, networking, SQLite, an outbox
  queue, a signed registry of releases with an updater, the `kiln` command and a dev harness. They
  hold no app's look; each app installs its own theme.

Every change on `main` that touches Folio, Flint or `kiln` is released on GitHub (`docs/updates.md`).

## Installing the apps

On a Mac with Apple silicon, `kiln` installs the apps and keeps them up to date. To get it, paste this
in a terminal:

    curl -fsSL https://raw.githubusercontent.com/devahschaefers/kiln/main/script/install-kiln | bash

It goes to `~/.local`, needs no `sudo`, and is only installed if Kiln's key signed it. Then:

    kiln install folio flint
    kiln list                   # what is installed, and what has a newer build
    kiln upgrade                # all of them, and kiln itself
    kiln info folio
    kiln uninstall folio        # to the Trash; its data stays

Each app is its own Cargo workspace with its own `Cargo.lock` and depends on the shared crates by
path. Kiln is where all three apps are developed. Flint and Markify started in their own GitHub
repos (devahschaefers/flint, devahschaefers/markify); those are archived and read-only since the
cutover on 2026-12-08 (see SYNC.md).

## License

The shared crates and Folio are licensed under either of [MIT](LICENSE-MIT) or
[Apache-2.0](LICENSE-APACHE), at your option. Flint and Markify are MIT. Third-party pieces keep
their own licences (for example pdfium, BSD-3-Clause, downloaded at build time, and the Inter font,
SIL OFL 1.1).
