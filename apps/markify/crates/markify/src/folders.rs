//! The owner's playlist folders: the playlists as rows (a folder, then
//! what's in it while it's open), for the sidebar and the library, and
//! which folders are open, kept across launches in a small JSON file of
//! Markify's own.
//!
//! A playlist knows the folders it sits in (`Playlist::folders`, outermost
//! first), and the list is in the library's order, so a folder is a run of
//! playlists that share a path. Folders start closed, as Spotify's do.

use markify_core::Playlist;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::PathBuf;

/// A folder, by the names from the outermost in
pub type FolderPath = Vec<String>;

/// One row of the owner's playlists
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ListRow {
    Folder {
        path: FolderPath,
        open: bool,
        /// The playlists in it (its own folders' too), as indices into the
        /// library's
        holds: std::ops::Range<usize>,
    },
    Playlist {
        index: usize,
        /// How many folders it sits in
        depth: usize,
    },
}

impl ListRow {
    pub fn depth(&self) -> usize {
        match self {
            ListRow::Folder { path, .. } => path.len() - 1,
            ListRow::Playlist { depth, .. } => *depth,
        }
    }
}

/// `playlists` as rows, the insides of closed folders left out
pub fn rows(playlists: &[Playlist], is_open: impl Fn(&[String]) -> bool) -> Vec<ListRow> {
    let mut out = Vec::with_capacity(playlists.len());
    // The folders the last playlist sat in, and whether each one's inside shows
    let mut at: &[String] = &[];
    let mut shows: Vec<bool> = Vec::new();
    for (index, p) in playlists.iter().enumerate() {
        let path = &p.folders;
        let shared = at.iter().zip(path).take_while(|(a, b)| a == b).count();
        shows.truncate(shared);
        for depth in shared..path.len() {
            let here = &path[..=depth];
            let visible = shows.last().copied().unwrap_or(true);
            let open = is_open(here);
            if visible {
                let end = index + playlists[index..].iter().take_while(|q| q.folders.starts_with(here)).count();
                out.push(ListRow::Folder { path: here.to_vec(), open, holds: index..end });
            }
            shows.push(visible && open);
        }
        if shows.last().copied().unwrap_or(true) {
            out.push(ListRow::Playlist { index, depth: path.len() });
        }
        at = path;
    }
    out
}

/// The row that stands for playlist `index`: its own, or the closed folder
/// it's in
pub fn row_of(rows: &[ListRow], index: usize) -> Option<usize> {
    rows.iter().position(|r| match r {
        ListRow::Playlist { index: i, .. } => *i == index,
        ListRow::Folder { open, holds, .. } => !open && holds.contains(&index),
    })
}

#[derive(Default, Serialize, Deserialize)]
struct File {
    #[serde(default)]
    open: BTreeSet<FolderPath>,
}

/// Which folders are open, and where that's kept (nowhere for a dev run)
#[derive(Default)]
pub struct OpenFolders {
    path: Option<PathBuf>,
    open: BTreeSet<FolderPath>,
    /// Opened by songs held over them: shut again when the drag ends
    sprung: Vec<FolderPath>,
}

impl OpenFolders {
    /// Read what was open; a missing or unreadable file means none
    pub fn load(path: Option<PathBuf>) -> OpenFolders {
        let file = path.as_deref().and_then(|p| std::fs::read(p).ok()).and_then(|b| match serde_json::from_slice::<File>(&b) {
            Ok(f) => Some(f),
            Err(e) => {
                log::warn!("open folders: unreadable ({e}); starting with all shut");
                None
            }
        });
        OpenFolders { path, open: file.unwrap_or_default().open, sprung: Vec::new() }
    }

    pub fn is_open(&self, path: &[String]) -> bool {
        self.open.iter().chain(&self.sprung).any(|p| p == path)
    }

    pub fn toggle(&mut self, path: &[String]) {
        if self.is_open(path) {
            self.open.remove(path);
            self.sprung.retain(|p| p != path);
        } else {
            self.open.insert(path.to_vec());
        }
        self.save();
    }

    /// Open a folder for the drag held over it
    pub fn spring(&mut self, path: &[String]) {
        if !self.is_open(path) {
            self.sprung.push(path.to_vec());
        }
    }

