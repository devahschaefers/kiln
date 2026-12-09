# Connect fixes (branch `connect-fixes`)

The tester found real bugs in the Spotify Connect controller after the owner started using it daily (probes in `~/.local/share/markify-tester/connect-2026-12-05/`). This branch fixes each one at its root. Every fix has a regression test on the fake Spotify (`connect/fake.rs`), most of them built from the tester's probes. Nothing here talks to Spotify.

The tester failed the first round (f0801b4; evidence in `~/.local/share/markify-tester/connect-fixes/`) and the second (43454c4; `~/.local/share/markify-tester/connect-fixes-2/`). [Round two](#round-two) and [round three](#round-three) fix those findings. Round three also simplifies: the owner's log showed Soloist's real ready line, so Markify's own device is now just the cluster device with Soloist's id. Where a later round changed an earlier fix, the text below describes the branch as it is now.

## What changed for the owner

- **Markify finds its own Soloist in the cluster, and only its own.** Soloist's ready line gives its id (a UUID), and Soloist registers in the cluster under that id (see [How Soloist's id is found](#how-soloists-id-is-found)). The name "Markify" never counts: the owner's other Mac has it too. If this Mac's speaker isn't in the cluster, a play here fails with "Can't find this Mac's speaker in Spotify Connect, so nothing played" and nothing goes to the other Mac.
- **A podcast or an unresolved song counts as playing.** Space, the bar's play button and ⌘K Play resume what's loaded, and "Add to queue" queues behind it. Before, both replaced it. Episodes show their title and show name from the cluster. Before Spotify Connect's first answer, the player makes that choice once it knows what's loaded.
- **Play never goes to Soloist on a guess.** While Markify has no current cluster (still connecting, or the dealer is down), a play waits up to 3 s for one. If none comes, it shows "Not connected to Spotify Connect, so nothing played" in the usual toast.
- **Back-to-back queue edits remove the songs you picked.** Edits are tracked by identity, sent one round trip at a time, and rebuilt on whatever Spotify has now. An edit that can't go out (offline, or the song or album changed first) is dropped with "Couldn't change the queue". It is never sent later.
- **Offline shows.** When the push channel drops, can't be opened at launch, or (a Wi-Fi drop it hasn't noticed) Spotify Connect doesn't answer the check before a play or queue edit, the bar shows the app's usual "You're offline" line (wifi-off icon) where "Playing on …" goes. The clock stops, the play button shows play, and no device is lit. Going offline isn't an error, so no toast.
- **Media keys** act only when Markify's own device is active *and* has played this session. AirPods connecting at launch can't resume a Soloist that was left paused.
- **The volume slider** is inert (dimmed) while another device plays and shows that device's volume. Soloist's own volume starts at the owner's last one, not 70%.
- **The CLI and the app have separate controller ids**, kept per install, so `markify-cli connect watch` quitting no longer unregisters the app.

## Fixes and their tests

