//! One music file, decoded on this Mac: its tags, its length, and its sound
//! as stereo samples at the file's own rate.

use anyhow::{anyhow, bail, Context, Result};
use std::path::Path;
use std::time::Duration;
use symphonia::core::audio::{Channels, Position};
use symphonia::core::codecs::audio::well_known::{profiles, CODEC_ID_AAC, CODEC_ID_MP1, CODEC_ID_MP2, CODEC_ID_MP3};
use symphonia::core::codecs::audio::{AudioCodecParameters, AudioDecoder, AudioDecoderOptions};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo, Track, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::well_known::METADATA_ID_ID3V1;
use symphonia::core::meta::{MetadataOptions, MetadataRevision, StandardTag, StandardVisualKey, Visual};
use symphonia::core::packet::Packet;
use symphonia::core::units::{TimeBase, Timestamp};

/// Decoded and dropped before the place sought: MP3 and AAC packets need the
/// ones before them to sound right
const SEEK_RUN_UP: u64 = 8192;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tags {
    /// Usually one; some files list several
    pub artists: Vec<String>,
    pub album: Option<String>,
    pub title: Option<String>,
}

/// Places are counted in frames from the first frame of music. What an
/// encoder put before that has a negative place, and is dropped.
pub struct AudioFile {
    pub tags: Tags,
    format: Box<dyn FormatReader>,
    decoder: Box<dyn AudioDecoder>,
    track_id: u32,
    time_base: TimeBase,
    sample_rate: u32,
    /// Where the music starts, by the packets' own count. Zero for an MP3:
    /// Symphonia has counted from there already.
    lead_in: u64,
    /// Frames of music
    length: u64,
    /// Where the next frame of music comes from
    position: u64,
    /// Just opened or sought: packets before `position` are to be dropped
    looking_for_position: bool,
    damaged_packets: usize,
    samples: Vec<f32>,
    stereo: Vec<f32>,
}

