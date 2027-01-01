//! Sound for local songs, on this Mac's default output device.
//!
//! Samples wait in a [`Buffer`] that the device's own thread empties. The
//! stream is opened at the file's sample rate and macOS converts it to the
//! device's, as it does for every app. It follows the default device when
//! that changes (headphones plugged in).

use crate::live_player::Output;
use anyhow::{anyhow, Result};
use markify_local_files::player::StereoOutput;
use markify_local_files::silence::Silence;
use rodio::{OutputStream, OutputStreamBuilder, Source};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// How much sound waits for the device: enough to ride out a busy moment
const AHEAD: Duration = Duration::from_millis(400);
/// How long the sound takes to fade out at a pause and in again, and to
/// follow the volume. Cut off at once, it clicks.
const FADE: Duration = Duration::from_millis(8);
/// A device that takes nothing for this long is gone (unplugged, or asleep
/// and not woken): it's opened again
const STALLED: Duration = Duration::from_secs(1);
/// How often in a row
const REOPENINGS: u32 = 3;
const LOOK: Duration = Duration::from_millis(5);

/// 0..=1, shared with what plays
#[derive(Clone, Debug)]
pub struct Volume(Arc<AtomicU32>);

impl Volume {
    pub fn new(volume: f32) -> Volume {
        let v = Volume(Arc::default());
        v.set(volume);
        v
    }

    pub fn set(&self, volume: f32) {
        self.0.store(volume.clamp(0., 1.).to_bits(), Ordering::Relaxed);
    }

    pub fn get(&self) -> f32 {
        f32::from_bits(self.0.load(Ordering::Relaxed))
    }

    /// What samples are multiplied by. Loudness is heard roughly as the cube
    /// root of this, so half way along the slider sounds half as loud.
    fn gain(&self) -> f32 {
        self.get().powi(3)
    }
}

/// Makes the output a local song plays into
pub type MakeOutput = Arc<dyn Fn() -> Box<dyn StereoOutput> + Send + Sync>;

/// The Mac's speakers in the installed app, and silence everywhere else
/// (see [`Output::from_env`])
pub fn of_this_run(volume: &Volume) -> MakeOutput {
    match Output::from_env() {
        Output::Null => Arc::new(|| Box::<Silence>::default()),
        Output::Device => {
            let volume = volume.clone();
            Arc::new(move || Box::new(DefaultDevice::new(volume.clone())))
        }
    }
}

/// Left, right, left, right…, on their way to the device
struct Waiting {
    samples: VecDeque<f32>,
    sample_rate: u32,
    /// Left to play of a sound that was cut off
    fading_out: usize,
    /// Since when nothing has been taken, while something was there
    untouched_since: Instant,
    /// The output is gone: the device's end stops too
    over: bool,
}

#[derive(Clone)]
struct Buffer(Arc<Mutex<Waiting>>);

impl Buffer {
    fn new() -> Buffer {
        Buffer(Arc::new(Mutex::new(Waiting {
            samples: VecDeque::new(),
            sample_rate: 44_100,
            fading_out: 0,
            untouched_since: Instant::now(),
            over: false,
        })))
    }

    fn lock(&self) -> MutexGuard<'_, Waiting> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Waiting {
    fn lasts(&self) -> Duration {
        Duration::from_secs_f64((self.samples.len() / 2) as f64 / f64::from(self.sample_rate))
    }

    /// All but the next [`FADE`] goes, and that fades out
    fn cut_off(&mut self) {
        let fade = frames(FADE, self.sample_rate) * 2;
        self.samples.truncate(fade);
        let n = self.samples.len().max(1) as f32;
        for (i, s) in self.samples.iter_mut().enumerate() {
            *s *= 1. - i as f32 / n;
        }
        self.fading_out = self.samples.len();
    }
}

fn frames(d: Duration, sample_rate: u32) -> usize {
    (d.as_secs_f64() * f64::from(sample_rate)) as usize
}

