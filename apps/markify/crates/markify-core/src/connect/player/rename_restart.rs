//! Soloist starting again for another name, and what the owner presses
//! meanwhile.
//!
//! For those few seconds nothing on this Mac can play. The last start or
//! move to this Mac that's pressed is held ([`HeldPress`]) and goes out once
//! Soloist is back, straight to the id it then says it has. It's held only
//! for a restart that [`Command::RenameSpeaker`] asked for: every other
//! restart, and Soloist's first start, are as [`Worker::gate`] and
//! [`Worker::speaker_unready`] have them.

use super::*;

/// How long Soloist has to be back in Spotify Connect: from the rename, and
/// for a press from when it was pressed. Stopping takes it up to 4 s, and
/// starting a second or two. Shorter in tests.
const BACK_WITHIN: Duration = if cfg!(test) { Duration::from_millis(2500) } else { Duration::from_secs(20) };

/// This Mac's speaker is starting again to take `name`
pub(super) struct RenameRestart {
    pub(super) name: SpeakerName,
    since: Instant,
    /// The id it had before: Spotify may list it a while longer
    pub(super) old_id: Option<String>,
    press: Option<HeldPress>,
}

/// The last thing pressed that plays on this Mac
struct HeldPress {
    /// A start, or a transfer to this Mac
    command: Command,
    /// What was playing or paused, and where, when it was pressed
    seen: Option<Session>,
    /// Since when something pressed waits: a later press has no more time
    since: Instant,
}

#[derive(Clone)]
struct Session {
    device_id: String,
    playback: Playback,
    position_ms: u32,
}

impl Session {
    fn active_in(snap: &Snapshot) -> Option<Session> {
        let cluster = snap.cluster.as_ref()?;
        let playback = cluster.active_playback()?.clone();
        Some(Session { device_id: cluster.active_device_id.clone()?, playback, position_ms: snap.position_ms() })
    }

    fn same_song(&self, other: &Session) -> bool {
        self.playback.track.uri == other.playback.track.uri && self.playback.context_uri == other.playback.context_uri
    }

    fn runs(&self) -> bool {
        self.playback.is_running()
    }
}

impl RenameRestart {
    /// The Soloist it replaces has ended, and the next one isn't up
    pub(super) fn nothing_runs(&self, speaker: &SpeakerState) -> bool {
        speaker.starting && !speaker.stopping
    }

    pub(super) fn holds_a_press(&self) -> bool {
        self.press.is_some()
    }

    /// The Soloist with the name is up, not the one it replaces (which has
    /// the name too if that's changed back)
    fn is_up(&self, speaker: &SpeakerState) -> bool {
        speaker.name == self.name && !speaker.starting && !speaker.stopping
    }

    fn is_this_mac(&self, id: &str, speaker: &SpeakerState) -> bool {
        [&self.old_id, &speaker.device_id].into_iter().flatten().any(|own| own.eq_ignore_ascii_case(id))
    }

    /// Something was started or moved, here or elsewhere, since the press.
    /// What the restart itself does to a session on this Mac (it pauses, or
    /// goes) doesn't count.
    fn changed_since_press(&self, now: Option<&Session>, speaker: &SpeakerState) -> bool {
        let Some(press) = &self.press else { return false };
        let here = |s: &Session| self.is_this_mac(&s.device_id, speaker);
        // A Soloist that has just started holds nothing of its own (one that
        // was renamed back in time still runs, with the song it had)
        let had = press.seen.as_ref().map(|s| s.playback.track.uri.as_str());
        let loaded_since = self.is_up(speaker) && speaker.holds.as_ref().is_some_and(|h| h.is_some() && h.as_deref() != had);
        let changed = match (&press.seen, now) {
            (None, None) => false,
            (Some(seen), None) => !here(seen),
            (None, Some(now)) => !here(now) || now.runs(),
            (Some(seen), Some(now)) if here(seen) && here(now) => !seen.same_song(now) || now.runs() && !seen.runs(),
            (Some(seen), Some(now)) => seen.device_id != now.device_id || !seen.same_song(now) || seen.runs() != now.runs(),
        };
        changed || loaded_since
    }
}

impl Worker {
    /// The speaker was told to start again for `name`; `before` is how it was
    pub(super) fn rename_restart_began(&mut self, name: SpeakerName, before: SpeakerState) {
        if before.name == name {
            // Back to the name it has: it starts again only if it was
            // already being stopped
            if let Some(restart) = &mut self.rename_restart {
                restart.name = name;
            }
            return;
        }
        // The name waits for its next start
        if !before.runs() {
            return;
        }
        let earlier = self.rename_restart.take();
        let old_id = before.device_id.or(earlier.as_ref().and_then(|r| r.old_id.clone()));
        self.rename_restart = Some(RenameRestart { name, since: Instant::now(), old_id, press: earlier.and_then(|r| r.press) });
        // What went to the Soloist that's stopping ends with it: nothing of
        // it is tried again on the next one
        self.sent_play = None;
        self.on_its_way_here = None;
        // A start that was still waiting waits for the restart instead,
        // unless a later one waits for the cluster
        let waiting = self.for_speaker.take().or(self.pending.take());
        if let Some(start) = waiting.filter(|_| !self.start_waits_for_cluster()) {
            self.dispatch(start.command, None);
            if let Some(press) = self.rename_restart.as_mut().and_then(|r| r.press.as_mut()) {
                press.since = start.since;
            }
        }
    }

