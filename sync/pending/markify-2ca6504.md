# markify sync to 2ca6504 on 2026-12-08: port these upstream changes into the shared crates
  crates/markify/src/interact.rs  (extracted to kiln-core::selection)
    ca8bc76 App: queue notes wait for Spotify; every play button resumes like space
    aa3e670 Connect: let the player decide play/resume and queue/start before the first cluster
    97c59ef Connect: fix the tester's findings in the controller
  crates/markify/src/session.rs  (extracted to kiln-core::env)
    440b5a3 Connect: Soloist's id from its real ready line only; own device = that id; queue commands keep their aim
    97c59ef Connect: fix the tester's findings in the controller
  crates/markify/src/app.rs  (extracted to kiln-core::env)
    ca8bc76 App: queue notes wait for Spotify; every play button resumes like space
    aa3e670 Connect: let the player decide play/resume and queue/start before the first cluster
    97c59ef Connect: fix the tester's findings in the controller
  crates/markify/src/views/palette.rs  (extracted to kiln-ui::modal)
    aa3e670 Connect: let the player decide play/resume and queue/start before the first cluster
    97c59ef Connect: fix the tester's findings in the controller
  crates/markify-core/src/soloist/process.rs  (extracted to kiln-net::client)
    2ca6504 Soloist: a keeper stops it when Markify ends, even by SIGKILL
    11f350d Soloist: stop a leftover before setup-api-key, which needs the data directory's lock too
    d965292 Soloist: the tester's round-four parser table as a test; report: round four's test runs
    9191cc0 Soloist: Markify's own id is the ready line's alone; an id in its events is logged, never taken
    440b5a3 Connect: Soloist's id from its real ready line only; own device = that id; queue commands keep their aim
    e40accc Connect: identify Markify's device only by proof; drop queue edits made against another queue
    180a74e Soloist: take its id only from its own ready line; fix two flaky starts
  crates/markify/src/views/root.rs  (extracted to kiln-ui::shell)
    ca8bc76 App: queue notes wait for Spotify; every play button resumes like space
    aa3e670 Connect: let the player decide play/resume and queue/start before the first cluster
    97c59ef Connect: fix the tester's findings in the controller
  crates/markify/src/views/root.rs  (extracted to kiln-ui::windowing)
    ca8bc76 App: queue notes wait for Spotify; every play button resumes like space
    aa3e670 Connect: let the player decide play/resume and queue/start before the first cluster
    97c59ef Connect: fix the tester's findings in the controller
  crates/markify/src/dev.rs  (extracted to kiln-dev::{config,steps,runner,shot})
    d0b7939 Dev: offline and episode Connect fixtures for screenshots
  crates/markify/src/app.rs  (extracted to kiln-dev::config)
    ca8bc76 App: queue notes wait for Spotify; every play button resumes like space
    aa3e670 Connect: let the player decide play/resume and queue/start before the first cluster
    97c59ef Connect: fix the tester's findings in the controller

Resolved 2026-12-08: nothing to port. Every hunk is in the app's own part of these files (not nearest(), env_set, the MARKIFY_NO_SYNC read, the dev field, the palette's ModalPanel/Scrim, install_official's download, root_frame/drag_band, the row windowing, or dev.rs's runner); see docs/sync/markify-2ca6504.md §0. The merge is pinned to 2ca6504, not markify/main.

Imported as one squashed commit (not a merge), with Soloist's real device id replaced by a made-up UUID; see docs/sync/markify-2ca6504.md.
