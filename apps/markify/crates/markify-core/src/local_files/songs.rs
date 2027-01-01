//! The songs in the owner's music folder, read in the background, and which
//! of them a `spotify:local:` URI in a playlist means.

use super::is_local;
use crate::model::{AlbumRef, Art, ArtistRef, Track};
use markify_local_files::music_folder::{FileMatch, MusicFile, MusicFolder};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

/// Why a local song in a playlist can't be played here
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Absence {
    /// No file in the folder has its tags
    Missing,
    /// Several different files could be it
    Ambiguous,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FolderProblem {
    /// There's no such folder
    NotThere,
    /// Why it couldn't be read
    Unreadable(String),
}

/// What the folder holds, as last read
#[derive(Clone, Debug, Default)]
pub struct Contents {
    /// Every song in it that plays, in the order of their files
    pub tracks: Arc<Vec<Track>>,
    /// Music files in it that don't play, and why
    pub left_out: Arc<Vec<(PathBuf, String)>>,
    pub problem: Option<FolderProblem>,
    /// Being read now
    pub reading: bool,
    /// Read at least once: an empty list means an empty folder
    pub read: bool,
}

type OnChange = Arc<dyn Fn() + Send + Sync>;

struct State {
    folder: PathBuf,
    music: Arc<MusicFolder>,
    contents: Contents,
    /// What was looked up since the folder was read
    found: HashMap<String, Result<Found, Absence>>,
    /// Counts the folder's readings, so an old one that ends late is dropped
    reading: u64,
    on_change: Option<OnChange>,
}

#[derive(Clone)]
struct Found {
    path: PathBuf,
    length_ms: u64,
}

/// The songs in the owner's music folder. Cheap to clone; every clone is
/// the same folder.
#[derive(Clone)]
pub struct LocalSongs {
    state: Arc<Mutex<State>>,
    /// Where a folder the owner chose is kept (None: nowhere)
    choice: Option<PathBuf>,
}

impl LocalSongs {
    /// The folder kept in the file `choice`, or `standard` if the owner
    /// never chose one. Nothing is read until [`LocalSongs::read`].
    pub fn new(standard: PathBuf, choice: Option<PathBuf>) -> LocalSongs {
        let chosen = choice.as_ref().and_then(|file| std::fs::read_to_string(file).ok()).map(|s| PathBuf::from(s.trim_end_matches('\n'))).filter(|p| p.is_absolute());
        let state = State {
            folder: chosen.unwrap_or(standard),
            music: Arc::default(),
            contents: Contents::default(),
            found: HashMap::new(),
            reading: 0,
            on_change: None,
        };
        LocalSongs { state: Arc::new(Mutex::new(state)), choice }
    }

    /// `Spotify Local` in the Music folder, where the owner's files are
    /// unless they choose another
    pub fn standard_folder() -> PathBuf {
        PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join("Music").join("Spotify Local")
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Called (on any thread) when the folder starts being read, and when
    /// that's done
    pub fn on_change(&self, f: impl Fn() + Send + Sync + 'static) {
        self.lock().on_change = Some(Arc::new(f));
    }

    pub fn folder(&self) -> PathBuf {
        self.lock().folder.clone()
    }

    pub fn contents(&self) -> Contents {
        self.lock().contents.clone()
    }

    /// Use another folder from now on, and read it
    pub fn choose_folder(&self, folder: PathBuf) {
        if let Some(file) = &self.choice {
            let kept = file.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|_| std::fs::write(file, format!("{}\n", folder.display())));
            if let Err(e) = kept {
                log::warn!("[local] the folder choice can't be kept: {e}");
            }
        }
        {
            let mut state = self.lock();
            if state.folder != folder {
                // Its songs aren't this folder's
                state.contents = Contents::default();
                state.music = Arc::default();
                state.found.clear();
            }
            state.folder = folder;
        }
        self.read_in_background();
    }

    /// Read the folder on a thread of its own. What was there before stays
    /// until that's done.
    pub fn read_in_background(&self) {
        let songs = self.clone();
        let (folder, reading) = self.begin_reading();
        let started = std::thread::Builder::new().name("markify-local-files".into()).spawn(move || songs.finish_reading(&folder, reading));
        if let Err(e) = started {
            log::error!("[local] the music folder can't be read: {e}");
        }
    }

    /// Read the folder now, and wait for it
    pub fn read(&self) {
        let (folder, reading) = self.begin_reading();
        self.finish_reading(&folder, reading);
    }

    fn begin_reading(&self) -> (PathBuf, u64) {
        let begun = {
            let mut state = self.lock();
            state.reading += 1;
            state.contents.reading = true;
            (state.folder.clone(), state.reading)
        };
        self.changed();
        begun
    }

    fn finish_reading(&self, folder: &Path, reading: u64) {
        let started = std::time::Instant::now();
        let (music, problem) = match MusicFolder::read(folder) {
            Ok(music) => (music, None),
            Err(_) if !folder.exists() => (MusicFolder::default(), Some(FolderProblem::NotThere)),
            Err(e) => {
                // No path in the log's line but the folder's own
                log::warn!("[local] {e:#}");
                (MusicFolder::default(), Some(FolderProblem::Unreadable(format!("{}", e.root_cause()))))
            }
        };
        log::info!("[local] {} songs, {} files left out, read in {} ms", music.files.len(), music.left_out.len(), started.elapsed().as_millis());
        {
            let mut state = self.lock();
            if state.reading != reading {
                return;
            }
            state.contents = Contents {
                tracks: Arc::new(music.files.iter().map(track_of).collect()),
                left_out: Arc::new(music.left_out.clone()),
                problem,
                reading: false,
                read: true,
            };
            state.music = Arc::new(music);
            state.found.clear();
        }
        self.changed();
    }

    fn changed(&self) {
        let on_change = self.lock().on_change.clone();
        if let Some(f) = on_change {
            f();
        }
    }

    fn find(&self, uri: &str) -> Result<Found, Absence> {
        let mut state = self.lock();
        if let Some(found) = state.found.get(uri) {
            return found.clone();
        }
        let of = |file: &MusicFile| Found { path: file.path.clone(), length_ms: file.length.as_millis() as u64 };
        let found = match state.music.find(uri) {
            FileMatch::Exact(file) | FileMatch::ByTags { file, .. } => Ok(of(file)),
            // Copies of one song, the same in every tag and as long: any is it
            FileMatch::Ambiguous(files) if files.iter().all(|f| f.uri == files[0].uri) => Ok(of(files[0])),
            FileMatch::Ambiguous(_) => Err(Absence::Ambiguous),
            FileMatch::Missing | FileMatch::NotALocalUri => Err(Absence::Missing),
        };
        state.found.insert(uri.to_string(), found.clone());
        found
    }

    /// The file a song plays from (None for Spotify's own, and for one
    /// that isn't here)
    pub fn file(&self, uri: &str) -> Option<PathBuf> {
        if !is_local(uri) {
            return None;
        }
        self.find(uri).ok().map(|found| found.path)
    }

    /// Why a local song doesn't play, if it doesn't
    pub fn absence(&self, uri: &str) -> Option<Absence> {
        if !is_local(uri) {
            return None;
        }
        self.find(uri).err()
    }

    /// Whether a local song in `track`'s place plays, its cover and how
    /// long it really is. Its URI and its names stay as Spotify has them.
    pub fn resolve(&self, track: &mut Track) {
        if !is_local(&track.uri) {
            return;
        }
        match self.find(&track.uri) {
            Ok(found) => {
                track.playable = true;
                track.duration_ms = found.length_ms;
                if track.album.art.is_none() {
                    track.album.art = Art::InFile(found.path);
                }
            }
            Err(_) => {
                track.playable = false;
                if matches!(track.album.art, Art::InFile(_)) {
                    track.album.art = Art::None;
                }
            }
        }
    }

    pub fn resolve_all(&self, tracks: &mut [Track]) {
        tracks.iter_mut().for_each(|t| self.resolve(t));
    }
}

fn track_of(file: &MusicFile) -> Track {
    let artists = file.artist.split("; ").filter(|name| !name.is_empty());
    Track {
        uri: file.uri.clone(),
        name: file.title.clone(),
        artists: artists.map(|name| ArtistRef { uri: String::new(), name: name.to_string() }).collect(),
        album: AlbumRef { name: file.album.clone(), art: Art::InFile(file.path.clone()), ..Default::default() },
        duration_ms: file.length.as_millis() as u64,
        explicit: false,
        track_number: 0,
        disc_number: 1,
        playable: true,
    }
}
