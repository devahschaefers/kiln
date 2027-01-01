//! Every kind of file, made up here: read, found, decoded, sought and played.

use markify_local_files::audio_file::AudioFile;
use markify_local_files::music_folder::{FileMatch, MusicFolder};
use markify_local_files::player::{LocalPlayer, PlayerEvent, StereoOutput};
use markify_local_files::silence::Silence;
use markify_local_files::synthetic::{write_m4a, write_m4a_of, write_mp3, write_mp3_with_cover, write_wav, Ears, SongTags};
use markify_local_files::verification::verify;
use std::path::Path;
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Two tones that glide, 3 s at 96 kbit/s: made for this test with
/// `afconvert`, from numbers
const CHIRP: &[u8] = include_bytes!("fixtures/chirp.aac");
/// Which of its frames are the tones; the encoder put 2112 before them
const CHIRP_MUSIC: std::ops::Range<u64> = 2112..2112 + 3 * 44_100;

fn tags(title: &str) -> Option<SongTags<'_>> {
    Some(SongTags { artist: "The Fixtures", album: "Home Tape", title })
}

/// The AAC packets in an ADTS stream
fn packets(mut adts: &[u8]) -> Vec<&[u8]> {
    let mut packets = Vec::new();
    while adts.len() > 7 {
        let length = usize::from(adts[3] & 3) << 11 | usize::from(adts[4]) << 3 | usize::from(adts[5]) >> 5;
        packets.push(&adts[7..length]);
        adts = &adts[length..];
    }
    packets
}

/// `afconvert` marks its stream MPEG-2; most others, and the reader here, go
/// by MPEG-4. The sound is the same.
fn as_mpeg_4(adts: &[u8]) -> Vec<u8> {
    packets(adts).iter().flat_map(|packet| {
        let header = &adts[packet.as_ptr() as usize - adts.as_ptr() as usize - 7..][..7];
        [&[header[0], header[1] & !8], &header[2..], packet].concat()
    }).collect()
}

fn is_close(a: Duration, seconds: f64, by: f64) -> bool {
    (a.as_secs_f64() - seconds).abs() <= by
}

#[test]
fn every_kind_of_file_is_named_found_decoded_and_sought() {
    let dir = tempfile::tempdir().unwrap();
    let at = |name: &str| dir.path().join(name);
    write_mp3(&at("stereo.mp3"), tags("Stereo"), 4., 44_100, Ears::Stereo);
    write_mp3(&at("mono.mp3"), tags("Mono"), 4., 44_100, Ears::Mono);
    write_mp3(&at("48k.mp3"), tags("Mono, 48k"), 4., 48_000, Ears::Mono);
    write_m4a(&at("silent.m4a"), tags("Café 一"), 4., 44_100);
    write_m4a(&at("48k.m4a"), tags("M4A, 48k"), 4., 48_000);
    write_m4a_of(&at("chirp.m4a"), tags("Chirp"), &packets(CHIRP), 44_100, Some(CHIRP_MUSIC));
    std::fs::write(at("bare.aac"), as_mpeg_4(CHIRP)).unwrap();
    write_wav(&at("48k.wav"), 48_000 * 4, 48_000, |i| ((i % 20_000) as i16, -((i % 7_000) as i16)));
    write_mp3(&at("less than a second.mp3"), tags("Short"), 0.4, 44_100, Ears::Stereo);

    let music = MusicFolder::read(dir.path()).unwrap();
    assert_eq!(music.left_out, []);
    assert_eq!(music.files.len(), 9);
    for file in &music.files {
        let name = file.path.file_name().unwrap().to_str().unwrap();
        let verified = verify(&music, file).unwrap_or_else(|e| panic!("{name}: {e:#}"));
        assert_eq!(verified.sample_rate, if name.starts_with("48k") { 48_000 } else { 44_100 }, "{name}");
        assert_eq!(verified.is_silent, !["48k.wav", "bare.aac", "chirp.m4a"].contains(&name), "{name}");
        let seconds = match name {
            "bare.aac" | "chirp.m4a" => 3.,
            "less than a second.mp3" => 0.4,
            _ => 4.,
        };
        assert!(is_close(verified.decoded, seconds, 0.1), "{name}: {:?}", verified.decoded);
    }
    let titles: Vec<&str> = music.files.iter().map(|f| f.title.as_str()).collect();
    assert!(titles.contains(&"Café 一") && titles.contains(&"bare"), "{titles:?}");
}

/// Like Spotify, which shows such a file by its name
#[test]
fn a_file_without_tags_goes_by_its_own_name() {
    let dir = tempfile::tempdir().unwrap();
    write_mp3(&dir.path().join("My Demo.mp3"), None, 3., 44_100, Ears::Stereo);
    let music = MusicFolder::read(dir.path()).unwrap();
    let file = &music.files[0];
    assert_eq!((file.title.as_str(), file.artist.as_str(), file.has_title_tag), ("My Demo", "", false));
    assert_eq!(music.find("spotify:local:::My+Demo:3"), FileMatch::Exact(file));
}

