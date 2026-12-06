# Now Playing and the media keys: wiring `markify-macos`

`crates/markify-macos` handles what macOS shows in Control Center, on the lock screen and on AirPods, and it takes the media keys. Those are F7–F9, headphone buttons, and Control Center's buttons and scrubber. It doesn't depend on GPUI. The app gives it the player's state and gets `RemoteCommand`s back. On other platforms the same API does nothing.

Compared with today's `crates/markify/src/now_playing.rs`, it adds the cover, a tested dictionary builder, a channel option, and main-thread checks. The commands and the throttle work the same way, so switching is a small change in `app.rs`. `now_playing.rs` can then be deleted, or kept as a thin adapter.

## Threads

| Call | Thread |
|---|---|
| `NowPlaying::new(on_command)`, `NowPlaying::with_channel()` | main; returns `None` on any other thread |
| `update`, `clear`, dropping it | main; enforced, because `NowPlaying` is neither `Send` nor `Sync` |
| `on_command` | called by macOS on the main thread |
| the `Receiver` from `with_channel` | any thread |
| `TrackInfo`, `Artwork::from_rgba`, `Artwork::from_encoded`, `entries` | any thread |

GPUI runs `MarkifyApp::new` and every entity update on the main thread, so creating and updating from `MarkifyApp` is correct as it stands. The one costly step is `Artwork::from_rgba`, which PNG-encodes the cover in a few ms. Do it on the artwork cache's fetcher thread (the `done` callback) or on the background executor, not in `update`.

## Steps in `crates/markify`

1. **Dependency.** In `crates/markify/Cargo.toml`, add `markify-macos = { path = "../markify-macos" }`. It can go under `[dependencies]` for every platform, because elsewhere it's a no-op. The `objc2-*` and `block2` lines that only `now_playing.rs` uses can then go.

2. **Create it in a live run only**, where `now_playing` is built today. Fixture, screenshot and test runs must never register: an agent's run must not take the owner's media keys or show up in their Control Center.
   ```rust
   let now_playing = if matches!(mode, Mode::Live) && !crate::dev::shot_requested() {
       let (remote_tx, mut remote_rx) = futures::channel::mpsc::unbounded::<RemoteCommand>();
       tasks.push(cx.spawn(async move |this, cx| {
           while let Some(r) = remote_rx.next().await {
               if this.update(cx, |this, cx| this.remote(r, cx)).is_err() {
                   break;
               }
           }
       }));
       markify_macos::NowPlaying::new(move |r| {
           let _ = remote_tx.unbounded_send(r);
       })
   } else {
       None
   };
   ```
   `new` already returns an `Option`, which is `None` off the main thread. `remote()` keeps its match. Only the enum's name changes: `RemoteCommand::{Play, Pause, Toggle, Next, Previous, Seek(ms)}`.

3. **Update it on every player change.** This is the place in `app.rs` that calls `np.update(&self.now)` today. Every change in `PlayerState` counts, including position ticks: `update` throttles internally. It only talks to macOS when one of these changes:
   - the song (`TrackInfo::id`);
   - its cover;
   - play/pause;
   - the position, by more than 1.5 s from where macOS's own clock would be, as after a seek.

   Steady position events cost a comparison each.
   ```rust
   if let Some(np) = &mut self.now_playing {
       match &self.now.track {
           Some(t) => {
               let info = markify_macos::TrackInfo {
                   id: t.uri.clone(),
                   title: t.name.clone(),
                   artist: t.artist_names(),
                   album: t.album.name.clone(),
                   duration_ms: t.duration_ms,
                   artwork: self.np_cover.as_ref().filter(|(uri, _)| *uri == t.uri).map(|(_, a)| a.clone()),
               };
               np.update(&info, self.now.position_ms(), self.now.playing);
           }
           None => np.clear(),
       }
   }
   ```

4. **Fetch the cover when the song changes.** Keep one `Artwork` per song in a field, here `np_cover: Option<(String, markify_macos::Artwork)>`. A cover counts as unchanged only while it is the same `Artwork` value (shared bytes), so don't rebuild it on each update. When `self.now.track`'s URI changes:
   ```rust
   let uri = t.uri.clone();
   let (tx, rx) = futures::channel::oneshot::channel();
   let done: markify_core::artwork::Done = Box::new(move |img| {
       // Fetcher thread: encode here, off the main thread
       let _ = tx.send(img.and_then(|i| markify_macos::Artwork::from_rgba(&i)));
   });
   let ready = markify_core::artwork::Artwork::global().get(&t.album.art, 600, done);
   // Cached already: encode now (background executor if you prefer), else wait
   tasks.push(cx.spawn(async move |this, cx| {
       let art = match ready {
           Some(img) => markify_macos::Artwork::from_rgba(&img),
           None => rx.await.ok().flatten(),
       };
       if let Some(art) = art {
           this.update(cx, |this, cx| {
               this.np_cover = Some((uri, art));
               this.player_changed(cx); // or whatever re-runs step 3
           }).ok();
       }
   }));
   ```
   600 px is plenty: Control Center draws covers at about 60 pt, and the lock screen draws them larger. The cover arrives after the title. `update` sees that the cover changed and pushes again.

5. **Clear on stop or sign-out**, with `np.clear()` (step 3 handles "no track"). Dropping `NowPlaying` unregisters the media keys and clears the entry, so the app quitting needs nothing extra.

## Which player events matter

| Player change | What macOS gets |
|---|---|
| New track (`state.track` URI changes) | New title, artist, album, duration, elapsed time 0; the cover follows when fetched |
| Play / pause / resume | Rate 1 or 0, playback state Playing or Paused, elapsed time at that moment |
| Seek, or the position drifting more than 1.5 s | Elapsed time; macOS keeps the clock running from there |
| Position ticks while playing | Nothing: macOS runs its own clock from the elapsed time and rate |
| Queue ends, stop, sign-out | `clear()`: the entry goes and the state becomes Stopped |
| Errors | Nothing of their own; the state that follows covers it |

## Checking by hand (the owner, not agents)

```text
cargo run -p markify-macos --example now_playing_demo
```

The demo shows a made-up song, "Markify Now Playing check", with a generated cover in Control Center for 10 seconds. It prints any media key pressed meanwhile, then clears the entry. No audio plays. One thing is unverified: macOS may show the entry only for apps that have played audio recently. If nothing appears, the real check is the app itself (`script/app`), playing a song.

The unit tests (`cargo test -p markify-macos`) build the real MediaPlayer dictionary and an `MPMediaItemArtwork` from PNG bytes. They never hand them to the system, so they are safe for agents.
