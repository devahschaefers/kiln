# Issues

Known defects and gaps, most severe first. Strike an item through when it is fixed and note the
commit; don't delete it.

- **Low** — A bookmark set before the store has answered for the document is dropped
  (`toggle_bookmark`, `crates/folio/src/app.rs`). On a slow disk that also fails
  `script/check-update`, which sets one early.
- **Low** — Quitting a build that was just installed before its store is open counts as a build that
  doesn't work: the one before it comes back, and the new one isn't offered again.