#[test]
fn what_cant_be_played_says_why() {
    let dir = tempfile::tempdir().unwrap();
    for (name, bytes) in [("broken.m4a", &b"not music"[..]), ("song.opus", b""), ("cover.jpg", b"")] {
        std::fs::write(dir.path().join(name), bytes).unwrap();
    }
    let music = MusicFolder::read(dir.path()).unwrap();
    assert!(music.files.is_empty());
    let left_out: Vec<_> = music.left_out.iter().map(|(path, _)| path.file_name().unwrap().to_str().unwrap()).collect();
    assert_eq!(left_out, ["broken.m4a", "song.opus"]);
}

/// The check has to be able to fail
#[test]
fn a_file_cut_short_doesnt_pass() {
    let dir = tempfile::tempdir().unwrap();
    let whole = write_wav(&dir.path().join("cut.wav"), 44_100 * 3, 44_100, |i| (i as i16, 0));
    let bytes = std::fs::read(&whole).unwrap();
    std::fs::write(&whole, &bytes[..bytes.len() / 2]).unwrap();
    let music = MusicFolder::read(dir.path()).unwrap();
    let why = verify(&music, &music.files[0]).unwrap_err().to_string();
    assert!(why.contains("frames came out of it"), "{why}");
}

/// Keeps what it's given
struct Recording {
    silence: Silence,
    rate: Arc<Mutex<u32>>,
    samples: Arc<Mutex<Vec<f32>>>,
}

impl StereoOutput for Recording {
    fn begin(&mut self, sample_rate: u32) -> anyhow::Result<()> {
        *self.rate.lock().unwrap() = sample_rate;
        self.silence.begin(sample_rate)
    }
    fn write(&mut self, samples: &[f32]) -> anyhow::Result<()> {
        self.samples.lock().unwrap().extend_from_slice(samples);
        self.silence.write(samples)
    }
    fn unheard(&self) -> Duration {
        self.silence.unheard()
    }
    fn discard(&mut self) {
        self.silence.discard();
    }
}

type Played = (LocalPlayer, Receiver<PlayerEvent>, Arc<Mutex<u32>>, Arc<Mutex<Vec<f32>>>);

fn play(path: &Path, from: Duration, paused: bool) -> Played {
    let (told, events) = channel();
    let (rate, samples) = (Arc::default(), Arc::default());
    let output = Recording { silence: Silence::default(), rate: Arc::clone(&rate), samples: Arc::clone(&samples) };
    let player = LocalPlayer::start(path, from, paused, || output, move |event| drop(told.send(event))).unwrap();
    (player, events, rate, samples)
}

/// In real time, at the file's own 48 kHz: the sample numbers are in the
/// sound, so what was heard shows where in the file it came from
#[test]
fn it_pauses_resumes_seeks_and_ends_in_time() {
    let dir = tempfile::tempdir().unwrap();
    let path = write_wav(&dir.path().join("ramp.wav"), 48_000 * 3, 48_000, |i| ((i / 10) as i16, 0));
    let ms = Duration::from_millis;
    let next = |events: &Receiver<PlayerEvent>| events.recv_timeout(Duration::from_secs(10)).unwrap();
    let sample_at = |seconds: f64| (seconds * 4_800.) as f32 / 32_768.;

    let (player, events, rate, samples) = play(&path, ms(500), false);
    assert_eq!(next(&events), PlayerEvent::Playing { position: ms(500) });
    assert_eq!(*rate.lock().unwrap(), 48_000);
    std::thread::sleep(ms(400));
    player.pause();
    let PlayerEvent::Paused { position: paused_at } = next(&events) else { panic!() };
    // Real time passed, and what was only buffered isn't counted
    assert!(paused_at > ms(800) && paused_at < ms(2_000), "{paused_at:?}");
    assert!((samples.lock().unwrap()[0] - sample_at(0.5)).abs() < 1e-3);

    samples.lock().unwrap().clear();
    std::thread::sleep(ms(100));
    assert_eq!((player.position(), samples.lock().unwrap().len()), (paused_at, 0), "a pause holds still");
    player.resume();
    assert_eq!(next(&events), PlayerEvent::Playing { position: paused_at });
    std::thread::sleep(ms(50));
    let resumed_with = samples.lock().unwrap()[0];
    assert!((resumed_with - sample_at(paused_at.as_secs_f64())).abs() < 1e-3, "nothing is skipped or played twice");

    player.seek(ms(2_500));
    assert_eq!(next(&events), PlayerEvent::Playing { position: ms(2_500) });
    let sought = Instant::now();
    assert_eq!(next(&events), PlayerEvent::Ended);
    assert!(sought.elapsed() >= ms(400), "it ends when it was heard, not when it was decoded: {:?}", sought.elapsed());
    assert_eq!(player.position(), ms(3_000));
}