    /// While the speaker starts again for a name: hold `command` if it plays
    /// on this Mac, and give it back if it goes on as usual
    pub(super) fn hold_for_rename(&mut self, command: Command, snap: &Snapshot) -> Option<Command> {
        let restart = self.rename_restart.as_ref()?;
        let speaker = self.speaker.as_ref().map(|s| s.state()).unwrap_or_default();
        let seen = Session::active_in(snap);
        let loaded_here = seen.as_ref().is_some_and(|s| restart.is_this_mac(&s.device_id, &speaker));
        let elsewhere = seen.is_some() && !loaded_here;
        let since = restart.press.as_ref().map_or_else(Instant::now, |press| press.since);
        let holds_a_press = restart.holds_a_press();
        match command {
            Command::Transfer(ref to) => {
                let to_this_mac = restart.is_this_mac(to, &speaker);
                self.take_back_starts();
                if !to_this_mac {
                    return Some(command);
                }
                self.hold_press(HeldPress { command, seen, since });
                None
            }
            Command::Pause => {
                let took_back = self.take_back_starts();
                self.error = None;
                if !loaded_here {
                    // Another device that plays is paused too
                    return (!took_back || seen.is_some_and(|s| s.runs())).then_some(command);
                }
                // There's no Soloist to pause, and the next one plays nothing
                self.guess(|s| s.playing = false);
                None
            }
            _ if is_start(&command) => {
                // (A play for this very Mac waits for it, whatever is active)
                if elsewhere && !matches!(command, Command::PlayHere { .. }) {
                    self.take_back_starts();
                    return Some(command);
                }
                let loses_queued = self.queued_after_row(&command, seen.as_ref());
                let Some(command) = self.without_rows(command, seen.as_ref()) else {
                    self.error = Some(RESTARTING.into());
                    return None;
                };
                self.take_back_starts();
                self.hold_press(HeldPress { command, seen, since });
                if loses_queued {
                    self.error = Some(QUEUED_GONE.into());
                }
                None
            }
            _ if elsewhere => Some(command),
            Command::Next | Command::Previous | Command::Seek(_) | Command::Shuffle(_) | Command::Repeat(_) | Command::Undo => {
                self.error = Some(RESTARTING.into());
                None
            }
            // (With nothing here to queue behind, the songs wait in
            // Markify's own list)
            _ if command.is_queue_edit() && (loaded_here || holds_a_press) => {
                self.queue_refused = true;
                self.error = Some(RESTARTING.into());
                None
            }
            _ => Some(command),
        }
    }

    fn hold_press(&mut self, press: HeldPress) {
        log::info!("[connect] a press waits: this Mac's speaker is starting again under another name");
        self.error = None;
        self.guess = None;
        if let Some(restart) = &mut self.rename_restart {
            restart.press = Some(press);
        }
    }

    pub(super) fn drop_held_press(&mut self) {
        if let Some(restart) = &mut self.rename_restart {
            restart.press = None;
        }
    }

    /// A queue row as the song it shows now: the next Soloist has no queue
    /// to skip along. None if the row is gone.
    fn without_rows(&self, command: Command, seen: Option<&Session>) -> Option<Command> {
        let Command::PlayQueued(row) = command else { return Some(command) };
        let Some(Session { playback, .. }) = seen else {
            let tracks = self.held.get(row..).filter(|t| !t.is_empty())?.to_vec();
            return Some(Command::PlayContext { context_uri: None, tracks, index: 0 });
        };
        let next = self.next_shown(playback);
        let entry = &next[*queue::rows(&next, RESOLVE_NEXT).get(row)?];
        let track = self.known.get(&entry.uri).cloned().or_else(|| self.snapshot().tracks.get(&entry.uri).cloned());
        let track = track.unwrap_or_else(|| view::placeholder(entry, 0));
        Some(match playback.context_uri.clone().filter(|_| entry.provider == Provider::Context) {
            Some(context_uri) => Command::PlayIn { context_uri, track: Box::new(track), liked_at: None },
            None => Command::PlayContext { context_uri: None, tracks: vec![track], index: 0 },
        })
    }

    /// `command` plays a queue row with songs queued by hand after it: they
    /// go with the old Soloist's queue
    fn queued_after_row(&self, command: &Command, seen: Option<&Session>) -> bool {
        let (Command::PlayQueued(row), Some(session)) = (command, seen) else { return false };
        let next = self.next_shown(&session.playback);
        let at = queue::rows(&next, RESOLVE_NEXT).get(*row).copied();
        at.is_some_and(|at| next[at + 1..].iter().any(|entry| entry.provider == Provider::Queue))
    }

