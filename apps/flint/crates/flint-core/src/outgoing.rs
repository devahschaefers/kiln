//! Files attached to mail being written. When a draft or a send is saved,
//! each file the user picked is copied into Flint's own folder (one folder
//! per file, so names never collide), and the message refers to the copy:
//! a draft keeps its files even if the originals move, and a queued send
//! reads them whenever it leaves. Copies no message refers to any more are
//! swept away ([`sweep`]).
//!
//! The folder: next to `$FLINT_DB` (`<db>.outgoing`) when that is set, else
//! `outgoing/` in the app's data folder (not the cache: drafts need them).

use crate::types::{Provider, OutgoingFile};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// The largest message Gmail sends, as it goes out (files base64-encoded)
pub const GMAIL_LIMIT: u64 = 25 * 1024 * 1024;
/// iCloud Mail's limit (and a safe one for other IMAP servers)
pub const IMAP_LIMIT: u64 = 20 * 1024 * 1024;
/// Room left for the text, headers and MIME parts around the files
const MESSAGE_HEADROOM: u64 = 256 * 1024;

/// Copies younger than this are never swept: a save may be between copying
/// a file and writing the row that refers to it
const SWEEP_GRACE: Duration = Duration::from_secs(600);

pub fn default_dir() -> PathBuf {
    match crate::DIRS.profile() {
        Some(db) => db.with_extension("outgoing"),
        None => crate::DIRS.data_dir().join("outgoing"),
    }
}

/// The most file bytes one message may carry from this kind of account.
/// The servers' limits are on the message as sent, where a file is base64
/// (every 57 bytes become a 76-character line and its CRLF).
pub fn limit_for(provider: Provider) -> u64 {
    let message = match provider {
        Provider::Gmail => GMAIL_LIMIT,
        _ => IMAP_LIMIT,
    };
    (message - MESSAGE_HEADROOM) / 78 * 57
}

/// The MIME type a file name suggests ("application/octet-stream" when unknown)
pub fn mime_for(name: &str) -> String {
    mime_guess::from_path(name).first_or_octet_stream().essence_str().to_lowercase()
}

/// Describe a file on disk for attaching (None for a folder or an unreadable path)
pub fn describe(path: &Path) -> Option<OutgoingFile> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let filename = path.file_name()?.to_string_lossy().into_owned();
    Some(OutgoingFile { mime_type: mime_for(&filename), filename, size: meta.len(), path: path.to_path_buf(), content_id: None })
}

/// A file name safe to create (no separators, no leading dots, not empty)
fn safe_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| if matches!(c, '/' | '\\' | ':' | '\0') || c.is_control() { '_' } else { c })
        .collect();
    let cleaned = cleaned.trim().trim_start_matches('.').to_string();
    if cleaned.is_empty() { "file".into() } else { cleaned }
}

/// Files copied into Flint's folder, and the names of those that couldn't be
#[derive(Debug, Default)]
pub struct Staged {
    pub files: Vec<OutgoingFile>,
    pub unreadable: Vec<String>,
}

/// Copy every file not already in `dir` into it, pointing the list at the
/// copies. A file that can't be read is left out and named, so the message
/// itself is never lost to it.
pub fn stage(files: &[OutgoingFile], dir: &Path) -> Staged {
    let mut out = Staged::default();
    for f in files {
        if f.path.starts_with(dir) {
            out.files.push(f.clone());
            continue;
        }
        let folder = dir.join(uuid::Uuid::new_v4().simple().to_string());
        let copied = std::fs::create_dir_all(&folder).and_then(|()| {
            let target = folder.join(safe_name(&f.filename));
            std::fs::copy(&f.path, &target).map(|size| (target, size))
        });
        match copied {
            Ok((path, size)) => out.files.push(OutgoingFile { path, size, ..f.clone() }),
            Err(e) => {
                log::warn!("[outgoing] can't attach {}: {e}", f.path.display());
                let _ = std::fs::remove_dir_all(&folder);
                out.unreadable.push(f.filename.clone());
            }
        }
    }
    out
}

/// "“a.pdf”" or "“a.pdf” and 2 more"
pub fn name_files(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => format!("“{one}”"),
        [first, rest @ ..] => format!("“{first}” and {} more", rest.len()),
    }
}