/// The device's end of a [`Buffer`]: never-ending, silent while it's empty
struct FromBuffer {
    buffer: Buffer,
    volume: Volume,
    sample_rate: u32,
    /// Taken a stretch at a time, so the lock is held briefly and seldom
    taken: VecDeque<f32>,
    gain: f32,
    /// What it moves by from one sample to the next
    step: f32,
}

/// How many samples are taken at a time (3 ms)
const TAKEN: usize = 256;

impl FromBuffer {
    fn new(buffer: Buffer, volume: Volume, sample_rate: u32) -> FromBuffer {
        let step = 1. / (frames(FADE, sample_rate) * 2).max(1) as f32;
        FromBuffer { buffer, volume, sample_rate, taken: VecDeque::with_capacity(TAKEN), gain: 0., step }
    }
}

impl Iterator for FromBuffer {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        if self.taken.is_empty() {
            let mut waiting = self.buffer.0.lock().unwrap_or_else(|e| e.into_inner());
            if waiting.over && waiting.samples.is_empty() {
                return None;
            }
            waiting.untouched_since = Instant::now();
            let n = waiting.samples.len().min(TAKEN);
            self.taken.extend(waiting.samples.drain(..n));
            waiting.fading_out = waiting.fading_out.saturating_sub(n);
            if n == 0 {
                // Whole frames of silence, so left stays left; what comes
                // after it fades in
                self.taken.extend([0.; 64]);
                self.gain = 0.;
            }
        }
        let to = self.volume.gain();
        self.gain += (to - self.gain).clamp(-self.step, self.step);
        self.taken.pop_front().map(|s| s * self.gain)
    }
}

impl Source for FromBuffer {
    fn current_span_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> rodio::ChannelCount {
        2
    }
    fn sample_rate(&self) -> rodio::SampleRate {
        self.sample_rate
    }
    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

/// The Mac's default output device
struct DefaultDevice {
    volume: Volume,
    buffer: Buffer,
    sample_rate: u32,
    /// Open from [`StereoOutput::begin`] until this is dropped
    stream: Option<OutputStream>,
}

impl DefaultDevice {
    fn new(volume: Volume) -> DefaultDevice {
        DefaultDevice { volume, buffer: Buffer::new(), sample_rate: 44_100, stream: None }
    }

    fn open(&mut self) -> Result<()> {
        // The old one goes first: two would play the same buffer
        self.stream = None;
        let builder = OutputStreamBuilder::from_default_device().map_err(|e| anyhow!("no sound output: {e}"))?;
        let mut stream = builder
            .with_channels(2)
            .with_sample_rate(self.sample_rate)
            .with_error_callback(|e| log::warn!("[local] the sound output: {e}"))
            .open_stream_or_fallback()
            .map_err(|e| anyhow!("the sound output can't be opened: {e}"))?;
        stream.log_on_drop(false);
        self.buffer.lock().untouched_since = Instant::now();
        stream.mixer().add(FromBuffer::new(self.buffer.clone(), self.volume.clone(), self.sample_rate));
        self.stream = Some(stream);
        Ok(())
    }
}

impl StereoOutput for DefaultDevice {
    fn begin(&mut self, sample_rate: u32) -> Result<()> {
        self.sample_rate = sample_rate;
        self.buffer.lock().sample_rate = sample_rate;
        self.open()
    }

    fn write(&mut self, samples: &[f32]) -> Result<()> {
        let mut reopened = 0;
        loop {
            {
                let mut waiting = self.buffer.lock();
                if waiting.lasts() < AHEAD {
                    waiting.samples.extend(samples);
                    return Ok(());
                }
                if waiting.untouched_since.elapsed() < STALLED {
                    drop(waiting);
                    std::thread::sleep(LOOK);
                    continue;
                }
            }
            if reopened == REOPENINGS {
                return Err(anyhow!("the sound output stopped"));
            }
            reopened += 1;
            log::warn!("[local] the sound output takes nothing: opening it again");
            if let Err(e) = self.open() {
                log::warn!("[local] {e:#}");
                std::thread::sleep(Duration::from_millis(200));
            }
        }
    }

