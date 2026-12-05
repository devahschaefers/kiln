//! Not macOS: the same API, doing nothing. `new` and `with_channel` always
//! succeed (there's no main-thread rule to check), and the channel stays
//! open, without commands, for as long as the `NowPlaying` lives.

use crate::{RemoteCommand, TrackInfo};
use std::sync::mpsc::{channel, Receiver, Sender};

pub struct NowPlaying {
    /// Keeps a `with_channel` receiver open (it never gets anything)
    _commands: Option<Sender<RemoteCommand>>,
    _not_send: std::marker::PhantomData<*const ()>,
}

impl NowPlaying {
    pub fn new(_on_command: impl Fn(RemoteCommand) + 'static) -> Option<NowPlaying> {
        Some(NowPlaying { _commands: None, _not_send: std::marker::PhantomData })
    }

    pub fn with_channel() -> Option<(NowPlaying, Receiver<RemoteCommand>)> {
        let (tx, rx) = channel();
        Some((NowPlaying { _commands: Some(tx), _not_send: std::marker::PhantomData }, rx))
    }

    pub fn update(&mut self, _info: &TrackInfo, _position_ms: u32, _playing: bool) {}

    pub fn clear(&mut self) {}
}
