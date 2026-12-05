//! Not macOS: the same API, doing nothing

use crate::{RemoteCommand, TrackInfo};
use std::sync::mpsc::{channel, Receiver};

pub struct NowPlaying {
    _not_send: std::marker::PhantomData<*const ()>,
}

impl NowPlaying {
    pub fn new(_on_command: impl Fn(RemoteCommand) + 'static) -> Option<NowPlaying> {
        Some(NowPlaying { _not_send: std::marker::PhantomData })
    }

    pub fn with_channel() -> Option<(NowPlaying, Receiver<RemoteCommand>)> {
        let (_tx, rx) = channel();
        Some((NowPlaying { _not_send: std::marker::PhantomData }, rx))
    }

    pub fn update(&mut self, _info: &TrackInfo, _position_ms: u32, _playing: bool) {}

    pub fn clear(&mut self) {}
}
