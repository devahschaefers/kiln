//! MediaPlayer through objc2. Every call here runs on the main thread (see
//! the table in the crate docs).

use crate::{entries, Artwork, Key, RemoteCommand, Throttle, TrackInfo, Value};
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject};
use objc2::{AllocAnyThread, MainThreadMarker, Message};
use objc2_app_kit::NSImage;
use objc2_core_foundation::CGSize;
use objc2_foundation::{NSData, NSDictionary, NSNumber, NSString};
use objc2_media_player::*;
use std::ptr::NonNull;
use std::sync::mpsc::{channel, Receiver};

/// Registered with macOS while it lives: shows what plays and takes the
/// media keys. Main thread only (it's neither `Send` nor `Sync`).
pub struct NowPlaying {
    _main: MainThreadMarker,
    throttle: Throttle,
    /// The handler tokens, to unregister on drop
    targets: Vec<(Retained<MPRemoteCommand>, Retained<AnyObject>)>,
    /// The last cover handed to macOS, kept so an unchanged cover isn't
    /// decoded again
    artwork: Option<(Artwork, Retained<MPMediaItemArtwork>)>,
}

impl NowPlaying {
    /// Take the media keys. `on_command` runs on the main thread for each
    /// request. `None` when called off the main thread.
    pub fn new(on_command: impl Fn(RemoteCommand) + 'static) -> Option<NowPlaying> {
        let main = MainThreadMarker::new()?;
        let on_command = std::rc::Rc::new(on_command);
        let mut targets = Vec::new();
        unsafe {
            let center = MPRemoteCommandCenter::sharedCommandCenter();
            let simple: [(Retained<MPRemoteCommand>, RemoteCommand); 5] = [
                (center.playCommand(), RemoteCommand::Play),
                (center.pauseCommand(), RemoteCommand::Pause),
                (center.togglePlayPauseCommand(), RemoteCommand::Toggle),
                (center.nextTrackCommand(), RemoteCommand::Next),
                (center.previousTrackCommand(), RemoteCommand::Previous),
            ];
            for (command, remote) in simple {
                let send = on_command.clone();
                let block = RcBlock::new(move |_: NonNull<MPRemoteCommandEvent>| {
                    send(remote);
                    MPRemoteCommandHandlerStatus::Success
                });
                command.setEnabled(true);
                let token = command.addTargetWithHandler(&block);
                targets.push((command, token));
            }
            let seek: Retained<MPRemoteCommand> = Retained::into_super(center.changePlaybackPositionCommand());
            let send = on_command.clone();
            let block = RcBlock::new(move |event: NonNull<MPRemoteCommandEvent>| {
                match event.as_ref().downcast_ref::<MPChangePlaybackPositionCommandEvent>() {
                    Some(e) => {
                        send(RemoteCommand::Seek((e.positionTime().max(0.) * 1000.) as u32));
                        MPRemoteCommandHandlerStatus::Success
                    }
                    None => MPRemoteCommandHandlerStatus::CommandFailed,
                }
            });
            seek.setEnabled(true);
            let token = seek.addTargetWithHandler(&block);
            targets.push((seek, token));
        }
        Some(NowPlaying { _main: main, throttle: Throttle::default(), targets, artwork: None })
    }

    /// Like [`new`](Self::new), with the commands on a channel (read it on
    /// any thread). `None` off the main thread.
    pub fn with_channel() -> Option<(NowPlaying, Receiver<RemoteCommand>)> {
        let (tx, rx) = channel();
        let np = NowPlaying::new(move |c| {
            let _ = tx.send(c);
        })?;
        Some((np, rx))
    }

    /// Show this song at this position. Cheap to call on every player
    /// change: it only talks to macOS when something changed (see
    /// [`Throttle`]).
    pub fn update(&mut self, info: &TrackInfo, position_ms: u32, playing: bool) {
        if !self.throttle.due(info, position_ms, playing) {
            return;
        }
        let artwork = match &info.artwork {
            None => None,
            Some(a) => match &self.artwork {
                Some((had, made)) if had.same(a) => Some(made.clone()),
                _ => {
                    let made = media_artwork(a);
                    self.artwork = made.clone().map(|m| (a.clone(), m));
                    made
                }
            },
        };
        let dict = info_dictionary(info, position_ms, playing, artwork.as_deref());
        unsafe {
            let center = MPNowPlayingInfoCenter::defaultCenter();
            center.setNowPlayingInfo(Some(&dict));
            center.setPlaybackState(if playing {
                MPNowPlayingPlaybackState::Playing
            } else {
                MPNowPlayingPlaybackState::Paused
            });
        }
    }

    /// Nothing plays: Control Center drops Markify's entry
    pub fn clear(&mut self) {
        self.throttle.reset();
        self.artwork = None;
        unsafe {
            let center = MPNowPlayingInfoCenter::defaultCenter();
            center.setNowPlayingInfo(None);
            center.setPlaybackState(MPNowPlayingPlaybackState::Stopped);
        }
    }
}

impl Drop for NowPlaying {
    fn drop(&mut self) {
        unsafe {
            for (command, token) in &self.targets {
                command.removeTarget(Some(token));
                // Leave the system's buttons off, as before Markify took them
                command.setEnabled(false);
            }
        }
        self.clear();
    }
}

