//! What a save writes is readable by its owner only while it exists beside the document
//! (FOLIO_SAVE_FAULT=hold keeps it there a moment). Its own test binary: the variable reaches
//! every worker.
#![cfg(unix)]

#[macro_use]
mod common;

use common::*;
use folio_engine::markup::{PathCmd, Stamp, VPath};
use folio_engine::*;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::time::{Duration, Instant};

#[test]
fn the_file_being_written_is_private() {
    std::env::set_var("FOLIO_SAVE_FAULT", "hold");
    // A umask that would leave a new file open to everyone (workers inherit it)
    unsafe { libc::umask(0o000) };
    let mut h = harness!(1);
    let src = PathBuf::from(h.file("tiny.pdf", &tiny_pdf()));
    let out = h.dir.join(".tiny.pdf.folio-save");
    let cmds = vec![PathCmd::Move(0., 0.), PathCmd::Line(20., 0.), PathCmd::Line(20., 20.), PathCmd::Close];
    let stamp = Stamp { nm: "folio-0000000000000001".into(), rect: [0.1, 0.1, 0.2, 0.2], contents: String::new(), meta: String::new(), paths: vec![VPath { cmds, fill: Some(0xFF), stroke: None }], image: None, ..Default::default() };
    h.pool.send(0, &ToWorker::Save { id: 1, src, out: out.clone(), password: None, pages: vec![(0, folio_engine::markup::PageMarks { stamps: vec![stamp], drop: vec![] })] });
    let start = Instant::now();
    let mode = loop {
        if let Ok(m) = std::fs::metadata(&out) {
            break m.permissions().mode() & 0o777;
        }
        assert!(start.elapsed() < Duration::from_secs(20), "the save never began writing");
        std::thread::sleep(Duration::from_millis(5));
    };
    assert_eq!(mode, 0o600, "the file being written is the owner's alone");
    let result = loop {
        if let Event::Saved { result, .. } = h.next() {
            break result;
        }
    };
    result.unwrap();
    assert_eq!(std::fs::metadata(&out).unwrap().permissions().mode() & 0o777, 0o600);
}