| # | Fix | Test(s) |
|---|---|---|
| H1 | `connect/own.rs`: Markify's own device is the cluster device with Soloist's id, ignoring case (round three). The name never counts. | `own::tests::*` (4), `regressions::soloists_uuid_is_its_cluster_id`, `regressions::the_owners_other_mac_is_never_taken_for_this_one`, `speaker::tests::a_learned_id_from_an_earlier_build_is_removed`, `speaker::tests::soloist_saying_it_is_active_reaches_the_player` |
| H1 | `parse_device_id` accepts only Soloist's real ready line, in exactly its shape (round three). | `process::tests::finds_the_device_id_in_the_ready_line`, `process::tests::any_other_shape_is_never_soloists` (every line from the three rounds), `runs_with_the_key_on_stdin_and_stops_cleanly` (the fake Soloist prints another device's id and a second ready line) |
| H2 | `PlayerState.item` (`Item { uri, kind: Track/Episode/Other }`) is set whenever something is active, whether or not the lookup has finished. `PlayerState::loaded()` is what the app's play and queue decisions use: `place_tracks`, space, the bar's and Now Playing's play buttons, ⌘K Play, media-key Play, and a drop into the queue. Episodes are drawn from the cluster's `title` and `album_title`. | `regressions::an_episode_on_the_phone_is_loaded_and_shown_from_the_cluster`, `regressions::the_lookup_gap_still_shows_what_is_loaded_and_where` |
| H3 | A play (PlayContext, Play, PlayQueued with nothing active) passes a gate. It needs a current cluster: channel up and the controller registered. To start here it also needs Markify's own device in that cluster. It waits up to 3 s for a fresh cluster and 5 s for the device to register, then fails visibly. It never sends to an id that isn't in the cluster. The old blocking 5 s wait on the worker is gone. | `regressions::a_play_with_no_cluster_waits_then_fails_visibly`, `regressions::a_waiting_play_goes_where_playback_is_once_known`, `regressions::a_stale_cluster_is_marked_and_a_play_does_not_take_over` |
| H4 | Queue edits become `queue::KeyedEdit`s, keyed by uid or by URI + occurrence for uid-less new entries, and are applied to the latest optimistic queue: Spotify's "next" plus the edits still on their way. One set_queue is in flight at a time. The next goes out once Spotify's revision moves, built from what Spotify then has, so devices that check the revision and devices that ignore it (librespot) both end up right. An edit Spotify answered without, such as a song queued from the phone meanwhile, is rebuilt and sent again, up to 3 times. | `regressions::back_to_back_removals_remove_the_songs_shown` (revision honoured and ignored, 400 ms lag), `regressions::an_outside_change_between_two_edits_survives_both`, `queue_edits_go_through_set_queue_and_undo` |
| M5 | `link::install_observer_id(dir, Role::App / Role::Cli)`: a random `hobs_` id per install and program, kept in the app's data folder (`connect-controller-id`, `connect-controller-id-cli`). The fixed id remains only for fixtures and tests. | `link::tests::the_app_and_the_cli_each_keep_their_own_id`, `regressions::the_cli_quitting_leaves_the_apps_controller` |
| M6 | `Snapshot.offline_since` and `PlayerState.offline`. While offline, the position freezes at the moment the channel dropped. The bar shows the offline line. | `regressions::offline_marks_the_state_and_stops_the_clock` |
| M7 | `PlayerState.here`: Markify's own device is active and has run since it became active (the owner played there, or it was seen playing). `media_keys_reach` needs `ours && here`. | `regressions::a_paused_markify_from_before_is_not_here_until_it_plays` |
| M8 | The two flaky tests waited on the optimistic guess and then read the fake. Now they wait on the fake's commands and state (`Rig::settle`, `Rig::wait_next`). | 20 runs of each Connect test under load (below) |
| Low | Quit: the worker starts the DELETE on its own thread first (`Connect::begin_shutdown`), stops Soloist while the DELETE is on its way, then joins it. The app's 2 s bound covers both. | `regressions::quitting_sends_the_delete_first_and_waits_for_it` |
| Low | Soloist starts at the saved volume (`volume` in the app's data folder, written at quit; 0.7 the first time). | none (app-side file helpers) |
| Low | Removed `engine::backend` and the `NoEngine` stand-in only it used. | — |
| Low | `playing_on` lost `liked_row`'s doc comment, which went back to `liked_row`. Fixed the stale `Synced.player` doc. The drift frame reads `self.now` in place instead of cloning it. | — |
| Low | Liked Songs as `spotify:user:<username>:collection`: already fixed on main (0156e2d, `liked_songs_play_as_the_accounts_collection`), which this branch is rebased on. Resuming Liked Songs on Markify from the account's last song (`start_here`) now goes through the same `Connect::liked_context`. | main's test |
| Low | `seek_to` sends `position = value`. | `command::tests::the_small_commands` |
| Low | Volume while another device plays: the slider and mute are inert and dimmed, showing that device's volume. `Command::Volume` changes nothing then. | `regressions::the_volume_while_another_device_plays_is_left_alone` |

### Why the slider is disabled instead of controlling the other device

librespot only shows the receiving side: `SetVolumeCommand` (protobuf) arrives on `hm://connect-state/v1/connect/volume` (`spirc.rs:184-186`, `:472-478`). It doesn't show what a controller sends, which isn't a player command. The web player is reported to use `PUT /connect-state/v1/connect/volume/from/{from}/to/{to}` with `{"volume": 0..65535}`, but nothing here confirms it. So the slider is disabled until a live check settles it.

## How Soloist's id is found

The owner's Mac (2026-12-06, two launches, the same shape) logged this from Soloist (in Kiln's copy the device id, here and below, is a made-up UUID in place of the real one):

```text
2026-12-06 00:28:24.524: ready, device_name=Markify device_id=0f1e2d3c-4b5a-4968-8776-a5b4c3d2e1f0
```

`play` commands sent to that UUID were accepted and played there, so Soloist registers in the cluster under the UUID itself.

