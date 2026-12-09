# Verify: url-cache (kiln_net::url_cache, Markify and Flint adopt it)

Branch `url-cache`, head c53cccb, three commits on main 8aeebdf (f9fab25, f806e67, c53cccb).
I verified it independently on lemonstuff on 2026-12-08, in detached worktrees of `url-cache`
and `main`, with `RENDER_DISPLAY=:99`. I read the old `images.rs` and `artwork.rs` side by side
with `url_cache.rs` and the two new wrappers, wrote my own old-vs-new probe, and re-ran the checks.

## Verdict: MERGE-AFTER-FIXES

Flint's move is behaviour-identical, as far as code reading and my probe can tell: 58 of 58 probe
lines matched in each of 3 runs. Markify's move has two behaviour changes that break the rule for
Kiln extractions ("behaviour-identical to main"). Both are small and easy to put back. One is
deviation 7, which the builder disclosed. The other is a change to when eviction runs, which the
builder did not report. Fix both, re-run the Markify probe, and the branch can merge.

## Findings

### F1 (medium, must fix): deviation 7, Markify marks a URL failed when its file can't be written
`crates/kiln-net/src/url_cache.rs:511-514` sets `failed` whenever a fetch succeeded but the write
to `tmp/` or the rename failed. Old Markify (`main:apps/markify/crates/markify-core/src/artwork.rs:327-331`)
handed the bytes over and did **not** mark the URL failed. `store`'s `false` was ignored.

What users would see: while the disk is full, the art folder isn't writable, or `art/tmp` was
deleted under a running app, each cover shows once. Every other size of that cover then gets
`None` for 60 s, and so does the same size once the 192 MB decoded tier drops it, so the slot is
drawn empty. Old Markify downloaded it again and showed it every time.
The probe shows this (step `4-write-fail`):

| | old | new |
|---|---|---|
| load W at 64 px | 64 | 64 |
| load W at 32 px | **32** | **-1** |
| load W at 64 px again (memory) | 64 | 64 |
| load W at 24 px | **24** | **-1** |
| server hits for W | 3 | 1 |

Flint does need the mark: its old code put the URL in `failed` on a write failure
(`main:…/flint/src/images.rs:301-323`). So the rule has to be chosen per app, for example
`Config::fail_unstored: bool` (Flint `true`, Markify `false`), or a `Layout`-independent flag
with that meaning. Opus's design (§4 Step 2) suggested documenting this change. The lead's
Task 5 decision and the Kiln rule say behaviour-identical, so it has to go. The change can go
upstream if the owner wants it.

### F2 (low, must fix, not disclosed): Markify now evicts after any job, not only after a stored download
`url_cache.rs:515-517` runs `evict` after every job: disk reads, failures and stores. That is
Flint's old rule (`images.rs:330-332`, after every fetch, including failed ones). Old Markify
evicted only inside `store`, after a successful write (`artwork.rs:266-268`).

This only shows when the folder is already over the cap without a new download. That happens
when the cache opens over its cap: a build with a larger `DISK_CAP` filled the shared `art/`,
or the CLI's 1 GiB `Artwork::open` was pointed at it. Then:
- old Markify leaves the files alone until the next download it stores. Offline it never evicts.
- new Markify evicts down to 90 % on the first cover read from disk, or on the first failure.

