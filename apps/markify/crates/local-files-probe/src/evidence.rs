//! The private log of a run: on the terminal, and in a file only the owner
//! can read. It has song and device names. [`crate::findings::report`] is
//! the part that can be shown to others.

use crate::person::say;
use anyhow::{Context, Result};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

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
        say(&line);
        if let Err(e) = writeln!(self.file, "{line}") {
            say(&format!("the evidence file can't be written: {e}"));
        }
    }
}

pub fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}
