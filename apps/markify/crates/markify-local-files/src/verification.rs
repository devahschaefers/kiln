//! Proves that a file works: it has a name, its URI leads back to it, all of
//! it decodes, seeking lands on the right sample, and the player plays it to
//! its end. What it says has no names in it.

use crate::audio_file::AudioFile;
use crate::music_folder::{FileMatch, MusicFile, MusicFolder};
use crate::player::{LocalPlayer, PlayerEvent};
use crate::silence::Unpaced;
use crate::song_uri::LocalSongUri;
use anyhow::{bail, Context, Result};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::Duration;
use unicode_normalization::UnicodeNormalization;

/// Where the seeks go, as parts of the song: forwards, then back
const SEEKS: [f64; 4] = [0.1, 0.9, 0.5, 0.25];
/// How much sound is compared after each seek, in frames
const COMPARED: usize = 4096;
/// A seek may start the decoder afresh, so the last bits can differ
const SAME_SAMPLE: f32 = 1e-4;
const PLAYER_PATIENCE: Duration = Duration::from_secs(30);

/// What there was in a file that works
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Verified {
    pub decoded: Duration,
    pub sample_rate: u32,
    /// Every sample is zero
    pub is_silent: bool,
}

pub fn verify(folder: &MusicFolder, file: &MusicFile) -> Result<Verified> {
    names_are_readable(file)?;
    is_found_by_uri(folder, file)?;
    let verified = decodes_and_seeks(file)?;
    plays(file).context("the player")?;
    Ok(verified)
}

fn names_are_readable(file: &MusicFile) -> Result<()> {
    for (part, text) in [("title", &file.title), ("artist", &file.artist), ("album", &file.album)] {
        if text.contains(char::REPLACEMENT_CHARACTER) || text.chars().any(char::is_control) {
            bail!("its {part} has letters that can't be read");
        }
    }
    if file.title.is_empty() {
        bail!("it has no title");
    }
    Ok(())
}

fn is_found_by_uri(folder: &MusicFolder, file: &MusicFile) -> Result<()> {
    let own = LocalSongUri::parse(&file.uri).context("its URI can't be read back")?;
    let decomposed = |s: &str| s.nfd().collect::<String>();
    let spelled_otherwise = LocalSongUri { artist: decomposed(&own.artist), album: decomposed(&own.album), title: decomposed(&own.title), seconds: own.seconds + 1 };
    for (spelling, uri) in [("its own URI", file.uri.clone()), ("another spelling of its URI", spelled_otherwise.to_string().replace('+', "%20"))] {
        match folder.find(&uri) {
            FileMatch::Exact(found) | FileMatch::ByTags { file: found, .. } if found.path == file.path => {}
            FileMatch::Ambiguous(files) => bail!("{spelling} fits {} files", files.len()),
            FileMatch::Missing | FileMatch::NotALocalUri => bail!("{spelling} finds no file"),
            _ => bail!("{spelling} finds another file"),
        }
    }
    Ok(())
}

fn decodes_and_seeks(file: &MusicFile) -> Result<Verified> {
    let mut audio = AudioFile::open(&file.path)?;
    let sample_rate = audio.sample_rate();
    let length = audio.length_in_frames();
    // Each place, and the sound there when it's played straight through
    let mut places: Vec<(u64, Vec<f32>)> = SEEKS.iter().map(|part| ((length as f64 * part) as u64, Vec::new())).collect();
    let mut decoded = 0;
    let mut loudest = 0f32;
    while let Some(samples) = audio.next_samples()? {
        for (from, heard) in &mut places {
            let skip = from.saturating_sub(decoded) as usize * 2;
            if heard.len() < COMPARED * 2 && skip < samples.len() && (decoded >= *from || skip > 0 || *from == decoded) {
                let wanted = COMPARED * 2 - heard.len();
                heard.extend(samples[skip..].iter().take(wanted));
            }
        }
        loudest = samples.iter().fold(loudest, |loudest, s| loudest.max(s.abs()));
        decoded += samples.len() as u64 / 2;
    }
    if audio.damaged_packets() > 0 {
        bail!("{} of its packets can't be decoded", audio.damaged_packets());
    }
    if decoded != length {
        bail!("{decoded} frames came out of it, and it says it has {length}");
    }
    for (from, straight_through) in places {
        audio.seek(Duration::from_secs_f64(from as f64 / f64::from(sample_rate)))?;
        let mut sought = Vec::new();
        while sought.len() < straight_through.len() {
            let Some(samples) = audio.next_samples()? else { bail!("after a seek it ended early") };
            sought.extend_from_slice(samples);
        }
        let furthest = straight_through.iter().zip(&sought).fold(0f32, |furthest, (a, b)| furthest.max((a - b).abs()));
        if furthest > SAME_SAMPLE {
            bail!("a seek to {:.0}% lands on other sound (off by {furthest})", 100. * from as f64 / length as f64);
        }
    }
    Ok(Verified { decoded: file.length, sample_rate, is_silent: loudest == 0. })
}

/// Starts paused in the middle, resumes, pauses, goes to near the end, and
/// plays out
fn plays(file: &MusicFile) -> Result<()> {
    let (told, events) = std::sync::mpsc::channel();
    let middle = file.length / 2;
    let near_the_end = file.length.saturating_sub(Duration::from_secs(1));
    let player = LocalPlayer::start(&file.path, middle, true, || Unpaced, move |event| drop(told.send(event)))?;
    let PlayerEvent::Paused { position } = next(&events)? else { bail!("didn't start paused") };
    if position.abs_diff(middle) > Duration::from_millis(1) {
        bail!("started in the wrong place");
    }
    player.seek(near_the_end);
    let PlayerEvent::Paused { position } = next(&events)? else { bail!("a seek ended the pause") };
    if position.abs_diff(near_the_end) > Duration::from_millis(1) || !player.decoded().is_zero() {
        bail!("a seek while paused went wrong");
    }
    player.resume();
    if !matches!(next(&events)?, PlayerEvent::Playing { .. }) || next(&events)? != PlayerEvent::Ended {
        bail!("didn't play to the end");
    }
    if player.position().abs_diff(file.length) > Duration::from_millis(1) || player.decoded().abs_diff(file.length - near_the_end) > Duration::from_millis(1) {
        bail!("ended in the wrong place");
    }
    Ok(())
}

fn next(events: &Receiver<PlayerEvent>) -> Result<PlayerEvent> {
    match events.recv_timeout(PLAYER_PATIENCE) {
        Ok(PlayerEvent::Failed(why)) => bail!("{why}"),
        Ok(event) => Ok(event),
        Err(RecvTimeoutError::Timeout) => bail!("got stuck"),
        Err(RecvTimeoutError::Disconnected) => bail!("stopped without a word"),
    }
}
