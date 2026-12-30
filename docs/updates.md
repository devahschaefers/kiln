# Updates: how a change becomes a release, and how an app moves to it

Every change on `main` is a release of the apps it touches. GitHub builds them; whoever has an app
installed is offered its newest build, and their own Mac signs it.

1. **The registry** (`crates/kiln-registry`): one signed file that says which apps there are and the
   release each has now.
2. **Releases** (`.github/workflows/release.yml`): build what changed and publish it on GitHub.
3. **The updater** (`crates/kiln-update`): asks the registry, downloads, signs, and moves an installed
   app to a new build, or leaves it exactly as it was.
4. **Clients**: an "Update ready" pill in each app (`crates/kiln-app-updates` and the app's
   `updates.rs`), the command line tool `kiln` (`crates/kiln-cli`), later maybe a window listing every
   app. Clients hold no update logic.

The registry and the updater know nothing about Flint, Folio or GitHub.

## The registry

A registry is an address with an `apps.json` under it: a folder, or anything that serves files over
HTTP. Kiln's is `https://github.com/devahschaefers/kiln/releases/latest/download`, which GitHub leads
to the files of the release marked as latest. That is no API call, so there is no rate limit.

    { "signature": "…",
      "signed": { "format": 1, "apps": [
        { "id": "folio", "name": "Folio", "release": {
            "build": 1160, "version": "0.1.0", "commit": "34dfeed…",
            "published_at": "2026-12-28T04:00:00Z",
            "notes": ["Folio: several PDFs open as tabs"],
            "data_version": 6, "oldest_data_version": 0,
            "files": { "macos-aarch64": { "url": "https://…/folio-1160-macos-aarch64.tar.zst",
                                          "sha256": "…", "size": 1 } } } } ] } }

- `build` alone orders releases: it is the number of commits up to the one it was built from.
  `version` is for people.
- `data_version` is the shape of data this build writes; `oldest_data_version` the oldest it can
  bring up to date. A build isn't offered to data it can't read.
- A `url` is a whole address, or a path beside `apps.json`: a local folder is a registry too.
- Only the newest release is there. One that lacks a target, or can't read some old data, leaves
  those users where they are.
- Unknown fields are ignored; a `format` above what the client knows means "no update", not an error.
- A packed app is what its folder holds, without the folder's name. Unpacking refuses anything that
  would land, or link, outside the folder. It is a `.tar.zst`; `kiln` is a plain `.tar`, as its first
  install has only a Mac's own `tar`, which can't read zstd.

**The signature** (Ed25519) is over the bytes of the value of `signed`, just as they are in the file:
reformatting it breaks it. The client looks at nothing in there before the signature is verified, and
the file has the SHA-256 of every packed app, so one key vouches for all of it. The public key is in
the apps, beside Kiln's address: `KILN_REGISTRY` in `crates/kiln-registry/src/registry.rs`.

Beside it, `apps.json.sig` has the same key's signature over the whole file, in the form
`ssh-keygen -Y verify` takes. Only `script/install-kiln` reads it: a Mac's own `openssl` knows no Ed25519.

    kiln-registry make-key-pair --private-key-file FILE

prints the public key, for that constant and `script/install-kiln`. The one line in `FILE` is the secret
`KILN_REGISTRY_PRIVATE_KEY` of the GitHub environment `release`; keep a copy somewhere safe.
Publishing fails when the two don't belong together.

**When the key is lost**, make a new pair and replace both. The next run then can't trust the old
`apps.json` and builds every app anew. Apps that are installed have the old public key and refuse
what the new one signs, so each has to be installed by hand once more. The same goes for a key that
someone else got hold of.

## Releases

`released-apps.json` lists the apps that are released, `kiln` among them, and what they are built for.
The steps are in `script/release`, which runs on any Mac too:

