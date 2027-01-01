//! Plays one music file into an output. The next song is another player.

use crate::audio_file::AudioFile;
use anyhow::{Context, Result};
use std::panic::AssertUnwindSafe;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, TryRecvError};
use std::sync::Arc;
use std::time::Duration;

/// How long the last of a song is waited for at a time, so a command still
/// gets through
const DRAIN_STEP: Duration = Duration::from_millis(20);

/// Where a player's sound goes: a device, or nowhere ([`crate::silence`]).
/// Samples come as left, right, left, right…
///
/// It's opened and used on the player's own thread: a device's stream can't
/// move to another.
pub trait StereoOutput {
    /// Called once, before any samples. The rate is the file's: 48 kHz stays
    /// 48 kHz, and the output resamples if its device needs that.
    fn begin(&mut self, sample_rate: u32) -> Result<()>;
    /// Waits while its buffer is full
    fn write(&mut self, samples: &[f32]) -> Result<()>;
    /// How much of what was written hasn't been heard yet
    fn unheard(&self) -> Duration;
    /// Forgets what hasn't been heard, on a pause or a seek
    fn discard(&mut self);
}

impl StereoOutput for Box<dyn StereoOutput> {
    fn begin(&mut self, sample_rate: u32) -> Result<()> {
        (**self).begin(sample_rate)
    }
    fn write(&mut self, samples: &[f32]) -> Result<()> {
        (**self).write(samples)
    }
    fn unheard(&self) -> Duration {
        (**self).unheard()
    }
    fn discard(&mut self) {
        (**self).discard()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlayerEvent {
    /// Started, resumed, or sought while playing
    Playing { position: Duration },
    /// Paused, started paused, or sought while paused
    Paused { position: Duration },
    /// All of it was heard. Nothing comes after this.
    Ended,
    /// Nothing comes after this
    Failed(String),
}

enum Command {
    Pause,
    Resume,
    Seek(Duration),
}

pub struct LocalPlayer {
    /// Gone once the player is dropped, which stops the thread
    commands: Option<Sender<Command>>,
    thread: Option<std::thread::JoinHandle<()>>,
    progress: Arc<Progress>,
}

/// In nanoseconds
#[derive(Default)]
struct Progress {
    heard_up_to: AtomicU64,
    decoded: AtomicU64,
}

impl LocalPlayer {
    /// `make_output` and `on_event` are called on the player's own thread
    pub fn start<O: StereoOutput>(
        path: &Path,
        position: Duration,
        paused: bool,
        make_output: impl FnOnce() -> O + Send + 'static,
        on_event: impl Fn(PlayerEvent) + Send + 'static,
    ) -> Result<LocalPlayer> {
        let mut file = AudioFile::open(path)?;
        file.seek(position)?;
        let progress = Arc::new(Progress::default());
        progress.set_heard(file.position());
        let (commands, received) = std::sync::mpsc::channel();
        let thread_progress = progress.clone();
        let thread = std::thread::Builder::new().name("local-player".into()).spawn(move || {
            // A damaged file can crash a decoder; that ends the song, not the app
            let ended = std::panic::catch_unwind(AssertUnwindSafe(|| {
                let mut output = make_output();
                output.begin(file.sample_rate()).context("starting the sound output")?;
                Playing { file, output, paused, commands: received, progress: thread_progress }.run(&on_event)
            }));
            match ended {
                Ok(Ok(Stopped::AtTheEnd)) => on_event(PlayerEvent::Ended),
                Ok(Ok(Stopped::Dropped)) => {}
                Ok(Err(e)) => on_event(PlayerEvent::Failed(format!("{e:#}"))),
                Err(_) => on_event(PlayerEvent::Failed("the decoder crashed".into())),
            }
        })?;
        Ok(LocalPlayer { commands: Some(commands), thread: Some(thread), progress })
    }

    pub fn pause(&self) {
        self.send(Command::Pause);
    }

    pub fn resume(&self) {
        self.send(Command::Resume);
    }

    /// Past the end ends the song
    pub fn seek(&self, to: Duration) {
        self.send(Command::Seek(to));
    }

    /// What the listener hears now
    pub fn position(&self) -> Duration {
        Duration::from_nanos(self.progress.heard_up_to.load(Ordering::Relaxed))
    }

    /// How much sound has come out of the file, wherever in it
    pub fn decoded(&self) -> Duration {
        Duration::from_nanos(self.progress.decoded.load(Ordering::Relaxed))
    }

    fn send(&self, command: Command) {
        // Fails once the song is over, when there's nothing left to do
        let _ = self.commands.as_ref().expect("there until it's dropped").send(command);
    }
}

/// Returns once the output has its last sample
impl Drop for LocalPlayer {
    fn drop(&mut self) {
        self.commands = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Progress {
    fn set_heard(&self, position: Duration) {
        self.heard_up_to.store(position.as_nanos() as u64, Ordering::Relaxed);
    }
}

/// The player's thread
struct Playing<O> {
    file: AudioFile,
    output: O,
    paused: bool,
    commands: Receiver<Command>,
    progress: Arc<Progress>,
}

enum Stopped {
    AtTheEnd,
    Dropped,
}

impl<O: StereoOutput> Playing<O> {
    fn run(mut self, on_event: &impl Fn(PlayerEvent)) -> Result<Stopped> {
        on_event(self.state());
        loop {
            let command = if self.paused {
                self.commands.recv().map_err(|_| TryRecvError::Disconnected)
            } else {
                self.commands.try_recv()
            };
            match command {
                Ok(command) => {
                    if self.obey(command)? {
                        on_event(self.state());
                    }
                }
                Err(TryRecvError::Disconnected) => return Ok(Stopped::Dropped),
                Err(TryRecvError::Empty) => {
                    if self.play_on()? {
                        return Ok(Stopped::AtTheEnd);
                    }
                }
            }
        }
    }

    /// `false`: it was so already
    fn obey(&mut self, command: Command) -> Result<bool> {
        match command {
            Command::Pause if !self.paused => {
                // Goes on from what was heard, not from what was decoded
                let heard = self.heard_up_to();
                self.go_to(heard)?;
                self.paused = true;
            }
            Command::Resume if self.paused => self.paused = false,
            Command::Pause | Command::Resume => return Ok(false),
            Command::Seek(to) => self.go_to(to)?,
        }
        Ok(true)
    }

    fn go_to(&mut self, position: Duration) -> Result<()> {
        self.output.discard();
        self.file.seek(position)?;
        self.progress.set_heard(self.file.position());
        Ok(())
    }

    /// `true`: all of the song was heard
    fn play_on(&mut self) -> Result<bool> {
        let before = self.file.position();
        let samples = self.file.next_samples()?;
        let is_over = samples.is_none();
        match samples {
            Some(samples) => self.output.write(samples)?,
            None => std::thread::sleep(self.output.unheard().min(DRAIN_STEP)),
        }
        let decoded = self.file.position().saturating_sub(before);
        self.progress.decoded.fetch_add(decoded.as_nanos() as u64, Ordering::Relaxed);
        self.progress.set_heard(self.heard_up_to());
        Ok(is_over && self.output.unheard().is_zero())
    }

    fn heard_up_to(&self) -> Duration {
        self.file.position().saturating_sub(self.output.unheard())
    }

    fn state(&self) -> PlayerEvent {
        let position = self.heard_up_to();
        if self.paused {
            PlayerEvent::Paused { position }
        } else {
            PlayerEvent::Playing { position }
        }
    }
}