impl AudioFile {
    /// Changes nothing in the file
    pub fn open(path: &Path) -> Result<AudioFile> {
        let (mut format, tags, itunes_note) = open_format(path)?;
        let track = format.default_track(TrackType::Audio).cloned().ok_or_else(|| anyhow!("there's no sound in it that can be read"))?;
        let codec = track.codec_params.as_ref().and_then(|p| p.audio()).ok_or_else(|| anyhow!("its sound is in no known form"))?;
        if is_he_aac(codec) {
            // The decoder would play it, without its upper half
            bail!("it's HE-AAC, which can't be decoded in full here");
        }
        let decoder = symphonia::default::get_codecs()
            .make_audio_decoder(codec, &AudioDecoderOptions::default().gapless(false))
            .map_err(|e| anyhow!("its sound can't be decoded: {e}"))?;
        let sample_rate = codec.sample_rate.filter(|r| *r > 0).ok_or_else(|| anyhow!("it has no sample rate"))?;
        let time_base = track.time_base.or_else(|| TimeBase::try_from_recip(sample_rate)).expect("the rate isn't zero");

        let ticks = match track.duration {
            Some(ticks) if !is_length_a_guess(&track, codec) => ticks.get(),
            _ => {
                let ticks = count_ticks(&mut *format, track.id);
                format = open_format(path)?.0;
                ticks
            }
        };
        let all = frames(ticks, time_base, sample_rate);
        let (lead_in, length) = match itunes_note {
            Some(note) if codec.codec == CODEC_ID_AAC && note.lead_in < all => (note.lead_in, note.length.min(all - note.lead_in)),
            _ => (0, all),
        };
        if length == 0 {
            bail!("there's no sound in it");
        }
        Ok(AudioFile {
            tags,
            format,
            decoder,
            track_id: track.id,
            time_base,
            sample_rate,
            lead_in,
            length,
            position: 0,
            looking_for_position: true,
            damaged_packets: 0,
            samples: Vec::new(),
            stereo: Vec::new(),
        })
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// In frames: one sample for each ear
    pub fn length_in_frames(&self) -> u64 {
        self.length
    }

    pub fn length(&self) -> Duration {
        self.duration_of(self.length)
    }

    /// Where the next samples come from
    pub fn position(&self) -> Duration {
        self.duration_of(self.position)
    }

    /// Packets that couldn't be decoded. Silence took their place, so the
    /// song keeps its length.
    pub fn damaged_packets(&self) -> usize {
        self.damaged_packets
    }

    /// The next stretch of sound: left, right, left, right… `None`: the song
    /// is over.
    pub fn next_samples(&mut self) -> Result<Option<&[f32]>> {
        while self.position < self.length {
            let packet = match self.format.next_packet() {
                Ok(Some(packet)) if packet.track_id == self.track_id => packet,
                Ok(Some(_)) => continue,
                Ok(None) => return Ok(None),
                Err(SymphoniaError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
                Err(e) => bail!("reading it failed: {e}"),
            };
            let starts_at = self.place_of(packet.pts);
            let wanted = self.position as i64;
            if self.looking_for_position && starts_at + (2 * SEEK_RUN_UP as i64) < wanted {
                continue;
            }
            self.decode(&packet)?;
            let decoded = (self.stereo.len() / 2) as u64;
            let mut skipped = 0;
            if self.looking_for_position {
                if starts_at + decoded as i64 <= wanted {
                    continue;
                }
                skipped = (wanted - starts_at).max(0) as u64;
                self.looking_for_position = false;
            }
            let given = (decoded - skipped).min(self.length - self.position);
            if given > 0 {
                self.position += given;
                return Ok(Some(&self.stereo[skipped as usize * 2..(skipped + given) as usize * 2]));
            }
        }
        Ok(None)
    }

    /// Past the end means the end
    pub fn seek(&mut self, to: Duration) -> Result<()> {
        let to = ((to.as_secs_f64() * f64::from(self.sample_rate)).round() as u64).min(self.length);
        self.position = to;
        if to == self.length {
            return Ok(());
        }
        let ts = Timestamp::from(ticks((self.lead_in + to).saturating_sub(SEEK_RUN_UP), self.time_base, self.sample_rate) as i64);
        // `Accurate`: in an MP3 whose bitrate varies, the other mode only
        // guesses where it landed
        let mut seek_to = |ts| self.format.seek(SeekMode::Accurate, SeekTo::Timestamp { ts, track_id: self.track_id });
        match seek_to(ts) {
            // Past where Symphonia guessed the end to be; it's read up to there
            Err(SymphoniaError::SeekError(_)) => seek_to(Timestamp::ZERO),
            sought => sought,
        }
        .map_err(|e| anyhow!("seeking failed: {e}"))?;
        self.decoder.reset();
        self.looking_for_position = true;
        Ok(())
    }

    /// Fills `stereo` from one packet
    fn decode(&mut self, packet: &Packet) -> Result<()> {
        self.stereo.clear();
        let sound = match self.decoder.decode(packet) {
            Ok(sound) => sound,
            Err(SymphoniaError::DecodeError(_) | SymphoniaError::IoError(_)) => {
                // The run-up may start halfway through something
                if !self.looking_for_position || self.position == 0 {
                    self.damaged_packets += 1;
                }
                self.stereo.resize(frames(packet.dur.get(), self.time_base, self.sample_rate) as usize * 2, 0.);
                return Ok(());
            }
            Err(e) => bail!("decoding it failed: {e}"),
        };
        if sound.spec().rate() != self.sample_rate {
            bail!("it says {} Hz, but its sound is at {} Hz", self.sample_rate, sound.spec().rate());
        }
        sound.copy_to_vec_interleaved(&mut self.samples);
        mix_to_stereo(&self.samples, sound.spec().channels(), &mut self.stereo);
        Ok(())
    }

    fn duration_of(&self, frames: u64) -> Duration {
        Duration::from_secs_f64(frames as f64 / f64::from(self.sample_rate))
    }

    fn place_of(&self, ts: Timestamp) -> i64 {
        let from_zero = frames(ts.get().unsigned_abs(), self.time_base, self.sample_rate) as i64;
        from_zero * ts.get().signum() - self.lead_in as i64
    }
}

/// What iTunes and Apple's encoders write about an AAC file, whose packets
/// hold a little more than the music
struct ItunesNote {
    lead_in: u64,
    length: u64,
}

impl ItunesNote {
    const KEY: &str = "iTunSMPB";

    /// ` 00000000 00000840 000001C4 00000000001A2B3C …`: nothing, the
    /// lead-in, the padding at the end, the length
    fn parse(text: &str) -> Option<ItunesNote> {
        let mut numbers = text.split_whitespace().skip(1).map(|n| u64::from_str_radix(n, 16).ok());
        let (lead_in, _padding, length) = (numbers.next()??, numbers.next()??, numbers.next()??);
        (length > 0).then_some(ItunesNote { lead_in, length })
    }

    fn find(revision: &MetadataRevision) -> Option<ItunesNote> {
        let note = revision.media.tags.iter().find(|t| t.raw.key.ends_with(ItunesNote::KEY))?;
        ItunesNote::parse(&note.raw.value.to_string())
    }
}

fn open_format(path: &Path) -> Result<(Box<dyn FormatReader>, Tags, Option<ItunesNote>)> {
    let (format, revisions) = open_probed(path)?;
    let mut tags = Tags::default();
    revisions.iter().for_each(|revision| tags.fill_from(revision));
    let itunes_note = revisions.iter().find_map(ItunesNote::find);
    Ok((format, tags, itunes_note))
}

/// With everything the file says about itself, the best first
fn open_probed(path: &Path) -> Result<(Box<dyn FormatReader>, Vec<MetadataRevision>)> {
    let file = std::fs::File::open(path).context("opening it")?;
    let mut hint = Hint::new();
    if let Some(extension) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(extension);
    }
    let stream = MediaSourceStream::new(Box::new(file), Default::default());
    let mut format = symphonia::default::get_probe()
        .probe(&hint, stream, FormatOptions::default(), MetadataOptions::default())
        .map_err(|e| anyhow!("it isn't a music file this can read: {e}"))?;
    let mut revisions = Vec::new();
    let mut metadata = format.metadata();
    while let Some(older) = metadata.pop() {
        revisions.push(older);
    }
    revisions.extend(metadata.current().cloned());
    // ID3v1 cuts a title off at 30 letters
    revisions.sort_by_key(|r| r.info.metadata == METADATA_ID_ID3V1);
    Ok((format, revisions))
}

/// The picture in the file's tags (its cover), as the image file it is
pub fn embedded_picture(path: &Path) -> Result<Option<Box<[u8]>>> {
    let pictures: Vec<Visual> = open_probed(path)?.1.into_iter().flat_map(|revision| revision.media.visuals).filter(|v| !v.data.is_empty()).collect();
    let cover = pictures.iter().position(|v| v.usage == Some(StandardVisualKey::FrontCover)).unwrap_or(0);
    Ok(pictures.into_iter().nth(cover).map(|v| v.data))
}

impl Tags {
    /// Only what's still missing
    fn fill_from(&mut self, revision: &MetadataRevision) {
        let all = |pick: fn(&StandardTag) -> Option<&str>| {
            let values = revision.media.tags.iter().filter_map(|t| pick(t.std.as_ref()?)).map(|v| v.trim().to_string());
            values.filter(|v| !v.is_empty()).collect::<Vec<_>>()
        };
        if self.artists.is_empty() {
            self.artists = all(|tag| if let StandardTag::Artist(name) = tag { Some(name) } else { None });
        }
        // The last, as librespot takes
        self.album = self.album.take().or_else(|| all(|tag| if let StandardTag::Album(name) = tag { Some(name) } else { None }).pop());
        self.title = self.title.take().or_else(|| all(|tag| if let StandardTag::TrackTitle(name) = tag { Some(name) } else { None }).pop());
    }
}

/// Without an encoder's note, an MP3's length is worked out from its first
/// frames, and so is a bare AAC stream's (in an MP4 there's `extra_data`)
fn is_length_a_guess(track: &Track, codec: &AudioCodecParameters) -> bool {
    let is_mpeg = [CODEC_ID_MP1, CODEC_ID_MP2, CODEC_ID_MP3].contains(&codec.codec);
    (is_mpeg && track.delay.is_none()) || (codec.codec == CODEC_ID_AAC && codec.extra_data.is_none())
}

/// AAC whose upper half is coded apart
fn is_he_aac(codec: &AudioCodecParameters) -> bool {
    /// Announces that half in a file older decoders should still play
    const EXTENSION: [u8; 2] = [0x56, 0xe5];
    codec.codec == CODEC_ID_AAC
        && (matches!(codec.profile, Some(profiles::CODEC_PROFILE_AAC_HE | profiles::CODEC_PROFILE_AAC_HE_V2))
            || codec.extra_data.as_ref().is_some_and(|config| config.windows(2).any(|bytes| bytes == EXTENSION)))
}

/// Reads to the end without decoding
fn count_ticks(format: &mut dyn FormatReader, track_id: u32) -> u64 {
    let mut ticks = 0;
    while let Ok(Some(packet)) = format.next_packet() {
        if packet.track_id == track_id {
            ticks += packet.dur.get();
        }
    }
    ticks
}

fn frames(ticks: u64, time_base: TimeBase, sample_rate: u32) -> u64 {
    (u128::from(ticks) * u128::from(time_base.numer.get()) * u128::from(sample_rate) / u128::from(time_base.denom.get())) as u64
}

fn ticks(frames: u64, time_base: TimeBase, sample_rate: u32) -> u64 {
    (u128::from(frames) * u128::from(time_base.denom.get()) / (u128::from(time_base.numer.get()) * u128::from(sample_rate))) as u64
}

/// One channel goes to both ears. More than two are folded down, quieter so
/// that nothing clips.
fn mix_to_stereo(samples: &[f32], channels: &Channels, stereo: &mut Vec<f32>) {
    match channels.count() {
        0 => {}
        1 => stereo.extend(samples.iter().flat_map(|s| [*s, *s])),
        2 => stereo.extend_from_slice(samples),
        count => {
            const BOTH_EARS: f32 = std::f32::consts::FRAC_1_SQRT_2;
            let left = Position::FRONT_LEFT | Position::REAR_LEFT | Position::SIDE_LEFT | Position::FRONT_LEFT_CENTER;
            let right = Position::FRONT_RIGHT | Position::REAR_RIGHT | Position::SIDE_RIGHT | Position::FRONT_RIGHT_CENTER;
            let mut gains = vec![(BOTH_EARS, BOTH_EARS); count];
            if let Channels::Positioned(positions) = channels {
                for (gain, position) in gains.iter_mut().zip(positions.iter()) {
                    *gain = match position {
                        p if left.contains(p) => (1., 0.),
                        p if right.contains(p) => (0., 1.),
                        Position::LFE1 | Position::LFE2 => (0., 0.),
                        _ => (BOTH_EARS, BOTH_EARS),
                    };
                }
            }
            let loudest = gains.iter().map(|g| g.0).sum::<f32>().max(gains.iter().map(|g| g.1).sum()).max(1.);
            for frame in samples.chunks_exact(count) {
                let (l, r) = frame.iter().zip(&gains).fold((0., 0.), |(l, r), (s, g)| (l + s * g.0, r + s * g.1));
                stereo.extend([l / loudest, r / loudest]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_channel_reaches_the_right_ear() {
        let mixed = |samples: &[f32], channels| {
            let mut stereo = Vec::new();
            mix_to_stereo(samples, &Channels::Positioned(channels), &mut stereo);
            stereo
        };
        assert_eq!(mixed(&[0.5, -0.5], Position::FRONT_LEFT), [0.5, 0.5, -0.5, -0.5]);
        let surround = Position::FRONT_LEFT | Position::FRONT_RIGHT | Position::FRONT_CENTER | Position::LFE1 | Position::REAR_LEFT | Position::REAR_RIGHT;
        let all_on = mixed(&[1.; 6], surround);
        assert!(all_on.iter().all(|s| (0.99..=1.0001).contains(s)), "{all_on:?}");
        let left_only = mixed(&[1., 0., 0., 0., 0., 0.], surround);
        assert!(left_only[0] > 0.3 && left_only[1] == 0.);
    }

    /// Half its sound would be missing, and nothing would say so
    #[test]
    fn he_aac_is_told_apart() {
        let aac = |profile, config: &[u8]| {
            let mut codec = AudioCodecParameters::new();
            codec.for_codec(CODEC_ID_AAC).with_extra_data(config.into());
            if let Some(profile) = profile {
                codec.with_profile(profile);
            }
            codec
        };
        assert!(!is_he_aac(&aac(Some(profiles::CODEC_PROFILE_AAC_LC), &[0x12, 0x10])));
        assert!(is_he_aac(&aac(Some(profiles::CODEC_PROFILE_AAC_HE), &[0x2b, 0x92, 0x08])));
        assert!(is_he_aac(&aac(Some(profiles::CODEC_PROFILE_AAC_LC), &[0x13, 0x90, 0x56, 0xe5, 0xa5, 0x48])));
    }
}
