//! Finding the file a `spotify:local:<artist>:<album>:<title>:<seconds>` URI
//! means. The URI carries tags and a length, never a path, so this Mac has
//! to have the file and the match is by tags.
//!
//! librespot's player looks a local URI up in an index of its own, by the
//! whole string. Spotify's string can differ from librespot's for the same
//! file (escapes, rounding), so the match is made here, and the player is
//! then given librespot's string for the file.

use anyhow::{anyhow, Context, Result};
use markify_core::api::metadata::local_track;
use std::path::{Path, PathBuf};
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::{MetadataOptions, StandardTagKey, Tag};
use symphonia::core::probe::Hint;
use unicode_normalization::UnicodeNormalization;

/// What librespot-playback 0.8.0's own index opens (`local_file.rs`)
const INDEXED_BY_LIBRESPOT: [&str; 4] = ["mp3", "mp4", "m4p", "flac"];
/// Audio it leaves out; reported, so a missing match explains itself
const NOT_INDEXED: [&str; 6] = ["m4a", "aac", "wav", "aiff", "ogg", "opus"];
/// How far the two lengths may be apart: whole seconds, rounded or cut off,
/// and MP3 lengths are often estimates
const LENGTH_TOLERANCE_S: u64 = 2;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MusicFile {
    pub path: PathBuf,
    /// librespot's URI for it, which is the key in librespot's index
    pub librespot_uri: String,
    pub artist: String,
    pub album: String,
    pub title: String,
    pub seconds: u64,
    /// Why librespot's player can't play it, though its index has it
    pub unplayable: Option<String>,
}

