# Keeping Kiln in step with the GitHub repos

**Retired: the cutover happened on 2026-12-08.** Kiln is now where Flint and Markify are
developed. The GitHub repos devahschaefers/flint and devahschaefers/markify each got a last
README note pointing here and were archived (read-only). `script/sync` refuses to run.

- Flint is in Kiln up to upstream `main` as it was at the cutover, with full history.
- Markify is in Kiln with full history up to `ee8c109`. Its last 23 upstream commits
  (`ee8c109..2ca6504`) came in as one squashed commit (`docs/sync/markify-2ca6504.md`): they
  carry a real Spotify Connect device id, which Kiln, a public repo, must not hold. That's why
  `script/sync markify` must never run again: 2ca6504 isn't an ancestor, so a merge of
  upstream would bring those commits, id included, back in.
- Branches left unmerged upstream stay readable in the archived repos: Markify
  `connect-speaker`, `remote-playback`, `scroll-perf-baseline`, `night/2026-12-05-nowplaying-neon`,
  `wip/connect-fixes-2026-12-08`, `backup/render-38a1412`; Flint `types-cleanup`, `signing`.
  To bring one in, port its changes as new commits (cherry-pick or apply its diff under
  `apps/<app>`), and for Markify check them for the device id first. Never merge their history.
- `sync/ledger.tsv` stays as the record of what moved from each app into `crates/`.

The rest of this file describes how syncing worked before the cutover.

## Running it (before the cutover)

```bash
script/sync --dry-run   # what would come in, and which extracted files upstream touched
script/sync             # merge both apps' main
script/sync markify     # one app
```

It fetches (never pushes: the `flint` and `markify` remotes have push URLs set to `DISABLED`)
and merges `<app>/main` with `git merge -X subtree=apps/<app>`. Because the import kept
upstream's commits as they are, every sync merges from the last synced commit; nothing is
re-applied. Branches in flight upstream (portrait-layout, connect, signing...) arrive once they
land on upstream main. A branch can also be merged directly for a preview:
`git fetch markify connect && git merge -X subtree=apps/markify markify/connect`.

## The ledger

`sync/ledger.tsv` lists every app file whose behaviour Kiln moved into `crates/`, and where it
went. Each extraction step adds its lines. On a sync, any upstream commit touching a listed
path is printed, and recorded in `sync/pending/<app>-<sha>.md`, even when git merges cleanly:
a clean merge into a file that is now a thin re-export can still mean upstream fixed or
changed behaviour that has to be carried into the shared crate. Delete the pending note once
it's ported.

## Conflicts

Kiln keeps its edits inside the app copies small, so upstream edits rarely collide:

- An extracted module becomes a thin re-export in the app (for example
  `apps/markify/crates/hearth/src/zoom.rs` is `pub use kiln_ui::zoom::*;`). Call sites stay
  as they were.
- App-specific values (colours, sizes, the app's theme) stay in the app's own files.

When a sync does conflict:

1. **`Cargo.lock` only**: handled by the script. Upstream's lockfile is taken, and
   `cargo metadata` adds Kiln's path crates back without upgrading anything else.
2. **An extracted file** (upstream edited code Kiln replaced with a re-export): keep Kiln's
   side of the file, and port upstream's change into the shared crate in the same merge
   commit. If upstream's change is app-specific, it goes into the app's override or wrapper,
   never as an app special case in the shared crate.
3. **`Cargo.toml`** (upstream changed dependencies or members): take both sides. Keep Kiln's
   path dependencies and add upstream's changes.
4. **Anything else**: resolve as with any merge. If in doubt, prefer upstream and redo the
   Kiln edit on top.

After a merge with any of the above, both apps must still build, and `cargo test` and
`cargo clippy` must pass in `apps/flint`, `apps/markify` and `crates/` before the next
extraction step starts.

## Cutover (as planned; done 2026-12-08, see the top)

Freeze merges to the GitHub mains briefly, run a final `script/sync`, then make Kiln the
place where work happens. Branches still open upstream land with
`git merge -X subtree=apps/<app> <app>/<branch>`, since their history is in Kiln.

## Shared dependency versions

The shared crates name their own versions of what they share with the apps (for example
`kiln-ui` depends on `gpui-kit = "0.9.0"`). If upstream bumps one of those in an app, a sync
merges cleanly but the app then holds two copies, and types stop matching (`kiln_ui::px`
returns the other copy's `Pixels`). The build after the sync catches it. Bump the shared
crate to the same version in the same merge.