- **The parser** (`soloist::process::parse_device_id`) accepts exactly that shape and nothing else. The line is anchored. The timestamp comes first, `ready,` is the first word after it, and `device_id=` is the last key, holding letters, digits and `-`. Every other line is refused, including other devices' ids, negated forms, prefixed keys, JSON, and other plausible shapes of Soloist's own line. A line that looks like a ready line but has another shape is logged at warn, as `[soloist] a ready line in a shape Markify doesn't know; its id isn't taken: …`, so the shape can be added. Until then Markify can't find its own device, and a play here fails with the message above.
- **Markify's own device** (`connect::own::resolve`) is the visible cluster device whose id equals Soloist's id, ignoring case. Nothing is guessed or learned: no name match, no SHA-1, no learned id. The `soloist/connect-device` file that earlier builds of this branch kept is removed at launch.
- If Soloist's device isn't in the cluster yet (it registers a moment after launch), a play waits up to 5 s for it, then fails visibly.

## Live check (for the owner)

Run the installed app from Finder. Its log is `~/Library/Logs/Markify/markify.log` (capital M), written only when the app is launched from Finder. At every launch the previous log is renamed to `markify.previous.log` (and the one before that is lost), so **copy the log before relaunching** whenever a step relaunches. Search it for `[connect]` and `[soloist]`.

**Before any step: quit Markify on the other Mac**, so only one device is called "Markify". (Step 11 checks the two together, and the other Mac must run this branch for it.)

1. **Soloist's id (merge gate).** Launch Markify. The log must say `[soloist] its own id (ready line): 0f1e2d3c-…` (Soloist's UUID). If it doesn't, stop: don't merge. Copy any `[soloist] a ready line in a shape Markify doesn't know …` line into ISSUES.md, because Soloist has changed the shape and the parser needs it. Then check that step 2's `(Soloist's own id)` line shows this same UUID. If it shows another id, stop: don't merge. Also look for `[soloist] its events name device …, not the id in its ready line`: that's harmless (the id isn't taken), but note the ids in ISSUES.md.
2. **Found in the cluster.** The log says `[connect] Markify's device in the cluster: 0f1e2d3c-… (Soloist's own id)`. If it says `Markify's device isn't in the cluster yet` for more than a few seconds after launch, note it in ISSUES.md. You can also run `markify-cli connect watch --seconds 10` (it has its own controller id, so it can run beside the app) and read the device list.
3. **The picker.** Open Markify's device picker: "Markify (this Mac)" is the UUID's device. No other device is marked "(this Mac)".
4. **Play with nothing active.** Pause everywhere and let the phone go idle. Wait until Markify's bar shows no "Playing on …" line. Then press space in Markify on a song. It should play on Markify within about a second, not after 5 s.
5. **Soloist at launch.** Quit Markify while Soloist is paused, then relaunch. Connect AirPods (or press Play on them). Nothing should start and no message should show. Press space in Markify: the song plays and the bar shows no "Playing on …" line. Then pause and play from the AirPods. They should now control it.
6. **A podcast on the phone.** Play an episode on the phone. Markify's bar should show the episode title and show name with "Playing on <phone>". Use "Add to queue" on a song in Markify: the toast says `Added to queue: “<song>”` and the episode keeps playing. Afterwards, remove the added song from the queue (on the phone or in Markify).
7. **Offline.** While the phone plays, turn Wi-Fi **fully off** (the Wi-Fi switch in the menu bar, with no Ethernet either). Staying on a network that has no internet behaves differently and isn't this step. Leave it off for at least a minute. Idle, Markify sends nothing, so the bar may keep showing the phone until you act (or until Spotify's push channel notices on its own ping). Wait 30 s, then press ⌥↩ (Play next) on a song. Markify asks Spotify Connect first: within about 5 s the bar shows "You're offline", the clock stops, the play button shows play, and no device is lit. There's no "Playing next" toast; the only toast says `Couldn't change the queue: not connected to Spotify Connect`. Press space: after about 3 s the toast says exactly `Not connected to Spotify Connect, so nothing played`. Turn Wi-Fi back on **more than 3 s after ⌥↩** (sooner, the edit would still be waiting and would go through). Within a minute the bar should catch up (the push channel reconnects, or Markify's next check answers), and the song from ⌥↩ should *not* appear in the queue.
8. **Two quick removals.** Queue four songs and remove two of them quickly, one after the other. Both should go, and nothing else. In the log, `set_queue` should appear twice, the second after the first's answer. Afterwards, remove the two test songs that are still queued.
9. **CLI.** While the app runs, run `markify-cli connect watch --seconds 10`. When it ends, Markify should still follow the phone (pause on the phone and the bar follows).
10. **Volume.** While the phone plays, the slider should be dimmed and show the phone's volume. Set a volume on Markify, quit, relaunch: Soloist should come back at that volume.
11. **The other Mac** (it must run this branch). Start Markify on the other Mac too, and play there from its own window. On this Mac, the picker shows it as "Markify" without "(this Mac)", and the log names this Mac's device by its UUID. While the other Mac plays, it's the active device, like the phone would be: space here pauses it, as designed. Then let it go idle (pause, wait until this Mac's bar shows no "Playing on …"). Press space here: it plays here, never on the other Mac. Quit this Markify: the other Mac's state doesn't change.
12. **Idle.** Pause the phone, leave Markify open and untouched for 10 minutes, and watch the phone's Connect picker the whole time: nothing should appear, flicker or reorder because of Markify (its controller is hidden). Then read the log for those 10 minutes: there should be no `[connect] checking that Spotify Connect is there` and no `registering the controller` lines, unless a `dealer connected` line comes just before (the push channel reconnected by itself, which is Spotify's doing).

