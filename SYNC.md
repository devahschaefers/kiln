# Keeping Kiln in step with the GitHub repos

Until the owner calls the cutover, Flint and Markify are developed in their own GitHub repos
(devahschaefers/flint, devahschaefers/markify). Kiln holds a copy of each under `apps/`, with
full history, and changes those copies only to switch them onto the shared crates.

## Running it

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

## Cutover (later, when the owner says)

Freeze merges to the GitHub mains briefly, run a final `script/sync`, then make Kiln the
place where work happens. Branches still open upstream land with
`git merge -X subtree=apps/<app> <app>/<branch>`, since their history is in Kiln.

## Shared dependency versions

The shared crates name their own versions of what they share with the apps (for example
`kiln-ui` depends on `gpui-kit = "0.9.0"`). If upstream bumps one of those in an app, a sync
merges cleanly but the app then holds two copies, and types stop matching (`kiln_ui::px`
returns the other copy's `Pixels`). The build after the sync catches it. Bump the shared
crate to the same version in the same merge.
