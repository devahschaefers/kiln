//! What pdfium writes by itself (FOLIO_SAVE_FAULT=raw leaves it so) never gets past the check:
//! metadata left open in a protected file, a cross-reference stream without a type or an end. Its
//! own test binary: the variable reaches every worker.

#[macro_use]
mod common;

use common::*;
use folio_engine::markup::{PageMarks, PathCmd, SaveError, Stamp, VPath};
use folio_engine::*;
use std::path::Path;

#[test]
fn pdfiums_own_faults_are_caught() {
    std::env::set_var("FOLIO_SAVE_FAULT", "raw");
    let mut h = harness!(1);
    let cmds = vec![PathCmd::Move(0., 0.), PathCmd::Line(20., 0.), PathCmd::Line(20., 20.), PathCmd::Close];
    let stamp = Stamp { nm: "folio-0000000000000001".into(), rect: [0.1, 0.1, 0.2, 0.2], paths: vec![VPath { cmds, fill: Some(0xFF), stroke: None }], ..Default::default() };
    let save = |h: &mut Harness, name: &str, damaged: bool| {
        let mut bytes = std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/fixtures/structures/{name}.pdf"))).unwrap();
        if damaged {
            let at = bytes.windows(9).rposition(|w| w == b"startxref").unwrap();
            bytes.truncate(at);
            bytes.extend_from_slice(b"startxref\n9\n%%EOF\n");
        }
        let src = h.file(&format!("{name}-{damaged}.pdf"), &bytes).into();
        let out = h.dir.join(format!("{name}-{damaged}-out.pdf"));
        let password = (!name.starts_with("clear")).then(|| Password::new("reader").unwrap());
        h.pool.send(0, &ToWorker::Save { id: 1, src, out: out.clone(), password, pages: vec![(0, PageMarks { stamps: vec![stamp.clone()], drop: vec![] })] });
        let result = loop {
            if let Event::Saved { result, .. } = h.next() {
                break result;
            }
        };
        let (e, why) = result.expect_err(name);
        assert!(!out.exists(), "{name}: the bad copy is gone");
        eprintln!("{name} (damaged: {damaged}): {e:?}: {why}");
        (e, why)
    };
    for cipher in ["rc4-40", "rc4-128", "aes-128", "aes-256"] {
        for layout in ["table", "web"] {
            for damaged in [false, true] {
                let (e, why) = save(&mut h, &format!("{cipher}-{layout}"), damaged);
                assert!(e == SaveError::Protected && why.contains("metadata") && why.contains("isn't encrypted"), "{why}");
            }
        }
        for layout in ["packed", "webpacked"] {
            assert_eq!(save(&mut h, &format!("{cipher}-{layout}"), false).0, SaveError::Verify);
        }
    }
    assert_eq!(save(&mut h, "clear-packed", false).0, SaveError::Verify);
    assert_eq!(save(&mut h, "clear-webpacked", false).0, SaveError::Verify);
    // (a page's metadata without its /Filter)
    assert_eq!(save(&mut h, "clear-table", true).0, SaveError::Verify);
    // A signed file isn't written whole when nothing right can be added to it
    let signed = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/faults/sig-xs.pdf");
    let out = h.dir.join("signed-out.pdf");
    let (e, why) = common::save(&mut h, &signed, &out, "", vec![(0, PageMarks { stamps: vec![stamp.clone()], drop: vec![] })]).unwrap_err();
    assert_eq!(e, SaveError::Signed, "{why}");
    // And Folio's own writer, should it ever panic, only fails: the worker goes on
    std::env::set_var("FOLIO_SAVE_FAULT", "panic");
    let mut h = harness!(1);
    let src = h.file("tiny.pdf", &tiny_pdf());
    for _ in 0..2 {
        let out = h.dir.join("tiny-out.pdf");
        let (e, why) = common::save(&mut h, Path::new(&src), &out, "", vec![(0, PageMarks { stamps: vec![stamp.clone()], drop: vec![] })]).unwrap_err();
        assert!(e == SaveError::Verify && why.contains("stopped") && !out.exists(), "{e:?}: {why}");
    }
}
