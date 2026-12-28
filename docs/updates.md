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
  bring up to date. A build is never offered to data it can't read, older or newer.
- Unknown fields are ignored; a `format` above what the client knows means "no update", not an error.
- Publishing writes the files, then the release, then `latest.json` (atomic rename), so a reader
  never sees a release whose files aren't there. Withdrawing a release only edits `latest.json`.

## Moving to a new build

An installed app is one folder (`Folio.app`, `~/.local/lib/folio`), swapped whole.

| Step | App is | If it fails |
|---|---|---|
| 1. Check | running | say nothing, try later |
| 2. Download; check size, SHA-256, and on macOS that the new bundle satisfies the installed one's designated requirement | running | delete it, try later |
| 3. Staged: the client shows "Update ready" | running | |
| 4. The user restarts; wait for the app to quit | quitting | give up, change nothing |
| 5. Snapshot the data (clone where the filesystem can) | closed | reopen the old build |
| 6. If `data_version` differs: the **new** build migrates a **copy** of the data (the rehearsal) | closed | reopen the old build; the real data was never touched |
| 7. Exchange the two folders in one atomic rename | closed | reopen the old build |
| 8. Trial launch: the new build migrates the real data, opens it and draws its window, then says it passed | open | put back the old folder and the snapshot, reopen the old build |
| 9. Passed: keep the old folder until the next update | open | |

- A build that failed 6 or 8 is remembered and not offered again. The old build says plainly that
  the update didn't work and that nothing was lost, once.
- **Until the trial passes, the app does nothing that leaves the machine** (Flint sends no mail and
  Markify changes no library). Step 8 may restore the snapshot, and a restored outbox must not
  hold something already sent.
- Each step is written to a journal before it happens. After a crash or power cut at any point, the
  next launch, of either build, finishes or undoes the update.
- Steps 4 to 9 run in a helper: a copy of the old build's program started with its own argument, so
  there is no second program to ship, and it doesn't live in the folder being exchanged.
- **Going back** by hand is offered only while `data_version` is the same in both builds. It swaps the
  folders and keeps the data. Restoring a snapshot after the app has been used would lose work.

## What an app supplies

- its id, build number, data version, installed folder and data paths (not caches);
- a way to migrate and open a copy of its data at a given path, without the Keychain or network;
- a call when its data is open and its window is drawn (the trial passed);
- holding back outward work until then.
