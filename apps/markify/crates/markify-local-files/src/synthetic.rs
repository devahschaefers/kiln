//! Made-up music files for tests and simulations. Nothing here is anyone's.

use std::ops::Range;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Default)]
pub struct SongTags<'a> {
    pub artist: &'a str,
    pub album: &'a str,
    pub title: &'a str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ears {
    Mono,
    Stereo,
}

/// A silent MP3: ID3v2.4 tags, then 128 kbit/s MPEG-1 Layer III frames whose
/// side info is all zeros, and no Xing header
pub fn write_mp3(path: &Path, tags: Option<SongTags>, seconds: f64, sample_rate: u32, ears: Ears) -> PathBuf {
    write_mp3_with_cover(path, tags, seconds, sample_rate, ears, None)
}

/// `cover` is a PNG file's bytes
pub fn write_mp3_with_cover(path: &Path, tags: Option<SongTags>, seconds: f64, sample_rate: u32, ears: Ears, cover: Option<&[u8]>) -> PathBuf {
    let mut bytes = Vec::new();
    if let Some(tags) = tags {
        let mut frames = Vec::new();
        for (id, text) in [("TPE1", tags.artist), ("TALB", tags.album), ("TIT2", tags.title)] {
            if text.is_empty() {
                continue;
            }
            frames.extend(id.as_bytes());
            frames.extend(synchsafe(text.len() as u32 + 1));
            frames.extend([0, 0, 3]); // flags, then "UTF-8"
            frames.extend(text.as_bytes());
        }
        if let Some(png) = cover {
            // Encoding, type, "front cover", no description
            let head = b"\x03image/png\x00\x03\x00";
            frames.extend(b"APIC");
            frames.extend(synchsafe((head.len() + png.len()) as u32));
            frames.extend([0, 0]);
            frames.extend(head);
            frames.extend(png);
        }
        bytes.extend(b"ID3\x04\x00\x00");
        bytes.extend(synchsafe(frames.len() as u32));
        bytes.extend(frames);
    }
    let rate_bits = match sample_rate {
        44_100 => 0,
        48_000 => 0b0100,
        _ => panic!("no MP3 fixture at {sample_rate} Hz"),
    };
    let mut frame = vec![0u8; (144 * 128_000 / sample_rate) as usize];
    frame[..4].copy_from_slice(&[0xff, 0xfb, 0x90 | rate_bits, if ears == Ears::Mono { 0xc0 } else { 0 }]);
    for _ in 0..(seconds * f64::from(sample_rate) / 1152.).ceil() as usize {
        bytes.extend(&frame);
    }
    write(path, bytes)
}

fn synchsafe(n: u32) -> [u8; 4] {
    [(n >> 21) as u8 & 0x7f, (n >> 14) as u8 & 0x7f, (n >> 7) as u8 & 0x7f, n as u8 & 0x7f]
}

/// 16-bit stereo, untagged. `sample` gives left and right for each frame.
pub fn write_wav(path: &Path, frames: u32, sample_rate: u32, sample: impl Fn(u32) -> (i16, i16)) -> PathBuf {
    let mut bytes = b"RIFF".to_vec();
    bytes.extend((36 + frames * 4).to_le_bytes());
    bytes.extend(b"WAVEfmt \x10\0\0\0\x01\0\x02\0");
    bytes.extend(sample_rate.to_le_bytes());
    bytes.extend((sample_rate * 4).to_le_bytes());
    bytes.extend(b"\x04\0\x10\0data");
    bytes.extend((frames * 4).to_le_bytes());
    for (left, right) in (0..frames).map(sample) {
        bytes.extend(left.to_le_bytes());
        bytes.extend(right.to_le_bytes());
    }
    write(path, bytes)
}

/// A silent stereo M4A
pub fn write_m4a(path: &Path, tags: Option<SongTags>, seconds: f64, sample_rate: u32) -> PathBuf {
    const SILENT_PACKET: &[u8] = &[0x21, 0x10, 0x04, 0x60, 0x8c, 0x1c];
    let packets = vec![SILENT_PACKET; (seconds * f64::from(sample_rate) / 1024.).ceil() as usize];
    write_m4a_of(path, tags, &packets, sample_rate, None)
}