From the probe, phase 2 (restart over phase 1's 10.4 MB folder with a 9 MB cap):

| step | old usage | new usage |
|---|---|---|
| `21-disk-hit` (load a cached cover) | (10388966, 5) | (179, 1) |
| `22-fail` (a 404) | (10388966, 5) | (179, 1) |
| `23-new` (a stored download) | same files in both | same files in both |

Both end in the same state once something is stored. Only the moment of eviction moves. The
builder's two oracle tests (`url_cache/tests.rs:416-452`) compare only the `evict` function on
random indexes, so they could not catch a change in *when* it runs. Fix: run the trigger only
after a store for Markify. That can be the same per-app flag as F1, or a second one, because
Flint must keep evicting after every job.

### F3 (informational): Flint's `fetch` is no longer one atomic batch
New `images.rs:117-133` calls `status` and then `request` for each URL, each under its own lock.
Old `images.rs:223-244` held the lock for the whole batch. If a URL lands between `status`
(Unknown) and `request`, it is queued again, and a worker reads it from disk
(`url_cache.rs:480-481`) instead of answering at once. The end state is the same: one `()` per
URL, and the file is promoted to `kept/` either by that read or by the render's read. Opus §4
Step 3 predicted this. It's harmless.

### F4 (informational): new Markify can call several callbacks on the caller's thread
In the same narrow race (a URL fails between `status` and `request`), `request` answers
`done(None)` inline (`url_cache.rs:309-312`). `Inner::deliver` (`artwork.rs:229-236`) then calls
**every** waiter queued under that URL in `waiting`, on the caller's thread. Old code called only
the caller's own `done` inline. Each waiter still gets `None` exactly once, so the outcome is the
same. Only the thread differs.

### F5 (informational): while a Markify request is pending, the Artwork can't be dropped
Markify's request closure holds `Arc<Inner>` (`artwork.rs:158-160`), and `Inner` owns the
`UrlCache`. While a request is pending, that is a cycle. The job always runs, which breaks it,
because Markify only queues at `Now`. Dropping a non-global `Artwork` with requests queued
therefore finishes them instead of dropping them, as old code did. Only tests and the CLI's
`artist_covers` bench use non-global instances. Nothing visible changes.

### Nits
- `url_cache.rs:297-298`: `failed_at` says "until it next succeeds or fails again", but nothing
  removes `failed` on success. That matches old behaviour, and Markify's prefetch skip rule
  depends on it. Fix the comment, not the code.
- `url_cache.rs:28`: Flint's idle workers now wake every 5 s instead of every 60 s. That is 8 threads, about 1.6 wakeups per second, with no effect on behaviour.
- Log lines: `[images] evicted` became `[mail-images] evicted` (`:539`). Markify gains an info line
  per eviction and a debug line per job (`:494-499`, with the URL redacted).
- Old Markify `get_url` used `notify_one`; `request` uses `notify_all`.
- `url_cache.rs:153`: `truncated` is `len >= max_body`, so a body of exactly `max_body` bytes counts as cut. It doesn't matter with
  `accept_all`, but it will matter once a FIX step adopts `complete_not_html`.
- `url_cache/tests.rs:420,439`: `cap = rng.below(total + 1)` can equal `total`. The old path then
  expects no eviction, but `new_evict` calls `evict` unconditionally and would evict down to 90 %.
  The fixed seeds happen not to hit it.

## The builder's deviations

| # | What | Judgement |
|---|---|---|
| 6 | Workers exit when the last handle drops | **Keep.** Neither app drops its global cache, so nothing changes in either app. My probe also showed that old Markify's workers *never* exit: each holds a strong `Arc` through its 5 s wait, so the others always re-upgrade. 6 s after dropping a second `Artwork`, old had 16 `markify-art` threads and new had 8. So this fixes Neon's thread leak, and only tests and the CLI bench can see it. Mention it in the ledger line. |
| 7 | Markify marks a URL failed when the write fails | **Revert before merge** (F1). It changes what users see whenever the cache can't be written. |
| 8 | Flint's waiters are told after eviction, not before | **Neutral.** Old code sent the `()`s and evicted while holding the lock the whole time. Anything that reads through the cache (`fetcher` → `read`) takes that lock first, so it saw the post-eviction state anyway. Only a direct folder listing could see the gap. That is the builder's 3 mismatches, which a lock barrier removes. A 150 ms sleep isn't needed. |
| — | `request` doesn't check the scheme; `prefetch` does | **Correct.** Both old apps queued non-web URLs from `fetch`/`get_url`, and the client failed them. Old Flint's `prefetch` skipped them. Probe steps `10-nonweb` and `7-nonweb` match. |
| — | `Fetch` returns `Option<Fetched>` | API only. Both apps' seams already reduced errors to `None`. Fine. |
| — | `failed_at` keeps Markify's prefetch skip rule | Correct: old `prefetch` skipped any URL that had *ever* failed (`artwork.rs:200`). `prefetch` has no callers. |
| — | No feature gate | Fine. sha1 0.10 and log 0.4 are already in both apps' lock files. |

## Probe

Everything is in the scratchpad: `server.py`, `run-probe.sh`, `probe/src/main.rs`, and logs in `logs/`.
- **Server:** a local Python HTTP server on 127.0.0.1 with a fixed port, because the URL, and so
  the file name, contains the port. It serves deterministic bytes, real PNGs padded with a
  private ancillary chunk, 404s, per-request delays, and per-path hit and in-flight counts.
- **Binary:** one Rust binary compiled the four modules as copies: main's and url-cache's
  `images.rs` and `artwork.rs`. The only patches are the cache folder, `Fetcher`/`Art` stubs,
  and, for Flint in both copies alike, `CAP` = 10 MB and `BACKGROUND_PER_DAY` = 6 MB.
- **Isolation:** each mode got a fresh temp folder and a fresh server, and ran phase 1 and then
  phase 2 (a restart over the same folder).
- **Output:** each step logs its results, the folder (path, size, content hash) and the server
  hits.

**Synchronisation, no settle sleeps:**
- Waits are on real signals: Flint's arrival receivers, Markify's callbacks and blocking `load`,
  and server in-flight counts polled until true.
- Before each Flint folder snapshot I call `background_queued()`, which takes the cache lock.
  Old code sends arrivals and then evicts under one lock hold, so once that returns, the eviction
  is done. That is the honest replacement for the builder's 150 ms.
- There is one sleep: 6 s after dropping a second `Artwork`, because old workers can only notice
  a drop on a timed-out 5 s wait.

Flint steps:
1. Startup over a pre-populated `new/`+`kept/`+`tmp/` folder: three `kept/` files with the same
   mtime (ties), a stale `new/` file, and a fresh `new/` file.
2. A render that misses, then `fetch` of the misses: a 404, a non-web URL, and a `new/` file
   promoted on read.
3. A render that hits.
4. A pure prefetch of three URLs, joined by `fetch` while all three are in flight. They stay
   Background and land in `new/`.
5. Four prefetches with three slots. The queued one is promoted to Now and lands in `kept/`, and
   evictions cross the cap with ties broken by hash.
6. The daily budget spent: prefetches stay queued, and a `fetch` of one of them runs it at once.
7. Four threads render and `fetch` the same slow URL: 1 hit, 4 arrivals.
8. A 404 again inside the window.
9. A file removed while indexed.
10. A write failure (`tmp/` renamed away).
11. Non-web `fetch`.
12. Thread names and counts.
13. Phase 2: a restart pushed over the cap with older tied files, then eviction after a failed
    fetch, then a render.

Markify steps:
1. Startup over flat files with tied mtimes, a non-hash file, a subfolder and `tmp/` leftovers.
2. Three simultaneous asks for one slow URL at two sizes: 1 hit, callbacks on `markify-art`
   threads.
3. The memory tier, then a disk read at a new size.
4. A failure, and a failure again: the inline callback runs on the caller's thread.
5. A write failure (deviation 7).
6. A file removed while indexed.
7. `prefetch`, then `load`.
8. Non-web.
9. A 9 MB body cut at 8 MiB: cached, doesn't decode, and evicts with ties.
10. Dropping a second instance.
11. Phase 2: a restart over the cap with a smaller cap, then a disk hit, a failure and a new
    download.

**Results** (3 runs per mode, and every mode gave byte-identical logs each run):

| | lines | match | differ | cause of each difference |
|---|---|---|---|---|
| Flint | 58 | **58** | 0 | — |
| Markify | 62 | 46 | 16 | F1: 2 result lines, plus W's hit count (3 vs 1) in all 9 `hits` lines from step 4 on; F2: 4 lines (usage and files after `21-disk-hit` and `22-fail`); deviation 6: 1 thread-count line |

The builder's own logs (`flint-old/new.log` 97/97, `markify-old/new.log` 99/99) are identical
to each other, but their Markify probe had no write-failure step and no step that opens over
the cap, so it couldn't see F1 or F2.

## Checks (both trees, same machine, shared targets)

| check | main 8aeebdf | url-cache c53cccb |
|---|---|---|
| crates/ `cargo test --workspace` | 133 passed | **154 passed** (+21, the url_cache tests) |
| crates/ `cargo clippy --workspace --all-targets -- -D warnings` | clean | clean |
| Flint build (`--features screenshots`) | ok, 0 warnings | ok, 0 warnings |
| Flint `cargo test --workspace` | 333 passed | 333 passed |
| Flint `cargo clippy --workspace --all-targets` | 0 warnings | 0 warnings |
| Markify build (`--features screenshots`) | ok, 1 warning (`SearchScope::route` unused, already on main) | ok, the same 1 warning |
| Markify `cargo test --workspace` | 436 passed, 3 ignored | 436 passed, 3 ignored |
| Markify `cargo clippy --workspace --all-targets` | 0 warnings | 0 warnings |
| `baseline.sh` on `:99` | — | **16/16 identical** (run 20261208-024024) |

The builder's claims hold: tests are main + 21, clippy is clean and baseline is 16/16. The app
checks ran through `tools/cargo-checks.sh`, with logs in
`~/.local/share/kiln-render/logs/cargo-20261208-021734` (main) and `…-023600` (url-cache).
I deleted the idle `~/Dev/.kiln-target/crates` target afterwards (total was 36 GB, over 25).

Final `df -h /` (after removing my worktrees): 67G free of 457G (85% used).
