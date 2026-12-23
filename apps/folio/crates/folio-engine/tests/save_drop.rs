//! A mistake in Folio's own writer: with FOLIO_SAVE_FAULT=drop:7 it doesn't see object 7 (page
//! 2's content), and neither does the check that goes with it (finish.rs). pdfium's look at the
//! file has to (seen.rs), so that no page is ever lost without a word. Its own test binary: the
//! variable reaches every worker.

#[macro_use]
mod common;

use common::*;
use folio_engine::markup::{PageMarks, SaveError};
use std::path::{Path, PathBuf};

#[test]
fn an_object_the_writer_drops_is_never_lost() {
    std::env::set_var("FOLIO_SAVE_FAULT", "drop:7");
    let mut h = harness!(1);
    for name in ["rev2-xs-notype", "sig-xsnotype"] {
        let sample = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/fixtures/faults/{name}.pdf"));
        let original = std::fs::read(sample).unwrap();
        let src = PathBuf::from(h.file(&format!("{name}.pdf"), &original));
        let all = contents(&src, "");
        assert!(all.iter().any(|l| l.contains("SECRETTEXT page 2")), "{all:?}");
        let out = h.dir.join(format!("{name}-out.pdf"));
        let r = save(&mut h, &src, &out, "", vec![(0, PageMarks { stamps: vec![stamp("folio-0000000000000001")], drop: vec![] })]);
        if name.starts_with("sig-") {
            // It can only be appended to: it isn't saved at all
            let (e, message) = r.unwrap_err();
            assert!(e == SaveError::Signed && message.contains("object 7 is missing"), "{e:?}: {message}");
            assert!(!out.exists(), "the bad file is removed");
        } else {
            // Neither way of appending passes, so it's written whole, by other code
            assert!(!r.unwrap().incremental);
            assert_eq!(contents(&out, ""), all);
        }
        assert_eq!(std::fs::read(&src).unwrap(), original, "the original is untouched");
    }
}