### Also fixed

- **Two flaky Soloist process tests** (`an_expired_build_stops_and_says_so`, `the_key_never_reaches_an_error_message`) failed about 1 run in 15 here. A test that wrote its fake `soloist` while another test thread forked hit ETXTBSY on exec. On top of that, `provision_key`'s spawn error carried the temp path (`…-expired-…`), and the supervisor took any error *containing* "expired" for an expired build. Spawns now retry ETXTBSY (a real Soloist being replaced would hit it too). Only Soloist's own expired exit counts. Test: `process::tests::only_soloist_itself_says_a_build_expired`.
- **Fixtures for the new states**: `MARKIFY_REMOTE_FIXTURE=offline` and `=episode` (`elsewhere.rs`), and `FakeSpotify::set_unreachable`.

## Round two

The tester failed f0801b4. The branch was rebased onto main at 3072ece (album artists), and each finding is fixed below with a test ported from the tester's probes (`probe2.rs`, `probe3.rs`). The regression tests are in `connect/player/regressions.rs` unless named otherwise.

| # | Finding | Fix | Test(s) |
|---|---|---|---|
| H1 | The owner's other Mac (also "Markify") was taken as this Mac's speaker when this Mac's Soloist wasn't in the cluster. | The name never counts (`own::resolve` takes no name). Round three narrowed it to the exact id. Otherwise a play waits up to 5 s for this Mac's speaker to register, then says "Can't find this Mac's speaker in Spotify Connect, so nothing played". A Soloist problem (expired, signed out) is said at once. | `the_owners_other_mac_is_never_taken_for_this_one` (probe `h1_other_mac_alone_is_not_ours`: nothing active, the other Mac playing with Stop, expired), `own::tests::the_name_alone_is_never_ours` |
| H2 | The learned id could move to the other Mac and was saved. | Replaced in round three: nothing is learned any more. | Round three's H1 tests |
| H3 | Queue edits made offline were replayed with no age limit, Undo included, onto another album. | Plays and edits wait at most 3 s for a current cluster, then fail with "Couldn't change the queue: not connected to Spotify Connect". Going offline drops every edit not sent yet. An edit not sent yet when the song or context changes is dropped with "Couldn't change the queue". Undo is keyed on context and song: uids repeat across albums, and that was how Undo landed on album B. | `an_offline_undo_never_lands_on_another_album` (probe `p3_offline_undo_replays_onto_another_album`), `offline_queue_edits_are_dropped_not_replayed_later` (probes `p3_offline_add_replays_later`, `h4_edit_made_offline`), `an_edit_waiting_its_turn_is_dropped_when_the_song_changes` (revision checked and ignored) |
| M4 | "Add to queue" before the first cluster, while the phone played, skipped the phone's song and lost the queued one. | `PlayerState.unknown` tells the app it can't know what's loaded. The app then sends `Command::Place`, and the player queues it behind what's loaded, or starts it when nothing is. | `add_to_queue_before_the_first_cluster_queues_behind_the_phone` (probe `p3_add_to_queue_before_the_first_cluster`), app `interact::tests::queueing_before_spotify_connect_answers_leaves_the_choice_to_the_player` |
| M5 | Space, the bar's play and ⌘K Play before the first cluster replaced the phone's song with recent songs. | One `play_pause` for all four. When `unknown`, it sends `Command::Resume { otherwise }`, where `otherwise` is what it would start with nothing loaded. The player resumes the phone (or leaves it playing) if it has something loaded, and starts `otherwise` only if nothing is. Waiting starts replace each other, so hammering sends one. Pause cancels a waiting start. | `space_before_the_first_cluster_resumes_the_phone` (probe `h3_space_before_the_first_cluster`, phone playing and paused, nothing loaded), `hammering_play_before_the_cluster_sends_one` (probe `h3_hammering_while_waiting`), `a_waiting_play_is_cancelled_by_pause_or_resumes_the_phone` (probe `p3_pending_play_then_pause`) |
| M6 | One "Add to queue" could land twice. | An edit sent as `add_to_queue` is never sent again: Spotify takes it whatever the revision. | `one_add_to_queue_lands_once_when_the_queue_changes_elsewhere` (probe `h4_lone_add_and_an_outside_change`, 150 and 400 ms lag) |
| M7 | The log parser took other devices' ids ("not ready", `ready=false`, `sender_device_id`, `active_device_id`). | `device_id` must be a whole word (not part of `sender_device_id`). `ready` must come before it and not be negated. `ready=`/`ready:` must be true. | `process::tests::negated_and_prefixed_ids_are_never_soloists` (the tester's 7 lines from `h1_parse_device_id_lines`, plus more) |
| L8 | Going offline showed "Couldn't play 'Harbour Again'" by itself, hiding "nothing played". | Offline isn't an error: the connection error is hidden while offline. The Connect player's errors are whole lines (`PlayerState.error_as_is`), and the toast shows them as they are. | `going_offline_is_shown_as_offline_not_as_an_error` (probe `m6_space_while_offline`) |
| L9 | Offline from launch never set `offline`. | A failed first open sets `offline_since`. | `offline_from_launch_is_offline` |
| L10 | An unreadable controller-id file, or a directory in its place, made a new id every launch. | A damaged file is replaced. An unreadable one or a directory gets one in-memory id for the run, logged as an error. The file is written atomically, so two launches at once agree. | `link::tests::the_controller_id_survives_file_trouble` (probe `m5_controller_id_file_trouble`: corrupt, CRLF, a directory, no permission, and 20 racing launches) |
| L11 | Offline, the bar still showed pause and the lit device, and the queue panel said "Playing on Pixel 9". | Offline: `playing` false, no device, `unknown` set. | `going_offline_is_shown_as_offline_not_as_an_error`, screenshots below |

