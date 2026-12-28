# Updates: the registry and how an app moves to a new build

Three parts, each usable without the next:

1. **The registry**: which apps exist and which releases each has. Plain JSON files over HTTP.
2. **The updater** (`crates/kiln-update`): asks the registry, downloads, and moves an installed app to
   a new build, or leaves it exactly as it was.
3. **Clients**: an "Update ready" pill in each app, a command line, later maybe a window listing
   every app. Clients hold no update logic.

Nothing here knows about Flint, Folio or Markify. An app from another repo joins by publishing a
release, and gets updates by calling the updater.

## The registry

`crates/kiln-registry` has the types, the client and the publishing side. A registry is a folder,
served by anything that serves files:

    apps.json                          every app: id, name
    <app>/latest.json                  the release to offer, and withdrawn build numbers
    <app>/releases/<build>.json        one release; never changed once written
    <app>/files/<build>/<target>.tar.zst

A release:

    { "format": 1, "app": "folio", "build": 1153, "version": "0.1.0", "commit": "34dfeed…",
      "published_at": "2026-12-28T04:00:00Z",
      "notes": ["Several PDFs open as tabs"],
      "data_version": 7, "oldest_data_version": 1,
      "files": { "macos-aarch64": { "path": "files/1153/macos-aarch64.tar.zst", "sha256": "…", "size": 1 } } }

- `build` alone orders releases. `version` is for people.
- `data_version` is the shape of data this build writes; `oldest_data_version` the oldest it can
  bring up to date. A build isn't offered to data it can't read.
- Unknown fields are ignored; a `format` above what the client knows means "no update", not an error.
- Publishing writes the files, then the release, then `latest.json` (atomic rename), so a reader
  never sees a release whose files aren't there. Withdrawing a release only edits `latest.json`.

## Moving to a new build

An installed app is one folder (`Folio.app`, `~/.local/lib/folio`), swapped whole.

1. While the app runs: check, download, verify (size, SHA-256; on macOS, that the new bundle satisfies
   the installed one's designated requirement). The client shows "Update ready".
2. The user restarts. Once the app has quit, exchange the two folders in one atomic rename and
   keep the old one. If `data_version` differs, first copy the data.
3. Open the new build. When it is up it says so. If it exits or stays silent instead, put the old
   folder back, and the data if it was copied, and open the old build, which says the update didn't work.

A small helper does 2 and 3: a copy of the old build's program started with its own argument, since
nothing in the folder being exchanged should be running.

**Big data.** The copy is a clone where the filesystem has them (APFS on every Mac: instant at any size,
no extra space until something changes). Elsewhere it is a real copy, skipped with a log line when
there isn't room: the app's own migrations already run in one transaction (`kiln-sqlite`), so one
that fails leaves the data as it was. The copy covers the rarer case, a migration that worked in
a build that doesn't.

## What an app supplies

- its id, build number, data version, installed folder and data paths (not caches);
- a call when it is up.

## Worth keeping in mind

Not rules, and not enforced by the updater. Weigh them for each app:

- Data put back may hold an outbox whose mail has since been sent. Flint could wait until it is up
  before sending.
- Going back by hand to a build with an older data version means losing what was done since, or
  not being able to open the data at all.
- Offering a build again after it failed to start is annoying.
- A power cut in the middle of 2 should leave something that opens.
