//! The music files under a folder, and the one that a `spotify:local:` URI
//! means. The URI carries tags and a length, never a path, so this Mac has
//! to have the file and the match is by tags.

use crate::audio_file::AudioFile;
use crate::song_uri::LocalSongUri;
use anyhow::{anyhow, Context, Result};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;
use unicode_normalization::UnicodeNormalization;

const READABLE: [&str; 13] = ["mp3", "m4a", "m4b", "m4p", "mp4", "aac", "flac", "ogg", "oga", "wav", "aiff", "aif", "aifc"];
/// Music it can't decode; reported, so a missing match explains itself
const UNREADABLE: [&str; 5] = ["opus", "wma", "ape", "wv", "dsf"];
/// How far the two lengths may be apart: whole seconds, rounded or cut off,
/// and Spotify's may be an estimate
const LENGTH_TOLERANCE_S: u64 = 2;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MusicFile {
    pub path: PathBuf,
    /// The URI Spotify should have for it, spelled as librespot would
    pub uri: String,
    /// Several are joined with "; "
    pub artist: String,
    pub album: String,
    /// The file's own name if it has no title tag, as Spotify shows it
    pub title: String,
    pub has_title_tag: bool,
    pub length: Duration,
}

impl MusicFile {
    /// Finds out that it can be decoded, too, not only what it's called
    fn read(path: &Path) -> Result<MusicFile> {
        let mut audio = AudioFile::open(path)?;
        audio.next_samples()?.ok_or_else(|| anyhow!("there's no sound in it"))?;
        let tags = std::mem::take(&mut audio.tags);
        let file_name = || path.file_stem().unwrap_or_default().to_string_lossy().nfc().collect::<String>();
        let has_title_tag = tags.title.is_some();
        let (title, album) = (tags.title.unwrap_or_else(file_name), tags.album.unwrap_or_default());
        let length = audio.length();
        let uri = LocalSongUri {
            // librespot takes the last
            artist: tags.artists.last().cloned().unwrap_or_default(),
            album: album.clone(),
            title: title.clone(),
            seconds: length.as_secs(),
        };
        Ok(MusicFile { path: path.to_path_buf(), uri: uri.to_string(), artist: tags.artists.join("; "), album, title, has_title_tag, length })
    }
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
    /// Spotify's URI is the file's, to the letter
    Exact(&'a MusicFile),
    /// The same song by its tags; `differences` says where the URIs part
    ByTags { file: &'a MusicFile, differences: Vec<Difference> },
    /// Several files fit, and nothing here guesses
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
    /// Music that can't be played, and why
    pub left_out: Vec<(PathBuf, String)>,
    /// Places in `files`, by [`plain`] title
    by_title: HashMap<String, Vec<usize>>,
}

impl MusicFolder {
    /// Reads every file's tags under `root`; changes nothing
    pub fn read(root: &Path) -> Result<MusicFolder> {
        if !root.is_dir() {
            return Err(anyhow!("{} isn't a folder", root.display()));
        }
        let mut folder = MusicFolder { root: root.to_path_buf(), ..Default::default() };
        folder.visit(root).with_context(|| {
            format!("reading {} (macOS may be blocking this app: System Settings, Privacy & Security, Files and Folders)", root.display())
        })?;
        folder.files.sort_by(|a, b| a.path.cmp(&b.path));
        folder.left_out.sort();
        for (i, file) in folder.files.iter().enumerate() {
            folder.by_title.entry(plain(&file.title)).or_default().push(i);
        }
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
                if extension.is_empty() || READABLE.contains(&extension.as_str()) {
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
            if READABLE.contains(&extension.as_str()) {
                // A damaged file can crash a decoder; it shouldn't end the search
                let read = std::panic::catch_unwind(|| MusicFile::read(&path)).unwrap_or_else(|_| Err(anyhow!("reading it crashed the decoder")));
                match read {
                    Ok(file) => self.files.push(file),
                    Err(e) => self.left_out.push((path, format!("{e:#}"))),
                }
            } else if UNREADABLE.contains(&extension.as_str()) {
                self.left_out.push((path, format!(".{extension} files can't be decoded here")));
            }
        }
        Ok(())
    }

    pub fn find(&self, spotify_uri: &str) -> FileMatch<'_> {
        let Some(wanted) = LocalSongUri::parse(spotify_uri) else { return FileMatch::NotALocalUri };
        let exact: Vec<&MusicFile> = self.titled(&wanted.title).filter(|f| f.uri == spotify_uri).collect();
        match exact.as_slice() {
            [] => {}
            [file] => return FileMatch::Exact(file),
            _ => return FileMatch::Ambiguous(exact),
        }

        let fits: Vec<&MusicFile> = self
            .titled(&wanted.title)
            .filter(|f| {
                shares_an_artist(&f.artist, &wanted.artist)
                    && same_text_or_untagged(&f.album, &wanted.album)
                    && f.length.as_secs().abs_diff(wanted.seconds) <= LENGTH_TOLERANCE_S
            })
            .collect();
        match fits.as_slice() {
            [] => FileMatch::Missing,
            [file] => {
                let mut differences = Vec::new();
                for (part, theirs, ours) in
                    [("artist", &wanted.artist, &file.artist), ("album", &wanted.album, &file.album), ("title", &wanted.title, &file.title)]
                {
                    if theirs != ours {
                        differences.push(Difference { part, detail: format!("{part}: Spotify has {theirs:?}, the file {ours:?}") });
                    }
                }
                if wanted.seconds != file.length.as_secs() {
                    differences.push(Difference { part: "length", detail: format!("length: Spotify has {} s, the file {} s", wanted.seconds, file.length.as_secs()) });
                }
                if differences.is_empty() {
                    differences.push(Difference { part: "escaping", detail: "only the escaping".into() });
                }
                FileMatch::ByTags { file, differences }
            }
            _ => FileMatch::Ambiguous(fits),
        }
    }

    fn titled(&self, title: &str) -> impl Iterator<Item = &MusicFile> {
        self.by_title.get(&plain(title)).into_iter().flatten().map(|&i| &self.files[i])
    }

    /// For a missing match: the files with that title, and what's wrong with them
    pub fn same_title(&self, spotify_uri: &str) -> Vec<String> {
        let Some(wanted) = LocalSongUri::parse(spotify_uri) else { return Vec::new() };
        self.titled(&wanted.title).take(3).map(|f| format!("{} has the title, but is by {:?}, on {:?}, {} s long", f.path.display(), f.artist, f.album, f.length.as_secs())).collect()
    }
}

/// Files with several artists: Spotify may name one, or all in one string
fn shares_an_artist(a: &str, b: &str) -> bool {
    let names = |s: &str| s.split([',', ';', '/', '&']).map(str::to_string).filter(|n| !n.trim().is_empty()).collect::<Vec<_>>();
    same_text_or_untagged(a, b) || names(a).iter().any(|a| names(b).iter().any(|b| same_text(a, b)))
}

/// Equal but for case, spacing and how accents are composed
fn same_text(a: &str, b: &str) -> bool {
    plain(a) == plain(b)
}

fn plain(s: &str) -> String {
    s.nfc().collect::<String>().to_lowercase().split_whitespace().collect::<Vec<_>>().join(" ")
}

fn same_text_or_untagged(a: &str, b: &str) -> bool {
    a.trim().is_empty() || b.trim().is_empty() || same_text(a, b)
}
