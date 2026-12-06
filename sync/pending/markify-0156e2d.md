# markify sync to 0156e2d on 2026-12-06: port these upstream changes into the shared crates
  crates/markify/src/interact.rs  (extracted to kiln-core::selection)
    a664b3a App: the player is Spotify Connect's; the transport, queue and a device picker act on the account's playback
    68759f5 Playing elsewhere: the device's name alone on a narrow bar; lyrics and the bar's menu follow the shown song
    ce7107d Show what plays on another device: the bar, Now Playing, lyrics and the queue

Resolved 2026-12-06: nothing to port. These commits change playback and menu logic in interact.rs, not the selection helpers that moved to kiln-core::selection.