    /// Once the speaker is back, the press that was held goes to it. It's
    /// dropped if something else was started meanwhile, and fails if the
    /// speaker doesn't come back in time.
    pub(super) fn watch_rename_restart(&mut self) {
        let (Some(restart), Some(speaker)) = (&self.rename_restart, &self.speaker) else { return };
        let speaker = speaker.state();
        let snap = self.snapshot();
        let now_current = current(&snap);
        if now_current && restart.changed_since_press(Session::active_in(&snap).as_ref(), &speaker) {
            log::info!("[connect] a held press is dropped: something else was started since");
            self.drop_held_press();
        }
        let Some(restart) = &mut self.rename_restart else { return };
        let up = restart.is_up(&speaker);
        let listed = own::resolve(speaker.device_id.as_deref(), snap.cluster.as_ref()).id().map(str::to_string);
        let back = listed.filter(|_| up && now_current && speaker.signed_in && speaker.problem.is_none() && speaker.holds.is_some());
        let problem = speaker.problem.filter(|_| up);
        if back.is_none() && problem.is_none() {
            if restart.press.as_ref().is_some_and(|press| press.since.elapsed() >= BACK_WITHIN) {
                restart.press = None;
                self.error = Some(NOT_BACK.into());
            }
            if restart.press.is_some() || restart.since.elapsed() < BACK_WITHIN {
                return;
            }
        }
        let took = restart.since.elapsed();
        let press = self.rename_restart.take().and_then(|r| r.press);
        match back {
            Some(id) => {
                log::info!("[connect] this Mac's speaker is back under its new name after {} ms", took.as_millis());
                if let Some(press) = press {
                    self.send_held(press, &id, &snap);
                }
            }
            None => {
                log::warn!("[connect] this Mac's speaker isn't back {} ms after its rename: {problem:?}", took.as_millis());
                if press.is_some() {
                    self.error = problem;
                }
            }
        }
    }

    /// To `id`, whatever Spotify still says is active: that may be the
    /// speaker under the id it had before
    fn send_held(&mut self, press: HeldPress, id: &str, snap: &Snapshot) {
        let HeldPress { command, seen, since } = press;
        let cluster = snap.cluster.as_ref();
        match (command, seen) {
            (Command::Transfer(_), _) => {
                self.expect_song_here();
                self.connect.transfer(id);
            }
            (Command::PlayContext { context_uri, tracks, index }, _) => self.play_list(context_uri, tracks, index, Find::Index, None, cluster),
            (Command::PlayIn { context_uri, track, liked_at }, _) => {
                self.play_list(Some(context_uri), vec![*track], 0, Find::Uri { liked_at }, None, cluster)
            }
            (command @ Command::PlayHere { .. }, _) => self.dispatch(command, None),
            // Play and Resume: the session as it was when they were pressed
            (_, Some(session)) => self.load_again(id, &session.playback, session.position_ms),
            (Command::Resume { otherwise: Some(start) }, None) if self.held.is_empty() => {
                self.send_held(HeldPress { command: *start, seen: None, since }, id, snap)
            }
            _ if !self.held.is_empty() => {
                let tracks = std::mem::take(&mut self.held);
                self.play_list(None, tracks, 0, Find::Index, None, cluster)
            }
            _ => self.start_here(cluster, snap),
        }
    }

    /// The bar shows the held press as already starting
    pub(super) fn show_held_press(&self, s: &mut PlayerState) {
        let Some(press) = self.rename_restart.as_ref().and_then(|r| r.press.as_ref()) else { return };
        s.loading = true;
        let started = match &press.command {
            Command::Transfer(_) => return,
            Command::Resume { otherwise: Some(start) } if press.seen.is_none() && self.held.is_empty() => start,
            c => c,
        };
        s.playing = true;
        let (track, context_uri) = match started {
            Command::PlayContext { context_uri, tracks, index } => (tracks.get(*index).cloned(), context_uri.clone()),
            Command::PlayHere { tracks, .. } => (tracks.first().cloned(), None),
            Command::PlayIn { context_uri, track, .. } => (Some((**track).clone()), Some(context_uri.clone())),
            // What was paused shows already
            _ if press.seen.is_some() => return,
            _ => (self.held.first().cloned().or(s.last.clone()), None),
        };
        let Some(track) = track else { return };
        s.item = Some(crate::player::Item::of(&track.uri));
        s.track = Some(track);
        s.context_uri = context_uri;
        *s = std::mem::take(s).with_position(0, Instant::now());
    }
}

/// For what only a loaded Soloist can do
pub(crate) const RESTARTING: &str = "This Mac’s speaker is restarting, so nothing changed";
pub(super) const QUEUED_GONE: &str = "This Mac’s speaker is restarting, so the songs queued after this one are gone";
pub(super) const NOT_BACK: &str = "This Mac’s speaker hasn’t come back since it was renamed, so nothing played";