The tester's two remaining probes (`h4_four_quick_edits`, `h4_edit_made_offline_trace`) are covered by the first round's queue tests and the H3 tests above.

## Round three

The tester failed 43454c4 (`~/.local/share/markify-tester/connect-fixes-2/`). The owner's log then showed Soloist's real ready line, and plays sent to its UUID played there. So identification was simplified instead of patched: the parser takes exactly that line, and Markify's own device is the cluster device with that id. Main hadn't moved (3072ece), so no rebase was needed. Regression tests are in `connect/player/regressions.rs` unless named otherwise.

| # | Finding | Fix | Commit | Test(s) |
|---|---|---|---|---|
| 1 (H1, M7) | Plausible shapes of Soloist's own line were refused, and other devices' ids still got through in some shapes. | `parse_device_id` accepts exactly `<timestamp>: ready, device_name=<name> device_id=<id>`: anchored, `ready,` first, `device_id=` last. Anything else is refused. A ready-ish line in another shape is logged at warn, and a play here fails with "Can't find this Mac's speaker in Spotify Connect, so nothing played". | 440b5a3 | `process::tests::finds_the_device_id_in_the_ready_line` (the real line), `process::tests::any_other_shape_is_never_soloists` (the tester's 10 adversarial lines, their 8 other shapes of Soloist's own line, every earlier round's lines, and near misses of the real shape) |
| 2 (H2) | The learned id could move to the other Mac. | Learning and the SHA-1 guesses are removed. Own device = the cluster device whose id equals Soloist's, ignoring case. The `soloist/connect-device` file is deleted at launch. Waiting for late registration and the visible failure stay. | 440b5a3 | `regressions::soloists_uuid_is_its_cluster_id` (probe `h1_exact_uuid_plays_promptly`: double-click, space and add to queue all go to the UUID in under 0.5 s; Stop pauses it; registering 1.5 s late; capitals), `regressions::the_owners_other_mac_is_never_taken_for_this_one`, `own::tests::*` (4), `speaker::tests::a_learned_id_from_an_earlier_build_is_removed` |
| 3 (H3W) | Row commands that waited for the cluster were replayed as row numbers onto whatever queue was there after reconnecting. | A waiting row command (remove, play row, move, insert, clear) keeps what its rows pointed at: context, song, and each row's entry (URI and uid). If any of that changed, it's dropped with "Couldn't change the queue". A Toggle that waited means play. | 440b5a3 | `waiting_row_commands_never_land_on_a_moved_queue` (probe `h3_waiting_row_commands_replay_on_a_moved_queue`: remove, play, move, page play; plus the unmoved case, which goes through) |
| 4 | The page, card, artist and mini play buttons still sent Toggle, which became a pause after reconnecting. | All go through `play_pause`, which sends Resume while what's loaded isn't known. The player also turns a waiting Toggle into Resume. | ca8bc76, 440b5a3 | the page-play case in finding 3's test |
| 5 | Undo, keyed on context and uid, came back when the same song played again, and restored an old queue (dropping a song queued from the phone). | An undo step keeps "next" as the edit left it. It applies, and ⌘Z is offered, only while "next" is exactly that. Pressed anyway, it sends nothing and says "Couldn't change the queue". | 440b5a3 | `undo_never_restores_a_queue_that_changed_since` (probe `h3_undo_after_coming_back_to_the_same_song`, and a song queued from the phone right after the edit) |
| 6 | Offline, ⌥↩ / Add to queue showed a success note for 3 s before the error. | The player counts queue edits as settled once Spotify's queue shows them, or once they're dropped (`PlayerState.queue_settled`). The app's queue notes wait for that, and an error told meanwhile replaces them. The local player has no such wait. | 440b5a3, ca8bc76 | `queue_edits_settle_once_spotify_shows_them` (a 400 ms push lag: shown at once, settled on the push; offline: settles with the error) |
| 7 (M6) | An add_to_queue whose answer was lost though it landed still said "didn't take". | While the add may still show, and after it shows, the failure isn't reported. If it never shows, it is. | 440b5a3 | `a_lost_answer_to_an_add_that_landed_is_not_an_error` (probe `m6_add_to_queue_answer_lost`: landed, and didn't land) |
| 8 | `speaker.rs` `changes > seen` failed 1 in 20 under load. | The test waits for the change notice instead of reading the count once. | 440b5a3 | `soloist::speaker::tests::not_paired_after_the_grace_says_so`, in the 20× run below |
| 9 | A Wi-Fi drop could leave the cluster stale while the UI said online: librespot's dealer reconnects by itself and says nothing. | After 30 s with nothing on the push channel, or at once when a command fails, Markify registers again; the answer is the cluster. With no answer, the cluster counts as stale (offline) until a check works (every 5 s) or the dealer reconnects. So plays and edits get the waiting and the errors above. While nothing plays, this costs one request per 30 s. | 5d4e03a | `a_channel_gone_silent_is_found_out` (offline within the check time; Play next fails as offline; back, it shows where the phone is now; nothing sent), `a_failed_command_checks_the_channel_at_once` |
| 10 | Live-check doc fixes. | The log path is `~/Library/Logs/Markify/markify.log`, written only when launched from Finder; copy it before relaunching. Step 1 is the merge gate. Step 7: offline can take 30 s or more to show, and Wi-Fi comes back more than 3 s after ⌥↩. Step 11: with the other Mac active, space here pauses it as designed, and the other Mac must run this branch. Steps 1 to 3 now check the UUID instead of learning. | this report | — |