    /// The drag ended: what it opened shuts
    pub fn unspring(&mut self) {
        self.sprung.clear();
    }

    fn save(&self) {
        let Some(path) = &self.path else { return };
        let bytes = serde_json::to_vec_pretty(&File { open: self.open.clone() }).unwrap_or_default();
        if let Err(e) = kiln_core::fs::write_atomic(path, &bytes) {
            log::warn!("open folders: couldn't save {}: {e}", path.display());
        }
    }
}

/// Where the open folders are kept: beside the search pages' recents, and
/// like them nowhere on a fixture or development run (`MARKIFY_FOLDERS_FILE`
/// names a file to try it)
pub fn store_path() -> Option<PathBuf> {
    kiln_core::env::path("MARKIFY_FOLDERS_FILE").or_else(|| Some(crate::recents::store_path()?.with_file_name("open-folders.json")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(folders: &[&str]) -> Playlist {
        Playlist { folders: folders.iter().map(|s| s.to_string()).collect(), ..Default::default() }
    }

    fn show(rows: &[ListRow]) -> Vec<String> {
        rows.iter()
            .map(|r| match r {
                ListRow::Folder { path, open, holds } => format!("{}{} {}", "  ".repeat(r.depth()), path.last().unwrap(), if *open { "v".into() } else { format!("> {}", holds.len()) }),
                ListRow::Playlist { index, depth } => format!("{}{index}", "  ".repeat(*depth)),
            })
            .collect()
    }

    fn library() -> Vec<Playlist> {
        vec![p(&[]), p(&["A"]), p(&["A", "B"]), p(&["A", "B"]), p(&["A"]), p(&[]), p(&["C", "D"]), p(&["E"])]
    }

    #[test]
    fn closed_folders_stand_for_what_they_hold() {
        assert_eq!(show(&rows(&library(), |_| false)), ["0", "A > 4", "5", "C > 1", "E > 1"]);
    }

    #[test]
    fn open_folders_nest() {
        assert_eq!(show(&rows(&library(), |_| true)), ["0", "A v", "  1", "  B v", "    2", "    3", "  4", "5", "C v", "  D v", "    6", "E v", "  7"]);
        // An open folder inside a closed one stays out of sight
        assert_eq!(show(&rows(&library(), |f| f != ["A"])), ["0", "A > 4", "5", "C v", "  D v", "    6", "E v", "  7"]);
        assert_eq!(show(&rows(&library(), |f| f == ["A"])), ["0", "A v", "  1", "  B > 2", "  4", "5", "C > 1", "E > 1"]);
    }

    #[test]
    fn a_folder_left_and_met_again_is_drawn_again() {
        assert_eq!(show(&rows(&[p(&["A"]), p(&[]), p(&["A"])], |_| false)), ["A > 1", "1", "A > 1"]);
        assert!(rows(&[], |_| true).is_empty());
    }

    #[test]
    fn a_playlist_is_found_in_its_closed_folder() {
        let shut = rows(&library(), |_| false);
        assert_eq!(row_of(&shut, 3), Some(1));
        assert_eq!(row_of(&shut, 5), Some(2));
        let open = rows(&library(), |f| f == ["A"]);
        assert_eq!(row_of(&open, 3), Some(3), "the closed folder inside the open one");
        assert_eq!(row_of(&open, 99), None);
    }

    #[test]
    fn open_folders_are_remembered_but_sprung_ones_are_not() {
        let dir = std::env::temp_dir().join(format!("markify-folders-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("open.json");
        let (a, b) = (vec!["A".to_string()], vec!["A".to_string(), "B".to_string()]);
        let mut open = OpenFolders::load(Some(file.clone()));
        assert!(!open.is_open(&a));
        open.toggle(&b);
        open.spring(&a);
        assert!(open.is_open(&a) && open.is_open(&b));
        open.unspring();
        assert!(!open.is_open(&a));
        let again = OpenFolders::load(Some(file.clone()));
        assert!(again.is_open(&b) && !again.is_open(&a));
        open.toggle(&b);
        assert!(!OpenFolders::load(Some(file.clone())).is_open(&b));
        std::fs::write(&file, b"not json").unwrap();
        assert!(!OpenFolders::load(Some(file)).is_open(&b), "a broken file is an empty start");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