/// An M4A holding these stereo AAC-LC packets, tagged as iTunes does it.
/// `music` is the part of their frames that is music, if iTunes is to say so.
pub fn write_m4a_of(path: &Path, tags: Option<SongTags>, packets: &[&[u8]], sample_rate: u32, music: Option<Range<u64>>) -> PathBuf {
    let rate_index: u16 = match sample_rate {
        44_100 => 4,
        48_000 => 3,
        _ => panic!("no M4A fixture at {sample_rate} Hz"),
    };
    let count = (packets.len() as u32).to_be_bytes();
    let ticks = (packets.len() as u32 * 1024).to_be_bytes();
    let rate = sample_rate.to_be_bytes();
    const ZERO: [u8; 4] = [0; 4];
    const ONE: [u8; 4] = [0, 0, 0, 1];
    const NO_ROTATION: [u32; 9] = [0x1_0000, 0, 0, 0, 0x1_0000, 0, 0, 0, 0x4000_0000];
    let matrix: Vec<u8> = NO_ROTATION.iter().flat_map(|n| n.to_be_bytes()).collect();

    let file_type = atom(b"ftyp", &[b"M4A ", &ZERO, b"M4A mp42isom"]);
    let sound = atom(b"mdat", packets);
    let sound_at = (file_type.len() as u32 + 8).to_be_bytes();

    // AAC-LC, the rate's number, two channels
    let config = (2u16 << 11 | rate_index << 7 | 2 << 3).to_be_bytes();
    let decoder = [&[0x04, 17, 0x40, 0x15][..], &[0; 11], &[0x05, 2], &config].concat();
    let stream = [&[0x03, 3 + 19 + 3, 0, 0, 0][..], &decoder, &[0x06, 1, 2]].concat();
    let sample_entry = atom(
        b"mp4a",
        &[&[0; 6], &[0, 1], &[0; 8], &[0, 2, 0, 16], &ZERO, &(sample_rate as u16).to_be_bytes(), &[0, 0], &atom(b"esds", &[&ZERO, &stream])],
    );
    let sizes: Vec<u8> = packets.iter().flat_map(|p| (p.len() as u32).to_be_bytes()).collect();
    let table = atom(
        b"stbl",
        &[
            &atom(b"stsd", &[&ZERO, &ONE, &sample_entry]),
            &atom(b"stts", &[&ZERO, &ONE, &count, &1024u32.to_be_bytes()]),
            &atom(b"stsc", &[&ZERO, &ONE, &ONE, &count, &ONE]),
            &atom(b"stsz", &[&ZERO, &ZERO, &count, &sizes]),
            &atom(b"stco", &[&ZERO, &ONE, &sound_at]),
        ],
    );
    let data_is_here = atom(b"dinf", &[&atom(b"dref", &[&ZERO, &ONE, &atom(b"url ", &[&ONE])])]);
    let media = atom(
        b"mdia",
        &[
            &atom(b"mdhd", &[&ZERO, &ZERO, &ZERO, &rate, &ticks, &[0x55, 0xc4, 0, 0]]),
            &atom(b"hdlr", &[&ZERO, &ZERO, b"soun", &[0; 13]]),
            &atom(b"minf", &[&atom(b"smhd", &[&ZERO, &ZERO]), &data_is_here, &table]),
        ],
    );
    let track_header = atom(b"tkhd", &[&[0, 0, 0, 7], &ZERO, &ZERO, &ONE, &ZERO, &ticks, &[0; 12], &[1, 0, 0, 0], &matrix, &ZERO, &ZERO]);
    let movie_header = atom(b"mvhd", &[&ZERO, &ZERO, &ZERO, &rate, &ticks, &[0, 1, 0, 0, 1, 0], &[0; 10], &matrix, &[0; 24], &[0, 0, 0, 2]]);
    let mut movie = [movie_header, atom(b"trak", &[&track_header, &media])].concat();
    if let Some(tags) = tags {
        let mut entries: Vec<u8> = [(b"\xa9ART", tags.artist), (b"\xa9alb", tags.album), (b"\xa9nam", tags.title)]
            .into_iter()
            .filter(|(_, text)| !text.is_empty())
            .flat_map(|(name, text)| atom(name, &[&atom(b"data", &[&ONE, &ZERO, text.as_bytes()])]))
            .collect();
        if let Some(music) = music {
            let padding = packets.len() as u64 * 1024 - music.end;
            let note = format!(" 00000000 {:08X} {padding:08X} {:016X} 00000000", music.start, music.end - music.start);
            let named = [atom(b"mean", &[&ZERO, b"com.apple.iTunes"]), atom(b"name", &[&ZERO, b"iTunSMPB"])].concat();
            entries.extend(atom(b"----", &[&named, &atom(b"data", &[&ONE, &ZERO, note.as_bytes()])]));
        }
        let handler = atom(b"hdlr", &[&ZERO, &ZERO, b"mdirappl", &[0; 9]]);
        movie.extend(atom(b"udta", &[&atom(b"meta", &[&ZERO, &handler, &atom(b"ilst", &[&entries])])]));
    }
    write(path, [file_type, sound, atom(b"moov", &[&movie])].concat())
}

fn atom(name: &[u8; 4], parts: &[&[u8]]) -> Vec<u8> {
    let content = parts.concat();
    [&(content.len() as u32 + 8).to_be_bytes()[..], name, &content].concat()
}

fn write(path: &Path, bytes: Vec<u8>) -> PathBuf {
    std::fs::create_dir_all(path.parent().expect("a file in a folder")).unwrap();
    std::fs::write(path, bytes).unwrap();
    path.to_path_buf()
}
