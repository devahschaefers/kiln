# Optimistic updates: what Flint has, and a design for `kiln-ui::optimistic`

Status: **design note, nothing extracted.** PLAN.md ("Revised after owner review") asks for an
optimistic overlay shared between apps, generalised from Flint. Step secrets-outbox looked at
Flint's overlay and left it where it is. This note says why, and what to build once Markify's
library writes give it a second user.

## What Flint has today

Flint is optimistic in two layers. Only the first is generic today.

1. **The local store, under the outbox** (`flint-core/src/outbox.rs`, now on `kiln_outbox`):
   - Every intent changes the local mirror first: `apply_local_action`, or `put_local_message`
     for drafts and sends.
   - Then it enqueues an op, and the drain loop carries it to Gmail.
   - Server truth comes back through delta sync. Nothing is reconciled by sequence.
   - **Transient failure:** the op stays pending.
   - **Permanent failure:** the op is parked. The UI's banner (`list_troubled`) shows it, and a
     send turns `Failed`.
   - **Discard:** refetches the affected messages from Gmail (`Outbox::discard`).
   - That refetch is the only "rollback".
2. **The list on screen, ahead of the store** (`flint/src/app.rs`, in `FlintApp`):
   - `hidden: HashMap<ThreadRef, (ThreadAction, Option<u64>)>`: rows an action removes leave the
     list as soon as it is clicked.
   - When the local write lands, the entry records the current `list_seq`.
   - A list reload that *started* at or after that seq already reads the write, so the reload's
     completion drops the entry (`landed.is_none_or(|l| seq <= l)`).
   - `sweeps: Vec<Sweep>` does the same for bulk "Mark all done", by rule (a date section, or a
     category) instead of by ref. Rows a later page load brings in stay hidden too.
   - `RowFilter` is a snapshot of both that background loads test rows against. Loads fetch up to
     `HIDDEN_PAGES_MAX` extra pages, so a cleared top of the list doesn't reload blank.
   - **If the local write fails,** the entries go and the page reloads. The error is only logged:
     there is **no toast**.

## Why layer 2 was not extracted now

- **It is tangled into FlintApp.** The state is FlintApp fields. The rules are made in
  `thread_action`, `start_sweep`/`sweep_landed` and `reload_page`'s completion. Which actions
  remove a row from which screen is decided by `removes_from(action, view, hide_done)`, plus
  `can_mark_done` and `date_bucket_at`. All of that is Flint's mail model.
- **The generic kernel is tiny.** A keyed map of pending patches, each with a "landed at seq"
  mark, dropped by a reload that started after it, comes to about 20 lines. Extracting it now
  would add an API with one user and a wrapper as big as itself.
- **It only removes rows.** It patches nothing (no "starred now" or "renamed now" values), so
  it shows little about what Markify's writes will need.
- **The "rolled back with a toast" in PLAN.md doesn't exist yet.** Flint logs and reloads. A
  shared version would be new behaviour, not an extraction.
- **extract-4 is editing `apps/flint/crates/flint/src/app.rs` and kiln-ui's toast in parallel.**

## Proposed shape (build it with Markify's first library write)

Markify's planned writes (like, save, add to playlist; Markify TODO) patch rows rather than
remove them. Each needs: show it now, keep it while the write is in flight, drop it once a
snapshot includes it, and revert visibly if it fails. Build the shared version against both
apps then:

```rust
// kiln-ui::optimistic (or kiln-core if it needs no GPUI; the toast hook is the only UI part)
pub struct Overlay<K, P> { /* K: row key, P: the app's patch */ }

impl<K: Eq + Hash + Clone, P> Overlay<K, P> {
    /// Show `patch` over `key` now; a later patch for the key replaces it (an undo decides afresh)
    pub fn apply(&mut self, key: K, patch: P) -> Ticket;
    /// The write behind `ticket` landed locally while the app's snapshot counter was `seq`
    pub fn landed(&mut self, ticket: Ticket, seq: u64);
    /// It failed: drop it and hand back what it covered (the app reverts, toasts, reloads)
    pub fn failed(&mut self, ticket: Ticket) -> Vec<(K, P)>;
    /// A snapshot that started at `seq` arrived: drop every patch that landed at or before it
    pub fn snapshot(&mut self, started_seq: u64);
    /// The patch to draw over this row, if any
    pub fn get(&self, key: &K) -> Option<&P>;
    /// Rule patches (Flint's sweeps): a predicate over rows instead of a key
    pub fn apply_rule(&mut self, rule: impl Fn(&Row) -> Option<P> + 'static) -> Ticket;
}
```

- **Flint** keeps `ThreadRef` as the key, a "hidden" patch, and `Sweep` as a rule. Its
  `RowFilter` becomes `overlay.view()` filtered through `removes_from`. Its failure path gains
  the toast only as a separate, labelled behaviour change.
- **Markify** keys by track or playlist URI, with patches like `Saved(bool)`.
- **The link to `kiln_outbox`:** the overlay covers the time *before the local write*. The
  outbox covers the time from the local write to the server.
  - A permanent outbox failure arrives through the app's `Executor::fail`.
  - That is where the app reverts its local mirror (by refetch, like Flint's discard) and shows
    the toast. The overlay is gone by then.
  - Two improvements belong with the second user:
    - an `enqueue` that takes the app's transaction, so the local change and the op commit
      together (Flint writes them separately: neon-net.md §4.3 notes the crash gap);
    - a per-op event stream, so a UI can key its overlay by op id.
  - Neither changes Flint until it opts in.
