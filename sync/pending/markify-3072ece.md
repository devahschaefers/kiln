# markify sync to 3072ece on 2026-12-06: port these upstream changes into the shared crates
  crates/markify/src/interact.rs  (extracted to kiln-core::selection)
    e448ff0 Core: a track's album reference carries the album's own artists
  crates/markify/src/recents.rs  (extracted to kiln-core::fs, kiln-core::env)
    e448ff0 Core: a track's album reference carries the album's own artists
  crates/markify/src/app.rs  (extracted to kiln-core::env)
    e448ff0 Core: a track's album reference carries the album's own artists
  crates/markify-core/src/api/covers.rs  (extracted to kiln-core::fs, kiln-core::time)
    e448ff0 Core: a track's album reference carries the album's own artists
  crates/markify/src/views/palette.rs  (extracted to kiln-ui::modal)
    ddc129f Home: album cards name an artist when one is known

Resolved 2026-12-06: nothing to port. e448ff0 only adds the new AlbumRef.artists field to struct literals in these files; ddc129f changes palette.rs row contents, not the modal parts in kiln-ui.
