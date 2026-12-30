# Kiln

One codebase for three GPUI desktop apps and the crates they share:

- **Flint** (`apps/flint`): a mail client.
- **Markify** (`apps/markify`): a Spotify client.
- **Folio** (`apps/folio`): a fast PDF viewer.
- **Shared crates** (`crates/`): app basics, theme and UI primitives, networking, SQLite, an outbox
  queue, a signed registry of releases with an updater, the `kiln` command and a dev harness. They
  hold no app's look; each app installs its own theme.

Each app is its own Cargo workspace with its own `Cargo.lock` and depends on the shared crates by
path. Kiln is where all three apps are developed. Flint and Markify started in their own GitHub
repos (devahschaefers/flint, devahschaefers/markify); those are archived and read-only since the
cutover on 2026-12-08 (see SYNC.md).

## Installing the apps

On a Mac with Apple silicon, `kiln` installs the apps and keeps them up to date. To get it, paste this
in a terminal:

    curl -fsSL https://raw.githubusercontent.com/devahschaefers/kiln/main/script/install-kiln | bash

It goes to `~/.local`, needs no `sudo`, and is only installed if Kiln's key signed it. Then:

    kiln install folio flint markify
    kiln list                   # what is installed, and what has a newer build
    kiln info folio
    kiln uninstall folio        # to the Trash; its data stays

## Updating the apps

Every change on `main` that touches an app or `kiln` is released on GitHub, already built. There are
two ways to get it:

- **In the app:** an open app looks for a newer build soon after it starts and every 4 hours, and
  gets it ready in the background. Click "Update ready" to restart into it.
- **In a terminal:** `kiln` upgrades itself only this way.

      kiln outdated             # what has a newer build
      kiln upgrade              # every app that has one, and kiln itself
      kiln upgrade folio        # only this one; `kiln upgrade kiln` for the tool

  Apps that are open are asked to quit, and opened again.

If an app doesn't start after its update, the build before it is put back, with its data. (`kiln`
doesn't open an app that was closed, so there it isn't known whether the new build starts.)

Builds of Flint before 1260 lose a message that is being written when they quit: send or save it
before upgrading from one. How releases and updates work is in [docs/updates.md](docs/updates.md).

## License

The shared crates and Folio are licensed under either of [MIT](LICENSE-MIT) or
[Apache-2.0](LICENSE-APACHE), at your option. Flint and Markify are MIT. Third-party pieces keep
their own licences (for example pdfium, BSD-3-Clause, downloaded at build time, and the Inter font,
SIL OFL 1.1).