/// Delete the copies in `dir` that no message refers to (and are older than
/// a few minutes). Returns how many went.
pub fn sweep(dir: &Path, referenced: &HashSet<PathBuf>) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
    let now = SystemTime::now();
    let mut removed = 0;
    for entry in entries.flatten() {
        let folder = entry.path();
        if !folder.is_dir() {
            continue;
        }
        let young = entry
            .metadata()
            .and_then(|m| m.modified())
            .map(|t| now.duration_since(t).unwrap_or_default() < SWEEP_GRACE)
            .unwrap_or(true);
        if young {
            continue;
        }
        let in_use = std::fs::read_dir(&folder)
            .map(|files| files.flatten().any(|f| referenced.contains(&f.path())))
            .unwrap_or(true);
        if !in_use && std::fs::remove_dir_all(&folder).is_ok() {
            removed += 1;
        }
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guesses_types_from_names() {
        assert_eq!(mime_for("Report.PDF"), "application/pdf");
        assert_eq!(mime_for("photo.jpeg"), "image/jpeg");
        assert_eq!(mime_for("no-extension"), "application/octet-stream");
    }

    #[test]
    fn names_are_made_safe() {
        assert_eq!(safe_name("../../etc/passwd"), "_.._etc_passwd");
        assert_eq!(safe_name(".hidden"), "hidden");
        assert_eq!(safe_name("  "), "file");
        assert_eq!(safe_name("Q3 plan (v2).pptx"), "Q3 plan (v2).pptx");
    }

    #[test]
    fn describing_reads_the_name_size_and_type() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("notes.txt");
        std::fs::write(&p, b"hello").unwrap();
        let f = describe(&p).unwrap();
        assert_eq!((f.filename.as_str(), f.mime_type.as_str(), f.size), ("notes.txt", "text/plain", 5));
        assert!(describe(dir.path()).is_none());
        assert!(describe(&dir.path().join("gone.txt")).is_none());
    }

    /// Files at the limit still make a message the server takes, once encoded
    #[test]
    fn the_limit_is_on_the_message_as_sent() {
        for (provider, message) in [(Provider::Gmail, GMAIL_LIMIT), (Provider::Icloud, IMAP_LIMIT), (Provider::Imap, IMAP_LIMIT)] {
            let files = limit_for(provider);
            let encoded = files.div_ceil(57) * 78;
            assert!(encoded + MESSAGE_HEADROOM <= message, "{provider:?}: {encoded}");
            assert!(files > message * 7 / 10, "{provider:?}: not needlessly low ({files})");
        }
    }

    #[test]
    fn staging_copies_once_and_sweeping_spares_what_is_in_use() {
        let src = tempfile::tempdir().unwrap();
        let store = tempfile::tempdir().unwrap();
        let a = src.path().join("a.txt");
        std::fs::write(&a, b"aaa").unwrap();
        let picked = vec![describe(&a).unwrap()];
        let staged = stage(&picked, store.path()).files;
        assert!(staged[0].path.starts_with(store.path()));
        assert_eq!(std::fs::read(&staged[0].path).unwrap(), b"aaa");
        // The original can go; the copy stays
        std::fs::remove_file(&a).unwrap();
        // Saving again doesn't copy again
        assert_eq!(stage(&staged, store.path()).files, staged);
        // A missing original is left out and named; the others still go
        let b = src.path().join("b.txt");
        std::fs::write(&b, b"bb").unwrap();
        let again = stage(&[picked[0].clone(), describe(&b).unwrap()], store.path());
        assert_eq!(again.unreadable, ["a.txt"]);
        assert_eq!(again.files.len(), 1);
        assert_eq!(std::fs::read(&again.files[0].path).unwrap(), b"bb");
        assert_eq!(name_files(&again.unreadable), "“a.txt”");
        assert_eq!(name_files(&["x".into(), "y".into(), "z".into()]), "“x” and 2 more");

        // Young copies are never swept, referenced or not
        assert_eq!(sweep(store.path(), &HashSet::new()), 0);
        // Age them past the grace period
        for e in std::fs::read_dir(store.path()).unwrap().flatten() {
            let old = SystemTime::now() - SWEEP_GRACE - Duration::from_secs(60);
            std::fs::File::open(e.path()).unwrap().set_modified(old).unwrap();
        }
        let referenced: HashSet<PathBuf> = [staged[0].path.clone(), again.files[0].path.clone()].into();
        assert_eq!(sweep(store.path(), &referenced), 0);
        assert!(staged[0].path.exists());
        assert_eq!(sweep(store.path(), &HashSet::new()), 2);
        assert!(!staged[0].path.exists());
        assert_eq!(sweep(&store.path().join("nope"), &HashSet::new()), 0);
    }
}
