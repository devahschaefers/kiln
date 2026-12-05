//! macOS Now Playing: what plays shows in Control Center and on the lock
//! screen, and the media keys (and AirPods, and Control Center's buttons)
//! drive Markify.
//!
//! Only a live run registers. Fixture and screenshot runs never do: an
//! agent's run must not take the owner's media keys or show in their Control
//! Center (AGENTS.md).

#[cfg(not(target_os = "macos"))]
use markify_core::player::PlayerState;

/// What the system asks the player to do
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Remote {
    Play,
    Pause,
    Toggle,
    Next,
    Previous,
    /// Seek to this position, in ms
    Seek(u32),
}

/// When to push a new snapshot to the system: the song or play/pause changed,
/// or the position jumped (a seek) away from where the system's own clock
/// would have it
#[derive(Default)]
pub struct Throttle {
    last: Option<(String, bool, u32, std::time::Instant)>,
}

impl Throttle {
    pub fn due(&mut self, uri: &str, playing: bool, position_ms: u32) -> bool {
        let now = std::time::Instant::now();
        let due = match &self.last {
            None => true,
            Some((u, p, pos, at)) => {
                let expected = if *p { *pos as u128 + now.duration_since(*at).as_millis() } else { *pos as u128 };
                u != uri || *p != playing || (expected as i128 - position_ms as i128).abs() > 1500
            }
        };
        if due {
            self.last = Some((uri.to_string(), playing, position_ms, now));
        }
        due
    }

    pub fn reset(&mut self) {
        self.last = None;
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use super::{Remote, Throttle};
    use block2::RcBlock;
    use markify_core::player::PlayerState;
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2_foundation::{NSDictionary, NSNumber, NSString};
    use objc2_media_player::*;
    use std::ptr::NonNull;

    pub struct NowPlaying {
        throttle: Throttle,
        /// The handler tokens, to unregister on drop
        targets: Vec<(Retained<MPRemoteCommand>, Retained<AnyObject>)>,
    }

    impl NowPlaying {
        /// Register for the media keys; `send` gets each request (on the main thread)
        pub fn new(send: impl Fn(Remote) + Clone + 'static) -> NowPlaying {
            let mut targets = Vec::new();
            unsafe {
                let center = MPRemoteCommandCenter::sharedCommandCenter();
                let simple: [(Retained<MPRemoteCommand>, Remote); 5] = [
                    (center.playCommand(), Remote::Play),
                    (center.pauseCommand(), Remote::Pause),
                    (center.togglePlayPauseCommand(), Remote::Toggle),
                    (center.nextTrackCommand(), Remote::Next),
                    (center.previousTrackCommand(), Remote::Previous),
                ];
                for (command, remote) in simple {
                    let send = send.clone();
                    let block = RcBlock::new(move |_: NonNull<MPRemoteCommandEvent>| {
                        send(remote);
                        MPRemoteCommandHandlerStatus::Success
                    });
                    command.setEnabled(true);
                    let token = command.addTargetWithHandler(&block);
                    targets.push((command, token));
                }
                let seek: Retained<MPRemoteCommand> = Retained::into_super(center.changePlaybackPositionCommand());
                let send = send.clone();
                let block = RcBlock::new(move |event: NonNull<MPRemoteCommandEvent>| {
                    let event = event.as_ref();
                    match event.downcast_ref::<MPChangePlaybackPositionCommandEvent>() {
                        Some(e) => {
                            send(Remote::Seek((e.positionTime().max(0.) * 1000.) as u32));
                            MPRemoteCommandHandlerStatus::Success
                        }
                        None => MPRemoteCommandHandlerStatus::CommandFailed,
                    }
                });
                seek.setEnabled(true);
                let token = seek.addTargetWithHandler(&block);
                targets.push((seek, token));
            }
            NowPlaying { throttle: Throttle::default(), targets }
        }

        /// Tell the system what plays (cheap to call on every player change)
        pub fn update(&mut self, state: &PlayerState) {
            let Some(track) = &state.track else {
                self.throttle.reset();
                unsafe {
                    let center = MPNowPlayingInfoCenter::defaultCenter();
                    center.setNowPlayingInfo(None);
                    center.setPlaybackState(MPNowPlayingPlaybackState::Stopped);
                }
                return;
            };
            let position = state.position_ms();
            if !self.throttle.due(&track.uri, state.playing, position) {
                return;
            }
            unsafe {
                let title = NSString::from_str(&track.name);
                let artist = NSString::from_str(&track.artist_names());
                let album = NSString::from_str(&track.album.name);
                let duration = NSNumber::new_f64(track.duration_ms as f64 / 1000.);
                let elapsed = NSNumber::new_f64(position as f64 / 1000.);
                let rate = NSNumber::new_f64(if state.playing { 1. } else { 0. });
                let keys: [&NSString; 6] = [
                    MPMediaItemPropertyTitle,
                    MPMediaItemPropertyArtist,
                    MPMediaItemPropertyAlbumTitle,
                    MPMediaItemPropertyPlaybackDuration,
                    MPNowPlayingInfoPropertyElapsedPlaybackTime,
                    MPNowPlayingInfoPropertyPlaybackRate,
                ];
                let values: [&AnyObject; 6] =
                    [title.as_ref(), artist.as_ref(), album.as_ref(), duration.as_ref(), elapsed.as_ref(), rate.as_ref()];
                let info = NSDictionary::from_slices(&keys, &values);
                let center = MPNowPlayingInfoCenter::defaultCenter();
                center.setNowPlayingInfo(Some(&info));
                center.setPlaybackState(if state.playing {
                    MPNowPlayingPlaybackState::Playing
                } else {
                    MPNowPlayingPlaybackState::Paused
                });
            }
        }
    }

    impl Drop for NowPlaying {
        fn drop(&mut self) {
            unsafe {
                for (command, token) in &self.targets {
                    command.removeTarget(Some(token));
                }
                MPNowPlayingInfoCenter::defaultCenter().setNowPlayingInfo(None);
            }
        }
    }
}

#[cfg(target_os = "macos")]
pub use mac::NowPlaying;

/// Elsewhere: nothing to tell
#[cfg(not(target_os = "macos"))]
pub struct NowPlaying;

#[cfg(not(target_os = "macos"))]
impl NowPlaying {
    pub fn new(_: impl Fn(Remote) + Clone + 'static) -> NowPlaying {
        NowPlaying
    }
    pub fn update(&mut self, _: &PlayerState) {}
}

#[cfg(test)]
mod tests {
    use super::Throttle;

    #[::core::prelude::v1::test]
    fn throttle() {
        let mut t = Throttle::default();
        assert!(t.due("a", true, 0));
        // Playing on as expected: nothing to push
        assert!(!t.due("a", true, 300));
        // A seek
        assert!(t.due("a", true, 60_000));
        // Paused
        assert!(t.due("a", false, 60_000));
        assert!(!t.due("a", false, 60_000));
        // Another song
        assert!(t.due("b", false, 0));
    }
}