1. **changed**: the apps whose files differ from the commit of their own release. An app's files are
   `apps/<id>` (or its `own_paths`) and the `shared_paths` in the list, without `*.md` and `docs/`. Pushes that got no run
   of their own are covered this way, and so is an app that failed to build: it is tried again by
   the next run. The run is red either way.
2. **build**, for each app and target: `script/app --bundle-only`, signed ad hoc. The build's number,
   version and data versions come from the program itself (`folio --build-info`).
3. **publish**: a draft release `build-<N>` with the packed apps and the new `apps.json`, then made
   the latest one, so nobody sees half a release. An app that wasn't built keeps its entry, whose
   file is in an older release: **don't delete old releases** that are still referred to. What's new
   is the subjects of the commits that touched the app.

One run at a time; of those that wait GitHub keeps the newest. A run can be started again at any
time: a published release is never changed, a second one for the same commit is `build-<N>-2`.
Publishing fails when `main` got a change to a workflow in the meantime (GitHub's token may not release
a commit with other workflows than `main` has): the run of that change releases both.

**Going back a build:** on GitHub, edit an older release and set it as the latest. Its `apps.json` is
then what apps see, for every app in it. Those already on the newer build stay there. This holds
until the next push to `main`, which releases what is on `main`, so fix or revert the change there.

**Adding an app:** a line in `released-apps.json`; its `script/app --bundle-only`, which passes
`KILN_BUILD_NUMBER` to the compiler, writes what `--build-info` answers into the bundle and prints
where the bundle is; `--build-info` (`kiln_core::build_info`) first thing in its `main`; and its side
of "In the apps" below. For `kiln` to know it, its program has its id for a name, its bundle identifier
is `dev.kiln.<Name>` (Flint and Markify keep the ones they had before Kiln), and its data is in the
folder `kiln_core::dirs` gives for its id. Its releases are public: nothing in the bundle may be a
secret, or not ours to give out.

**Adding a target:** a line in the list with its GitHub runner, and how to build for it in
`script/release`. An app is released once all its targets are built.

A release made by hand must not be marked as latest: it has no `apps.json`.

## Moving to a new build

An installed app is one folder (`Folio.app`, `~/.local/lib/folio`), swapped whole.

1. While the app runs: check, download, verify (size, SHA-256), and on macOS sign. The client shows
   "Update ready".
2. The user restarts. Once the app has quit, exchange the two folders in one atomic rename and
   keep the old one. If `data_version` differs, first copy the data.
3. Open the new build. When it is up it says so. If it exits or stays silent instead, put the old
   folder back, and the data if it was copied, and open the old build, which says the update didn't work.
   On macOS the helper then opens the running app once more, as a click on its icon would, for an app
   a background process starts stays behind the other windows.

A small helper does 2 and 3: a copy of the old build's program started with its own argument, since
nothing in the folder being exchanged should be running. On macOS it is a copy of the whole bundle,
as macOS ends a signed program that isn't in its bundle. Elsewhere it is the program alone, which has
to start without the rest of its folder (libraries it links to; ones it loads later are fine).

What the updater keeps is beside the installed folder, in `.<its name>-updates`: the app that is ready,
the one before this, the copy of the data until the new build is up, a record and a log. The app's
own updater and `kiln` share all of it. Two locks keep them apart: `preparing.lock` while one makes a
release ready (`kiln`: for the whole upgrade), `helper.lock` while an app is moved. Whoever comes
second leaves it, and says so.

**Data is never deleted to put older data back.** What the new build had made of it goes to
`data-replaced-<time>` in there, and the message says so. Nothing deletes that folder. Copies of data
are in folders only the user can look into, as others can look into `/Applications`.

It waits 1 minute for the app to quit, else nothing happens and the update stays ready; 1 minute
for the new build to be up, or 10 when `data_version` differs. An app opened by hand meanwhile exits
at once: the helper opens it when it is done. A build that didn't come up isn't offered again.
A build without this updater can't say that it is up, so it must not be released.