The push-gap race stays open (see [Open](#open)); the tester rates it unlikely.

## Round four

The tester failed a6759a1 (`~/.local/share/markify-tester/connect-fixes-3/`, `report.md` and `probes/probe5.rs`). The branch was rebased onto main (ee8c109: portrait layout, zoom, the text trims) with no conflicts. Every probe5 case is now a regression test, in `connect/player/regressions.rs` unless named otherwise.

The stale-channel check was redesigned rather than patched. Markify no longer re-registers while idle. As librespot does, it registers when the dealer gives it a connection id, and a new id means it reconnected ("back online"); otherwise it relies on the dealer's ping and reconnect. It asks Spotify Connect only on demand: before a play or a queue edit if nothing has come through for 30 s, and right after a failed command. The play or edit waits for the answer (`Snapshot::checking`). Registrations and checks run on their own thread, and each PUT on a thread of its own that Markify waits for at most 5 s, so nothing waits on the network on the push thread.

| # | Finding | Fix | Commit | Test(s) |
|---|---|---|---|---|
| 1 (high) | Soloist's WebSocket `device_id` outranked the ready line's: one `device_changed` naming the phone made the phone Markify's own (here, media keys, Stop paused it). | Markify's own id is the ready line's alone (or the one given for a Soloist something else runs). An id in Soloist's events that differs is logged at warn and never taken. | 9191cc0 | `soloist::speaker::tests::an_id_in_soloists_events_is_never_taken` (probe `p1_ws_id_outranks_the_ready_line`: `device_changed` and `auth_state` naming the phone) |
| 2 (medium-high) | The check ran on the push thread with no timeout: a 6 s hang froze the bar after the network was back. | Registrations and checks run on `markify-connect-reg`, each PUT on its own thread with a 5 s timeout. A check that gets no answer while pushes came through meanwhile doesn't mark offline. | f0ee2a1 | `a_hanging_check_never_holds_up_the_pushes` (probe `p9_hanging_check`: the phone's new song shows within 500 ms while the check hangs, never offline, the edit then lands; quit during a hang takes under 1.5 s and leaves nothing registered) |
| 3 | Any check error, a 429 included, meant offline, retried every 5 s with no backoff, ignoring Retry-After. | A 4xx or 429 is Spotify answering, not offline; a Retry-After holds checks off until it's over. No answer backs off 5, 10, 20, 40, 60 s. | f0ee2a1 | `no_answer_backs_off_and_a_429_is_an_answer` (probe `p9_offline_retry_cadence_and_429`, timings scaled down: gaps 200, 400, 800, 1600, 1600 ms; a 429 stays online, edits land, one PUT in two edits), `a_refused_check_is_not_offline_and_a_new_connection_registers` (probe `p9_stale_connection_id`: a 404 for a forgotten connection id isn't offline; the new id registers) |
| 4 | A check's PUT in flight at quit landed after the DELETE (10 of 10 with a slow PUT). | Once quitting begins no PUT starts. The DELETE waits up to 1 s for one on its way; one that answers after the DELETE went out is taken off again. | f0ee2a1 | `a_check_on_its_way_at_quit_never_outlives_the_delete` (probe `p9_check_races_the_quit_delete`: a 300 ms PUT 5 times, a 1.5 s PUT twice; nothing left registered, the last request a DELETE) |
| 5 | Undo needed "next" to match uid by uid, so on librespot (which numbers queued uids afresh on every `set_queue`) it died whenever hand-queued songs existed. | Queued entries match on URI and place; context entries keep the uid check. | f0ee2a1 | `undo_works_when_the_player_renumbers_queued_songs` (probe `p5_undo_normal_cases`: remove, play next, add, move × renumbering on and off × songs queued beforehand or not, 16 cases), `undo_never_restores_a_queue_that_changed_since` still passes |
| 6 | With no id from Soloist, a play failed with "Set up playback: … isn't ready". | It says "Can't find this Mac's speaker in Spotify Connect, so nothing played", as when the id isn't in the cluster. ("Set up playback" stays for no speaker at all.) | f0ee2a1 | `no_id_from_soloist_says_this_macs_speaker_isnt_found` (probe `p1_no_id_fails_visibly`) |
| 7 (design) | Idle cost a NEW_DEVICE PUT every 30 s (2,880 a day). | None while idle; see above. | f0ee2a1 | `idle_registers_once_and_sends_nothing_after` (probe `p9_idle_put_rate`: one PUT in 3 s with a 200 ms quiet spell), `a_channel_gone_silent_is_found_out_by_the_next_edit` (replaces `a_channel_gone_silent_is_found_out`: nothing sent over ten quiet spells; the next edit finds it out), `a_new_connection_id_is_back_online` |
| nit | The real ready line with a trailing space or tab was refused; `device_id=-` was taken. | Trailing whitespace is trimmed before anchoring; an id needs a letter or digit. | 9191cc0 | `process::tests::finds_the_device_id_in_the_ready_line`, `process::tests::any_other_shape_is_never_soloists`, `process::tests::the_round_four_table` (probe `p1_parser_adversarial`) |
| — | Two things the redesign needed. A check's answer is newer than a push still on its way, and that push then replaced it (409s at a 400 ms push lag). A toggle waiting only for a check became Resume. | A cluster older than the one held (server timestamp) isn't taken. A toggle stays a toggle unless the bar showed offline or unknown, and a pause takes back a play waiting for a check. | f0ee2a1 | `edits_that_check_first_are_neither_lost_nor_doubled` (probe `p3_identical_refresh_keeps_edits`, lag 0 and 400 ms), `a_toggle_behind_a_waiting_command_or_a_check_pauses` (probe `p4_toggle_behind_a_waiting_command`) |
| — | Held cases from the probes. | — | — | `waiting_commands_on_an_unchanged_queue_go_through` (probe `p3_waiting_row_commands_unchanged_go_through`), `queue_notes_settle_with_spotify_or_with_the_error` (probe `p6_queue_settled_timing`) |

