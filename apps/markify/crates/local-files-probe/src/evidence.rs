//! What a live run showed: a log a person can read, and at its end what
//! the run settles and what it leaves open.

use crate::announcement::Variant;
use crate::handoff::{Handoff, PlayedFrom};
use anyhow::{Context, Result};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// The log: on the terminal, and in a file only the owner can read. It
/// holds song names and device names, so it stays out of the repo.
pub struct EvidenceLog {
    file: std::fs::File,
    pub path: PathBuf,
}

impl EvidenceLog {
    pub fn create(dir: &Path) -> Result<EvidenceLog> {
        use std::os::unix::fs::OpenOptionsExt;
        let path = dir.join(format!("evidence-{}.log", now_ms()));
        let file = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path).with_context(|| format!("creating {}", path.display()))?;
        Ok(EvidenceLog { file, path })
    }

    pub fn note(&mut self, text: impl AsRef<str>) {
        let seconds = now_ms() / 1000;
        let line = format!("{:02}:{:02}:{:02} UTC  {}", seconds / 3600 % 24, seconds / 60 % 60, seconds % 60, text.as_ref());
        println!("{line}");
        if let Err(e) = writeln!(self.file, "{line}") {
            eprintln!("the evidence file can't be written: {e}");
        }
    }
}

pub fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// What only a person looking at Spotify can say
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RowSeen {
    Selectable,
    GreyedOut,
    NotListed,
    #[default]
    NotSaid,
}

#[derive(Clone, Debug, Default)]
pub struct Findings {
    /// Spotify's servers listed the probe with these types
    pub listed_types: Option<Vec<String>>,
    pub local_song_was_playing_elsewhere: bool,
    pub local_handoffs: Vec<Handoff>,
    pub file_found: bool,
    pub decoded_seconds: f64,
    /// Commands librespot couldn't parse and dropped
    pub unreadable_commands: usize,
    pub row: RowSeen,
}

impl Findings {
    pub fn summary(&self, variant: Variant) -> Vec<String> {
        let mut lines = Vec::new();
        let announced = match variant {
            Variant::TakesLocalFiles => "with audio/local",
            Variant::StreamsOnly => "without audio/local (the control)",
        };
        lines.push(match &self.listed_types {
            Some(types) => format!("Spotify listed the probe, announced {announced}. It repeats its types as: {}", or_none(&types.join(", "))),
            None => "Spotify never listed the probe, so this run says nothing about local files".into(),
        });
        if !self.local_song_was_playing_elsewhere {
            lines.push(
                "Spotify never reported a local song on another device. If you had one playing, Spotify hides it from other devices; \
                 if not, a selectable row proves nothing"
                    .into(),
            );
        }
        lines.push(match self.row {
            RowSeen::Selectable => "You saw the row selectable".into(),
            RowSeen::GreyedOut => "You saw the row greyed out".into(),
            RowSeen::NotListed => "You saw no row for the probe".into(),
            RowSeen::NotSaid => "OPEN: whether the row was selectable (only you can see that)".into(),
        });
        for (from_kind, wanted) in [("an ordinary playlist", true), ("the Local Files collection", false)] {
            let handoff = self.local_handoffs.iter().find(|h| match h.played_from {
                PlayedFrom::Playlist(_) => wanted,
                PlayedFrom::LocalFilesCollection(_) => !wanted,
                _ => false,
            });
            lines.push(match handoff {
                Some(h) => format!("A local song from {from_kind} arrived: {}", h.song_uri),
                None => format!("OPEN: no local song from {from_kind} arrived"),
            });
        }
        for h in self.local_handoffs.iter().filter(|h| matches!(h.played_from, PlayedFrom::Other(_) | PlayedFrom::Unnamed)) {
            lines.push(format!("A local song from {} arrived: {}", h.played_from.kind(), h.song_uri));
        }
        if self.unreadable_commands > 0 {
            lines.push(format!("{} command(s) arrived that librespot couldn't read; they may have been handoffs", self.unreadable_commands));
        }
        if !self.local_handoffs.is_empty() {
            lines.push(if self.file_found { "The file was found on this Mac".into() } else { "The file wasn't found or couldn't be played".to_string() });
            lines.push(format!("{:.1} s of it were decoded, silently", self.decoded_seconds));
        }
        lines
    }
}

fn or_none(s: &str) -> &str {
    if s.is_empty() {
        "nothing"
    } else {
        s
    }
}
