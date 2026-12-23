//! A save whose write goes wrong (FOLIO_SAVE_FAULT, which a worker honours) is caught by the
//! read-back, and leaves nothing behind. Its own test binary: the variable reaches every worker.

#[macro_use]
mod common;

use common::*;
use folio_engine::markup::{PathCmd, SaveError, Stamp, VPath};
use folio_engine::*;
use std::path::PathBuf;

#[test]
fn a_cut_short_write_is_caught_and_cleared() {
    std::env::set_var("FOLIO_SAVE_FAULT", "truncate");
    let mut h = harness!(1);
    let src = PathBuf::from(h.file("tiny.pdf", &tiny_pdf()));
    let original = std::fs::read(&src).unwrap();
    let out = h.dir.join("tiny-saved.pdf");
    let cmds = vec![PathCmd::Move(0., 0.), PathCmd::Line(20., 0.), PathCmd::Line(20., 20.), PathCmd::Close];
    let stamp = Stamp { nm: "folio-0000000000000001".into(), rect: [0.1, 0.1, 0.2, 0.2], contents: String::new(), meta: String::new(), paths: vec![VPath { cmds, fill: Some(0xFF), stroke: None }], image: None, ..Default::default() };
    h.pool.send(0, &ToWorker::Save { id: 1, src: src.clone(), out: out.clone(), password: None, pages: vec![(0, folio_engine::markup::PageMarks { stamps: vec![stamp], drop: vec![] })] });
    let result = loop {
        if let Event::Saved { result, .. } = h.next() {
            break result;
        }
    };
    let (e, message) = result.unwrap_err();
    assert_eq!(e, SaveError::Verify, "{message}");
    assert!(!out.exists(), "the bad write is removed");
    assert_eq!(std::fs::read(&src).unwrap(), original);
}