The live check changed: step 1 also checks that step 2's line names the same UUID, step 7 needs Wi-Fi fully off and now finds offline on the first edit, and step 12 (idle) is new.

## Screenshots

Rendered in a private lane (own Xvfb on :137, this worktree's binary, lavapipe, the render home's fonts), then stopped. `MARKIFY_REMOTE_FIXTURE=here | playing | episode | offline`, Home, 1440×900 at 2x. Bars only:

![The bar in four states](2026-12-06-connect-fixes/bars.png)

Top to bottom:

1. Markify plays. Normal volume.
2. The phone plays. "Playing on Pixel 9", the device button lit, and the volume dimmed at the phone's 50%.
3. A podcast episode on the phone. Its title and show come from the cluster; the art is the plain placeholder.
4. Offline. "You're offline" with the wifi-off icon, where "Playing on" goes, and the clock stopped at 1:24 (the moment it went offline).

The clock in 1 to 3 runs on from when the cluster arrived, as on main.

Round two changed the offline state (same lane and fixture, `MARKIFY_REMOTE_FIXTURE=offline`, rendered again at 8226018). The bar shows play, not pause, and no device is lit. There's no toast. The volume slider is Markify's own again, since no other device is known to play:

![The offline bar, round two](2026-12-06-connect-fixes/bar-offline-round2.png)