/// A cover for MediaPlayer; `None` when AppKit can't read the bytes
fn media_artwork(art: &Artwork) -> Option<Retained<MPMediaItemArtwork>> {
    let data = NSData::with_bytes(art.bytes());
    let image = NSImage::initWithData(NSImage::alloc(), &data)?;
    let size: CGSize = image.size();
    if size.width <= 0. || size.height <= 0. {
        return None;
    }
    // macOS asks for the cover at the size it draws; one image serves all.
    // MediaPlayer may call this block on one of its own background queues,
    // not the main thread. That's safe here: the block only hands back a
    // pointer to an NSImage it owns (the block's strong reference keeps it
    // alive for as long as MediaPlayer keeps the block), it changes nothing,
    // and the image is never mutated after it's made from immutable data;
    // reading a finished NSImage from another thread is fine. The pointer
    // goes back without a retain: the block returns +0, as its signature
    // (a plain `NSImage *` return under ARC conventions) expects.
    let handler = RcBlock::new(move |_: CGSize| -> NonNull<NSImage> { NonNull::from(&*image) });
    Some(unsafe { MPMediaItemArtwork::initWithBoundsSize_requestHandler(MPMediaItemArtwork::alloc(), size, &handler) })
}

fn key(k: Key) -> &'static NSString {
    unsafe {
        match k {
            Key::Title => MPMediaItemPropertyTitle,
            Key::Artist => MPMediaItemPropertyArtist,
            Key::AlbumTitle => MPMediaItemPropertyAlbumTitle,
            Key::PlaybackDuration => MPMediaItemPropertyPlaybackDuration,
            Key::ElapsedPlaybackTime => MPNowPlayingInfoPropertyElapsedPlaybackTime,
            Key::PlaybackRate => MPNowPlayingInfoPropertyPlaybackRate,
            Key::DefaultPlaybackRate => MPNowPlayingInfoPropertyDefaultPlaybackRate,
            Key::MediaType => MPNowPlayingInfoPropertyMediaType,
            Key::Artwork => MPMediaItemPropertyArtwork,
        }
    }
}

/// The dictionary [`NowPlaying::update`] hands to macOS, from [`entries`].
/// Artwork goes in only when `artwork` is given (its bytes are turned into
/// an `MPMediaItemArtwork` once per cover by `NowPlaying`). Builds objects
/// only; it doesn't touch the info center, so tests can call it.
pub fn info_dictionary(
    info: &TrackInfo,
    position_ms: u32,
    playing: bool,
    artwork: Option<&MPMediaItemArtwork>,
) -> Retained<NSDictionary<NSString, AnyObject>> {
    let mut keys: Vec<&NSString> = Vec::new();
    let mut values: Vec<Retained<NSObject>> = Vec::new();
    for (k, v) in entries(info, position_ms, playing) {
        let value: Retained<NSObject> = match v {
            Value::Text(s) => Retained::into_super(NSString::from_str(s)),
            Value::Number(n) => Retained::into_super(Retained::into_super(NSNumber::new_f64(n))),
            Value::MediaType(t) => Retained::into_super(Retained::into_super(NSNumber::new_usize(t))),
            Value::Artwork(_) => match artwork {
                Some(a) => Retained::into_super(a.retain()),
                None => continue,
            },
        };
        keys.push(key(k));
        values.push(value);
    }
    let values: Vec<&AnyObject> = values.iter().map(|v| v.as_ref()).collect();
    NSDictionary::from_slices(&keys, &values)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info() -> TrackInfo {
        TrackInfo {
            id: "spotify:track:x".into(),
            title: "A Song".into(),
            artist: "Someone".into(),
            album: "An Album".into(),
            duration_ms: 200_000,
            artwork: None,
        }
    }

    fn get(d: &NSDictionary<NSString, AnyObject>, k: &NSString) -> Option<Retained<AnyObject>> {
        d.objectForKey(k)
    }

    #[test]
    fn dictionary_has_mediaplayers_keys() {
        let d = info_dictionary(&info(), 30_000, true, None);
        assert_eq!(d.count(), 8);
        let title = get(&d, key(Key::Title)).unwrap();
        assert_eq!(title.downcast_ref::<NSString>().unwrap().to_string(), "A Song");
        let elapsed = get(&d, key(Key::ElapsedPlaybackTime)).unwrap();
        assert_eq!(elapsed.downcast_ref::<NSNumber>().unwrap().as_f64(), 30.);
        let rate = get(&d, key(Key::PlaybackRate)).unwrap();
        assert_eq!(rate.downcast_ref::<NSNumber>().unwrap().as_f64(), 1.);
        assert!(get(&d, key(Key::Artwork)).is_none());
    }

    #[test]
    fn artwork_from_cover_bytes() {
        let img = image::RgbaImage::from_pixel(64, 64, image::Rgba([30, 180, 120, 255]));
        let art = Artwork::from_rgba(&img).unwrap();
        let made = media_artwork(&art).expect("AppKit reads the PNG");
        let size = unsafe { made.bounds() };
        assert_eq!((size.size.width, size.size.height), (64., 64.));
        let mut i = info();
        i.artwork = Some(art);
        let d = info_dictionary(&i, 0, false, Some(&made));
        assert_eq!(d.count(), 9);
        assert!(get(&d, key(Key::Artwork)).unwrap().downcast_ref::<MPMediaItemArtwork>().is_some());
        assert!(media_artwork(&Artwork::from_encoded(vec![0u8; 16])).is_none(), "garbage isn't a cover");
    }
}