    fn unheard(&self) -> Duration {
        let waiting = self.buffer.lock();
        // The end of a song isn't waited for on a device that's gone
        if waiting.untouched_since.elapsed() > STALLED {
            return Duration::ZERO;
        }
        let fading = Duration::from_secs_f64((waiting.fading_out / 2) as f64 / f64::from(waiting.sample_rate));
        waiting.lasts().saturating_sub(fading)
    }

    fn discard(&mut self) {
        self.buffer.lock().cut_off();
    }
}

impl Drop for DefaultDevice {
    fn drop(&mut self) {
        {
            let mut waiting = self.buffer.lock();
            waiting.cut_off();
            waiting.over = true;
        }
        // Time for the fade, or the last of a song, to be heard
        if self.stream.is_some() {
            std::thread::sleep(FADE * 4);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device_end(volume: f32, sample_rate: u32) -> (Buffer, FromBuffer) {
        let buffer = Buffer::new();
        buffer.lock().sample_rate = sample_rate;
        (buffer.clone(), FromBuffer::new(buffer, Volume::new(volume), sample_rate))
    }

    #[test]
    fn samples_come_out_as_they_went_in_at_full_volume() {
        let (buffer, mut out) = device_end(1., 48_000);
        assert!((0..640).all(|_| out.next() == Some(0.)), "silence while there's nothing");
        buffer.lock().samples.extend((0..4_000).map(|i| if i % 2 == 0 { 0.5 } else { -0.25 }));
        let heard: Vec<f32> = (&mut out).take(4_000).collect();
        // Left is left and right is right, from the first
        assert!(heard.chunks(2).skip(1).all(|f| f[0] >= 0. && f[1] <= 0.), "{:?}", &heard[..8]);
        assert!(heard[..20].iter().all(|s| s.abs() < 0.1), "it fades in");
        assert_eq!(&heard[2_000..2_002], &[0.5, -0.25]);
        assert_eq!((out.channels(), out.sample_rate()), (2, 48_000));
    }

    #[test]
    fn the_volume_turns_without_a_jump() {
        let (buffer, mut out) = device_end(1., 44_100);
        buffer.lock().samples.extend([0.8; 20_000]);
        let _: Vec<f32> = (&mut out).take(4_000).collect();
        out.volume.set(0.5);
        let heard: Vec<f32> = (&mut out).take(4_000).collect();
        assert!(heard.windows(2).all(|w| (w[0] - w[1]).abs() < 0.01));
        assert!((heard[3_999] - 0.1).abs() < 1e-3, "half the slider is an eighth of the height");
        out.volume.set(0.);
        assert_eq!((&mut out).take(4_000).last(), Some(0.), "0 is silent");
    }

    #[test]
    fn what_is_cut_off_fades_out_and_the_end_ends_it() {
        let (buffer, mut out) = device_end(1., 44_100);
        buffer.lock().samples.extend([0.8; 20_000]);
        let _: Vec<f32> = (&mut out).take(2_560).collect();
        buffer.lock().cut_off();
        let tail: Vec<f32> = (&mut out).take(2_000).collect();
        assert!(tail.windows(2).all(|w| w[0] - w[1] < 0.02 && w[1] <= w[0]), "down, in small steps");
        assert_eq!(tail[1_999], 0.);
        buffer.lock().over = true;
        assert!(out.take(1_000).count() < 1_000, "nothing keeps playing once the output is gone");
    }

    #[test]
    fn nothing_is_louder_than_the_file() {
        assert_eq!(Volume::new(7.).gain(), 1.);
        assert_eq!(Volume::new(-1.).gain(), 0.);
    }
}