/// Where Spotify's URI and the file's tags part
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Difference {
    /// "artist", "album", "title", "length" or "escaping"
    pub part: &'static str,
    /// With both versions, so it has names in it
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileMatch<'a> {
    /// Spotify's URI is librespot's, to the letter
    Exact(&'a MusicFile),
    /// The same song by its tags; `differences` says where the URIs part
    ByTags { file: &'a MusicFile, differences: Vec<Difference> },
    /// Several files fit; the probe doesn't guess
    Ambiguous(Vec<&'a MusicFile>),
    Missing,
    NotALocalUri,
}

impl<'a> FileMatch<'a> {
    /// The one file it means
    pub fn file(&self) -> Option<&'a MusicFile> {
        match self {
            FileMatch::Exact(file) | FileMatch::ByTags { file, .. } => Some(file),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct MusicFolder {
    pub root: PathBuf,
    pub files: Vec<MusicFile>,
    /// Audio that can't be played this way, and why
    pub left_out: Vec<(PathBuf, String)>,
}

impl MusicFolder {
    /// Reads every file's tags under `root`; changes nothing
    pub fn read(root: &Path) -> Result<MusicFolder> {
        if !root.is_dir() {
            return Err(anyhow!("{} isn't a folder", root.display()));
        }
        let mut folder = MusicFolder { root: root.to_path_buf(), ..Default::default() };
        folder.visit(root).with_context(|| {
            format!("reading {} (macOS may be blocking Terminal: System Settings, Privacy & Security, Files and Folders)", root.display())
        })?;
        folder.files.sort_by(|a, b| a.path.cmp(&b.path));
        folder.left_out.sort();
        Ok(folder)
    }

    fn visit(&mut self, dir: &Path) -> std::io::Result<()> {
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            let extension = path.extension().and_then(|e| e.to_str()).unwrap_or_default().to_lowercase();
            // No link is followed, to a folder or a file: it could lead out
            // of the chosen folder, or round in circles
            if entry.file_type()?.is_symlink() {
                if extension.is_empty() || INDEXED_BY_LIBRESPOT.contains(&extension.as_str()) {
                    self.left_out.push((path, "it's a link; choose the folder it leads to instead".into()));
                }
                continue;
            }
            if entry.file_type()?.is_dir() {
                if let Err(e) = self.visit(&path) {
                    self.left_out.push((path, format!("the folder can't be read: {e}")));
                }
                continue;
            }
            if INDEXED_BY_LIBRESPOT.contains(&extension.as_str()) {
                // A damaged file can crash the tag reader; it shouldn't end the run
                let read = std::panic::catch_unwind(|| read_file(&path, &extension)).unwrap_or_else(|_| Err(anyhow!("reading it crashed the tag reader")));
                match read {
                    Ok(file) => self.files.push(file),
                    Err(e) => self.left_out.push((path, format!("{e:#}"))),
                }
            } else if NOT_INDEXED.contains(&extension.as_str()) {
                self.left_out.push((path, format!("librespot doesn't index .{extension} files")));
            }
        }
        Ok(())
    }

    pub fn find(&self, spotify_uri: &str) -> FileMatch<'_> {
        // Markify's own reading of a local URI
        let Some(wanted) = local_track(spotify_uri) else { return FileMatch::NotALocalUri };
        let exact: Vec<&MusicFile> = self.files.iter().filter(|f| f.librespot_uri == spotify_uri).collect();
        match exact.as_slice() {
            [] => {}
            [file] => return FileMatch::Exact(file),
            _ => return FileMatch::Ambiguous(exact),
        }

        let artist = wanted.artist_names();
        let seconds = wanted.duration_ms / 1000;
        let fits: Vec<&MusicFile> = self
            .files
            .iter()
            .filter(|f| {
                same_text(&f.title, &wanted.name)
                    && shares_an_artist(&f.artist, &artist)
                    && same_text_or_untagged(&f.album, &wanted.album.name)
                    && f.seconds.abs_diff(seconds) <= LENGTH_TOLERANCE_S
            })
            .collect();
        match fits.as_slice() {
            [] => FileMatch::Missing,
            [file] => {
                let mut differences = Vec::new();
                for (part, theirs, ours) in
                    [("artist", &artist, &file.artist), ("album", &wanted.album.name, &file.album), ("title", &wanted.name, &file.title)]
                {
                    if theirs != ours {
                        differences.push(Difference { part, detail: format!("{part}: Spotify has {theirs:?}, the file {ours:?}") });
                    }
                }
                if seconds != file.seconds {
                    differences.push(Difference { part: "length", detail: format!("length: Spotify has {seconds} s, the file {} s", file.seconds) });
                }
                if differences.is_empty() {
                    differences.push(Difference { part: "escaping", detail: "only the escaping".into() });
                }
                FileMatch::ByTags { file, differences }
            }
            _ => FileMatch::Ambiguous(fits),
        }
    }

    /// For a missing match: the files with that title, and what's wrong with them
    pub fn same_title(&self, spotify_uri: &str) -> Vec<String> {
        let Some(wanted) = local_track(spotify_uri) else { return Vec::new() };
        let same = self.files.iter().filter(|f| same_text(&f.title, &wanted.name));
        same.take(3).map(|f| format!("{} has the title, but is by {:?}, on {:?}, {} s long", f.path.display(), f.artist, f.album, f.seconds)).collect()
    }
}

/// Files with several artists: Spotify may name one, or all in one string
fn shares_an_artist(a: &str, b: &str) -> bool {
    let names = |s: &str| s.split([',', ';', '/', '&']).map(str::to_string).filter(|n| !n.trim().is_empty()).collect::<Vec<_>>();
    same_text_or_untagged(a, b) || names(a).iter().any(|a| names(b).iter().any(|b| same_text(a, b)))
}

/// Equal but for case, spacing and how accents are composed
fn same_text(a: &str, b: &str) -> bool {
    let plain = |s: &str| s.nfc().collect::<String>().to_lowercase().split_whitespace().collect::<Vec<_>>().join(" ");
    plain(a) == plain(b)
}

fn same_text_or_untagged(a: &str, b: &str) -> bool {
    a.trim().is_empty() || b.trim().is_empty() || same_text(a, b)
}

/// The same reading as librespot's `get_uri_from_file`, so `librespot_uri`
/// is the key its index holds (the offline test plays through it)
fn read_file(path: &Path, extension: &str) -> Result<MusicFile> {
    let stream = MediaSourceStream::new(Box::new(std::fs::File::open(path)?), Default::default());
    let mut hint = Hint::new();
    hint.with_extension(extension);
    let mut probed = symphonia::default::get_probe()
        .format(&hint, stream, &FormatOptions::default(), &MetadataOptions::default())
        .map_err(|e| anyhow!("its audio can't be read: {e}"))?;
    let tags: Vec<Tag> = {
        let mut metadata = probed.format.metadata();
        if metadata.current().is_none() {
            if let Some(before_the_audio) = probed.metadata.get() {
                metadata = before_the_audio;
            }
        }
        metadata.skip_to_latest();
        metadata.current().map(|m| m.tags().to_vec()).ok_or_else(|| anyhow!("it has no tags, and librespot indexes by tags"))?
    };
    let all = |key: StandardTagKey| tags.iter().filter(move |t| t.std_key == Some(key)).map(|t| t.value.to_string());
    // librespot takes the last of each
    let tag = |key: StandardTagKey| all(key).next_back().unwrap_or_default();
    let audio = &probed.format.default_track().ok_or_else(|| anyhow!("it has no audio"))?.codec_params;
    let (Some(time_base), Some(frames)) = (audio.time_base, audio.n_frames) else { return Err(anyhow!("its length can't be read")) };
    let seconds = time_base.calc_time(frames).seconds;
    if seconds == 0 {
        // librespot divides the file's size by it
        return Err(anyhow!("it's shorter than a second, which crashes librespot's player"));
    }
    // librespot's decoder refuses anything else (`symphonia_decoder.rs`)
    let channels = audio.channels.map_or(0, |c| c.count());
    let rate = audio.sample_rate.unwrap_or(0);
    let unplayable = (rate != librespot_playback::SAMPLE_RATE || channels != usize::from(librespot_playback::NUM_CHANNELS))
        .then(|| format!("it's {rate} Hz with {channels} channel(s); librespot's player takes only 44100 Hz stereo"));
    let (artist, album, title) = (tag(StandardTagKey::Artist), tag(StandardTagKey::Album), tag(StandardTagKey::TrackTitle));
    let escaped = |s: &str| form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>();
    Ok(MusicFile {
        path: path.to_path_buf(),
        librespot_uri: format!("spotify:local:{}:{}:{}:{seconds}", escaped(&artist), escaped(&album), escaped(&title)),
        artist: all(StandardTagKey::Artist).collect::<Vec<_>>().join("; "),
        album,
        title,
        seconds,
        unplayable,
    })
}