**Big data.** The copy is a clone where the filesystem has them (APFS on every Mac: instant at any size,
no extra space until something changes). Elsewhere it is a real copy, skipped with a log line when
there isn't room: the app's own migrations already run in one transaction (`kiln-sqlite`), so one
that fails leaves the data as it was. The copy covers the rarer case, a migration that worked in
a build that doesn't.

## Signing on the user's Mac

To macOS an app is whoever signed it: what the user allowed it (its Keychain items, its folders)
holds for a new build only if that satisfies the installed app's designated requirement. GitHub has no
certificate, so its builds are signed ad hoc and satisfy nobody's. The updater therefore:

1. checks that the download's own signature is intact;
2. leaves a build that already satisfies the requirement as it is;
3. else signs it with the certificate the installed app has, or after a renewal with any other that
   gives an app satisfying the requirement. Identifiers, entitlements and flags stay;
4. only takes the result if it satisfies the requirement.

An installed app that is itself signed ad hoc takes an ad-hoc build as it is. A first install is signed
with an Apple Development certificate if this Mac has one, and else stays signed ad hoc.

When this Mac can't sign (no certificate, `codesign` fails, or a question about the key goes
unanswered for 2 minutes), the installed app stays, the log says why, and the state is `CannotSign`,
for clients to show. Each check tries again with the download it has. Only certificates that
`security find-identity -v -p codesigning` lists count, so not the self-signed one
`script/local-code-signing` makes.

**With a paid Developer ID later:** sign and notarize in `script/release build` on GitHub. People who
installed such a build get the next ones untouched (2). A Mac whose installed app has another
certificate keeps signing builds with that one, until a Developer ID build is installed there by hand.

## The command line tool

`kiln` does what its help says, for the apps in `/Applications` and `~/Applications` and for itself.

- **It never runs an app to learn about it.** A build that doesn't know `--build-info` would open, on
  the real data. The build is `CFBundleVersion`; the data version is in the bundle's
  `Contents/Resources/build-info.json`, with the names of the data to copy. Builds without that file
  have an unknown data version, which counts as another one: the whole data folder is copied first.