The queue panel says "Now playing" with no "Playing on Pixel 9":

![Offline with the queue open, round two](2026-12-06-connect-fixes/queue-offline-round2.png)

Round three: ⌥↩ (Play next) on an album while offline (`MARKIFY_OPEN=album:0,toast:0`, `MARKIFY_REMOTE_FIXTURE=offline`). "Playing next" never shows; when the waiting command is dropped after 3 s, only the error does. A render 4 s later has neither, since the error toast faded and nothing followed it:

![Play next offline, round three](2026-12-06-connect-fixes/play-next-offline-round3.png)

## Tests

All on lemonstuff, head of this branch (round four, rebased on ee8c109):

- `MARKIFY_FIXTURE=1 MARKIFY_NO_SYNC=1 cargo test --workspace --no-fail-fast`: all pass. markify-core 185 (the 4 live tests skip without `MARKIFY_LIVE=1`), the app 129 (1 ignored), lyrics 82, and the rest.
- **Every Connect and Soloist test, 15 times.** The core's `connect::` and `soloist::` tests (125) ran 10 times in a row from the test binary, then 5 more beside 8 CPU hogs (load average up to 8): **15 of 15 passed**.
- `cargo clippy --all-targets`: no warnings.

Round three's runs, for reference:

- `MARKIFY_FIXTURE=1 MARKIFY_NO_SYNC=1 cargo test --workspace --no-fail-fast`: all pass. markify-core 171 (4 live tests also pass, skipped without credentials), the app 118 (1 ignored), lyrics 82, and the rest.
- **Every Connect and Soloist test 20 times under load.** The core's `connect::` and `soloist::` tests (111, including the process, speaker and tracker tests) ran 20 times in a row from the test binary while `cargo build -p markify --features screenshots` built beside them (`CARGO_BUILD_JOBS=2`, load average 8 to 10): **20 of 20 passed**, `not_paired_after_the_grace_says_so` included.
- `cargo clippy --workspace --all-targets`: no warnings. The two in new code were fixed.
- `cargo build -p markify --features screenshots` warns `method route is never used`. That's from 721d9aa, not this branch.

## Open

- The volume endpoint for other devices (above).
- With a device that ignores the queue revision (librespot), a song queued from another app in the same ~instant as a Markify edit can still be lost: `set_queue` replaces the whole of "next". Devices that check the revision (Spotify's own) refuse the stale edit, and Markify rebuilds and resends it.
- The same window applies to a song change: an edit is checked against the song and context Markify last heard of. If the phone changes the album in the moment between Spotify answering one edit and Markify sending the next, before the push arrives, only the revision can catch it. A device that ignores the revision would take it.
- A registration PUT that never answers leaves its thread behind (librespot's HTTP client has no timeout). Markify moves on after 5 s; at most one starts per check, and checks back off to one a minute.
- While offline, the only network activity Markify adds is that check, backing off to once a minute until it answers or the push channel reconnects. Idle and online, it adds none.
- If Soloist ever changes its ready line's shape, Markify can't find its own device until the parser learns the new shape: plays here fail visibly, and the line is logged at warn. Live check step 1 is the merge gate for this.
- Queue rows are still sent as row numbers from the UI. The worker turns them into identities against the list it last published, so a click made in the one frame between a publish and the redraw could land on a neighbour. Moving the app to send keys would close that gap. It's a bigger change to the app's queue commands, and the old failure (the guess and the cluster disagreeing for a whole round trip) is gone.
