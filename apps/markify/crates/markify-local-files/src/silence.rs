//! Outputs that make no sound.

use crate::player::StereoOutput;
use std::time::{Duration, Instant};

/// How far ahead of the listener the player may get; about what a real
/// device buffers
const LEAD: Duration = Duration::from_millis(200);

/// Takes samples at the speed a device would play them, and drops them
#[derive(Default)]
pub struct Silence {
    sample_rate: u32,
    /// When the sound taken so far will have been "heard"
    heard_until: Option<Instant>,
}

impl StereoOutput for Silence {
    fn begin(&mut self, sample_rate: u32) -> anyhow::Result<()> {
        self.sample_rate = sample_rate;
        self.heard_until = None;
        Ok(())
    }

    fn write(&mut self, samples: &[f32]) -> anyhow::Result<()> {
        let now = Instant::now();
        let until = self.heard_until.unwrap_or(now).max(now) + Duration::from_secs_f64((samples.len() / 2) as f64 / f64::from(self.sample_rate));
        self.heard_until = Some(until);
        std::thread::sleep(until.saturating_duration_since(now + LEAD));
        Ok(())
    }

    fn unheard(&self) -> Duration {
        self.heard_until.map(|until| until.saturating_duration_since(Instant::now())).unwrap_or_default()
    }

    fn discard(&mut self) {
        self.heard_until = None;
    }
}

/// Takes samples as fast as they come: for checking files
#[derive(Default)]
pub struct Unpaced;

impl StereoOutput for Unpaced {
    fn begin(&mut self, _sample_rate: u32) -> anyhow::Result<()> {
        Ok(())
    }

    fn write(&mut self, _samples: &[f32]) -> anyhow::Result<()> {
        Ok(())
    }

    fn unheard(&self) -> Duration {
        Duration::ZERO
    }

    fn discard(&mut self) {}
}