- **An app that is open** is asked to quit as the Dock does, so Folio can ask about unsaved work and
  Flint save an open message and unsent replies as drafts. If it hasn't quit after 1 minute (Flint
  stays open when it can't save one) it is left as it is. Otherwise the helper moves it, opens it
  without coming to the front, and puts it back if it doesn't come up. The helper is a copy of `kiln`,
  and finishes also when the terminal is closed. macOS opens the app, not `kiln`, so nothing of the
  terminal's environment or permissions gets to it. Until the new build is up, `kiln
  upgrade` says that the app is moving, not that it is up to date.
- **A build from before the updater** (its bundle has no `build-info.json`) is never installed, and
  nothing is touched: it could not say that it is up, and would be undone after 10 minutes of use.
- **An app that is closed** stays closed, so nobody knows yet whether the new build comes up. The build
  before stays in `.<its name>-updates/previous`, and if the data version differs a copy of the data in
  `data-copy`, until the new build has come up. There is no command to go back to them.
- **Itself:** it is in `~/.local/lib/kiln`, with a link in `~/.local/bin`. `kiln upgrade` moves it last,
  starts the new one once, and puts the old one back if that doesn't work.
- **Uninstalling** moves the app to the Trash, and deletes what the updater kept but no data, nor
  copies of data.
- **First install:** `script/install-kiln`, from `main`. It has the registry's address and public key,
  and installs nothing that isn't in a list signed with that key. It takes an older list with that
  signature too, and so an older `kiln`: whoever can replay one can hold back updates, not forge them.

To try it away from the real apps: `KILN_REGISTRY_ADDRESS` and `KILN_REGISTRY_PUBLIC_KEY` (together),
`KILN_APPLICATIONS` (a folder), `HOME`, and `KILN_TIME_LIMIT` (seconds, for everything it waits for).
An app it opens is opened by macOS and knows nothing of these: **never upgrade an open Flint, Folio or
Markify this way, for it comes back on the real data.** `crates/kiln-cli/tests` use the test app.

## What an app supplies

- its id, build number, data version, installed folder and data paths (not caches), and
  `KILN_REGISTRY`;
- a call first thing in `main`, before its instance lock and its data, as the program may be running
  as the helper;
- a call when it is up.

## In the apps

`crates/kiln-app-updates` holds what is the same in all three:

- **Which copies update**: those with a build number that run from where an install puts them
  (`X.app` outside cargo's `target`, or `…/lib/<id>`). `cargo run`, tests and renders never ask.
- **When it looks**: 20 seconds after the app is up, then every 4 hours, on a thread of its own.
  A check that fails is only logged. Nothing shows before a build is ready to be moved to.
- **Up** is: the app said its data is open, and its window has drawn twice. A window nobody can see
  isn't drawn again (a locked screen), so a second after it opened counts too. Neither needs a network
  or an account, and nothing in an app's launch may wait for one, or for an answer from the user (macOS
  can ask before it lets a new build read a Keychain item). An app that quits before it is up, but has
  its data open, says so as it quits: only a crash or an exit of its own is a build that doesn't work.
- **Data that can't be opened**: on trial the app ends. Otherwise Folio and Markify go on without it and
  look for updates as ever, but say so (`report_data_unreadable`): a copy from before this build then
  stays in the updates folder, as `data-kept-<time>`. (Flint doesn't open without its store.)
- **The words** of the one line after an update that failed, when this Mac can't sign, and when a
  restart didn't work. Each app shows them as it shows its other notices, once its window gets frames:
  behind a locked screen nobody would see them.

The app itself has the pill, and the restart: its own quit, with the same questions and the same wait
for what is being saved. Whatever asks the app to quit takes that one way, a request from outside too
(`kiln_ui::quit`): Folio asks about unsaved edits, Flint saves what is being written as drafts and
stays open if it can't. `launch` comes first in `main`, before the log, the instance lock and the data.

While a new build is **on trial** (`is_on_trial`) its data may yet be put back:

- When it can't open its data it ends, and changes nothing: the build before it opens that data.
- What reaches beyond the app's own data waits until it is up. Flint neither syncs nor sends.

| | Put back with the build | Left out |
|---|---|---|
| Folio | the store with all documents and ink, the window's place | caches, the lock, documents to reopen, the log |
| Flint | the mail store (with drafts, the outbox and the sealed sign-ins), attached files waiting to be sent | caches, the lock, the log |
| Markify | the library, recent searches, open folders, Spotify's name for Liked Songs, the volume | the sign-ins, Soloist and its pairing, caches, the log |

Data is only copied when `data_version` changes, so a build that writes any of these in a new way
has to raise it. Each build names its data in what `--build-info` answers (`data_paths`), so `kiln`
puts back the same as the app does. For a build from before that it is the whole data folder.

**Trying it out.** In a debug build `KILN_TEST_REGISTRY="<address> <public key>"` takes the place of
Kiln's registry, and `KILN_PRETEND_UPDATE=ready|failed|cannot-sign` shows the pill or a notice without
one. `tools/test-registry.sh` makes a registry in a folder; `apps/folio/script/check-update` and
`tools/check-update.sh flint|markify` go through an update that works and one that doesn't, on Linux,
with real builds and real clicks.

## Worth keeping in mind

Not rules, and not enforced by the updater. Weigh them for each app:

- Data put back may hold an outbox whose mail has since been sent. So Flint sends nothing until it is up.
- Going back by hand to a build with an older data version means losing what was done since, or
  not being able to open the data at all.
- Offering a build again after it failed to start is annoying.
- A power cut in the middle of 2 or 3 should leave something that opens. Data that was being put back
  is put back when the app is next opened, unless it was used since: then it stays, and the copy is kept
  in `data-not-put-back-<time>`.
