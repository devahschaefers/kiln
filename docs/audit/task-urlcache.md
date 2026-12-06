# Task: design kiln-net's shared URL byte cache (analysis only, read-only)

Kiln unifies two GPUI desktop apps. Flint is a mail client at ~/Dev/Flint. Markify is a Spotify client at ~/Dev/Markify. Both are the apps' GitHub checkouts, and Kiln's copies are identical.

Shared crates already exist:
- `kiln-net`: a ureq `Client`, a retry `Policy`, `Error{kind,status}` and Retry-After parsing.
- `kiln-sqlite`, `kiln-core` (dirs, fs::write_atomic, time) and `kiln-ui`.

Both apps keep a disk-and-memory cache of bytes fetched by URL:
- Flint: `crates/flint/src/images.rs` for mail images. It has a 1 GB disk budget, an LRU plus prefetch-aware eviction, 8/3 parallel fetches, a 500 MB/day background budget and a 60 s failure retry.
- Markify: `crates/markify-core/src/artwork.rs` for album art. It has a 512 MB disk budget, 192 MB of decoded memory, 4 threads, a 20 s timeout and an 8 MB cap. `crates/markify/src/art.rs` is the GPU image store, which has no eviction (markify#5).

Read the earlier analyses in /private/tmp/claude-501/-Users-devahschaefers-Dev/b2a79f3f-056d-4c00-8f17-4088b4d45c00/scratchpad/audit/:
- opus-nonui.md and neon-nonui.md: the "url_cache" sections.
- opus-net.md §1.6 and step 10, and neon-net.md: Neon proposed a `UrlCache` unifying both caches.

## What to produce
1. **Side-by-side inventory**, with file:line, of everything both caches do:
   - keys and hashing, disk layout, index/metadata, eviction policy and budgets;
   - what happens on startup (scan, rebuild);
   - concurrency: threads, queueing, dedupe of in-flight requests, priorities and prefetch;
   - failure handling: negative cache, retry timing, permanent failures (Markify's prefetch permanent-fail bug);
   - validation before caching (Neon found that Markify caches truncated or HTML bytes);
   - size caps, timeouts, URL scheme checks;
   - decode (where and when), the memory tier, how callers wait (callbacks vs futures);
   - GPUI integration, cancellation, tests and fakes.
2. **Classify each concern** as SAME, SIMILAR (shareable with a parameter) or APP-SPECIFIC. Judge from the code.
3. **Propose the API** for `kiln_net::url_cache`, or a separate crate if that's better: types, signatures, defaults, and what each app overrides. Keep it minimal: only what both apps need now.
   - Include where decoding and the GPU texture store belong. Are they shared or per-app? Does Markify's ArtStore eviction (markify#5) belong here?
4. **Propose a migration plan**, each step behaviour-identical, with its risks. Expect risks such as eviction-order differences, disk layout and file names (existing caches on users' disks must keep working or be safely discarded), timing, and thread counts.
   - Mark which existing bugs the shared design would fix, as separate labelled FIX steps.
5. **List bugs** you find, with file:line and a concrete failure scenario. Mark the ones you verified by reading the code closely.

## Rules
- Read-only. Don't edit, build, run or test anything in ~/Dev/Flint or ~/Dev/Markify; other agents work there.
- Never open or print credentials, tokens, or the apps' real data or cache folders.
- Write your whole result as markdown to the output file named in your task line. Your final message is a 10-line summary.