#[test]
fn a_dropped_player_stops_at_once_and_says_nothing_more() {
    let dir = tempfile::tempdir().unwrap();
    let path = write_m4a(&dir.path().join("long.m4a"), None, 600., 44_100);
    let (player, events, ..) = play(&path, Duration::ZERO, false);
    let asked = Instant::now();
    drop(player);
    assert!(asked.elapsed() < Duration::from_secs(2));
    assert!(matches!(events.recv(), Ok(PlayerEvent::Playing { .. })));
    assert!(events.recv().is_err());
}

/// An MP3 frame whose first channel fills it to the last bit, with nothing
/// for the others. Symphonia 0.5 dropped those, sound and all; encoders make
/// them at 320 kbit/s.
#[test]
fn a_frame_full_to_the_last_bit_isnt_damaged() {
    const FRAME: usize = 417;
    const HEADERS: usize = 36;
    let dir = tempfile::tempdir().unwrap();
    let path = write_mp3(&dir.path().join("full.mp3"), None, 3., 44_100, Ears::Stereo);
    let mut bytes = std::fs::read(&path).unwrap();
    let bits = (FRAME - HEADERS) * 8;
    for frame in bytes.as_chunks_mut::<FRAME>().0 {
        // The first channel's length is bits 20 to 31 of the side info
        frame[6] = (bits >> 8) as u8;
        frame[7] = bits as u8;
        // Ones are zeros, in the code this channel uses
        frame[HEADERS..].fill(0xff);
    }
    std::fs::write(&path, bytes).unwrap();
    let music = MusicFolder::read(dir.path()).unwrap();
    verify(&music, &music.files[0]).unwrap();
}

/// By iTunes's note in the file. The tones are known, so it's plain which
/// frame came out first.
#[test]
fn an_m4a_starts_with_its_music() {
    let dir = tempfile::tempdir().unwrap();
    let path = write_m4a_of(&dir.path().join("chirp.m4a"), tags("Chirp"), &packets(CHIRP), 44_100, Some(CHIRP_MUSIC));
    let mut file = AudioFile::open(&path).unwrap();
    assert_eq!(file.length(), Duration::from_secs(3));
    for from in [0u32, 44_100] {
        file.seek(Duration::from_secs_f64(f64::from(from) / 44_100.)).unwrap();
        let samples = file.next_samples().unwrap().unwrap();
        let furthest = samples.chunks(2).take(400).enumerate().map(|(i, frame)| {
            let t = (f64::from(from) + i as f64) / 44_100.;
            let tone = 9000. / 32_768. * (std::f64::consts::TAU * (200. * t + 400. * t * t)).sin();
            (f64::from(frame[0]) - tone).abs()
        });
        assert!(furthest.fold(0., f64::max) < 0.05, "from {from}");
    }
}

/// Without a Xing header the length is a guess from the first frames, here
/// far too short. All of the song has to be reachable.
#[test]
fn a_varying_bitrate_doesnt_shorten_a_song() {
    let dir = tempfile::tempdir().unwrap();
    let frames = |bitrate_bits: u8, size: usize, count: usize| {
        let mut frame = vec![0u8; size];
        frame[..4].copy_from_slice(&[0xff, 0xfb, bitrate_bits, 0]);
        frame.repeat(count)
    };
    // 320 kbit/s, then 32
    std::fs::write(dir.path().join("varying.mp3"), [frames(0xe0, 1044, 200), frames(0x10, 104, 800)].concat()).unwrap();
    let music = MusicFolder::read(dir.path()).unwrap();
    let verified = verify(&music, &music.files[0]).unwrap();
    assert!(is_close(verified.decoded, 1000. * 1152. / 44_100., 0.001), "{verified:?}");
}

#[test]
fn a_cover_in_the_tags_is_found() {
    use markify_local_files::audio_file::embedded_picture;
    let dir = tempfile::tempdir().unwrap();
    let tags = || Some(SongTags { artist: "A", album: "B", title: "C" });
    let with = write_mp3_with_cover(&dir.path().join("with.mp3"), tags(), 1., 44_100, Ears::Stereo, Some(b"\x89PNG made up"));
    let without = write_mp3(&dir.path().join("without.mp3"), tags(), 1., 44_100, Ears::Stereo);
    assert_eq!(embedded_picture(&with).unwrap().as_deref(), Some(&b"\x89PNG made up"[..]));
    assert!(embedded_picture(&without).unwrap().is_none());
    assert_eq!(MusicFolder::read(dir.path()).unwrap().files.len(), 2, "the picture is no part of the sound");
}
