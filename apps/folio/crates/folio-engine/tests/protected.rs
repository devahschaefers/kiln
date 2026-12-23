//! Password-protected documents through real workers and the real pdfium: opening, wrong
//! passwords, a worker that starts again, and saving without ever losing the protection. The
//! samples come from fixtures/make-protected.py.

#[macro_use]
mod common;

use common::*;
use folio_engine::markup::{PageMarks, PathCmd, SaveError, Saved, Stamp, VPath};
use folio_engine::*;
use std::path::{Path, PathBuf};

const KINDS: [&str; 4] = ["rc4-40", "rc4-128", "aes-128", "aes-256"];

fn sample(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/protected").join(format!("{name}.pdf"))
}

fn pw(s: &str) -> Option<Password> {
    (!s.is_empty()).then(|| Password::new(s).unwrap())
}

/// Whether it opened: its title and whether notes may be added
fn open(h: &mut Harness, doc: DocId, path: &Path, password: &str) -> Result<(String, bool), OpenError> {
    h.pool.send(0, &ToWorker::Open { doc, path: path.into(), password: pw(password) });
    loop {
        match h.next() {
            Event::Opened { doc: d, title, editable, pages, .. } if d == doc => {
                assert_eq!(pages, 3);
                return Ok((title, editable));
            }
            Event::OpenFailed { doc: d, error, .. } if d == doc => return Err(error),
            _ => {}
        }
    }
}

fn words(h: &mut Harness, doc: DocId, page: u32) -> String {
    h.pool.send(0, &ToWorker::Index { doc, start: page, end: page + 1 });
    loop {
        if let Event::PageString { doc: d, text, .. } = h.next() {
            if d == doc {
                return text.to_string();
            }
        }
    }
}

fn stamp(nm: &str) -> Stamp {
    let cmds = vec![PathCmd::Move(0., 0.), PathCmd::Line(60., 0.), PathCmd::Line(60., 40.), PathCmd::Close];
    Stamp {
        nm: nm.into(),
        rect: [0.6, 0.5, 0.8, 0.6],
        contents: "A private note".into(),
        meta: "{\"kind\":\"text\"}".into(),
        paths: vec![VPath { cmds, fill: Some(0xE010_10FF), stroke: None }],
        ..Stamp::default()
    }
}

fn save(h: &mut Harness, src: &Path, out: &Path, password: &str, nm: &str) -> Result<Saved, (SaveError, String)> {
    let pages = vec![(1, PageMarks { stamps: vec![stamp(nm)], drop: vec![] })];
    h.pool.send(0, &ToWorker::Save { id: 9, src: src.into(), out: out.into(), password: pw(password), pages });
    loop {
        if let Event::Saved { result, .. } = h.next() {
            return result;
        }
    }
}

fn lifted(h: &mut Harness, doc: DocId) -> Vec<String> {
    h.pool.send(0, &ToWorker::Lift { doc, page: 1 });
    loop {
        if let Event::Lifted { doc: d, items, .. } = h.next() {
            if d == doc {
                return items.into_iter().map(|i| i.nm).collect();
            }
        }
    }
}

#[test]
fn a_protected_document_opens_with_its_password_and_nothing_else() {
    let mut h = harness!(1);
    let mut doc = 1;
    for kind in KINDS {
        let p = sample(kind);
        for wrong in ["", "nope", "Reader"] {
            assert_eq!(open(&mut h, doc, &p, wrong), Err(OpenError::Password), "{kind} with {wrong:?}");
            doc += 1;
        }
        for right in ["reader", "owner"] {
            let (title, editable) = open(&mut h, doc, &p, right).unwrap_or_else(|e| panic!("{kind} with {right}: {e:?}"));
            assert_eq!(title, format!("Sealed sample ({kind})"));
            assert!(editable, "{kind}: notes are allowed");
            assert!(words(&mut h, doc, 2).contains("walrus"), "{kind}: its text reads");
            doc += 1;
        }
    }
    // Not ASCII
    assert_eq!(open(&mut h, doc, &sample("aes-256-unicode"), "passwort"), Err(OpenError::Password));
    assert!(open(&mut h, doc + 1, &sample("aes-256-unicode"), "pässwörd ✓").is_ok());
}

#[test]
fn one_only_its_owner_locked_opens_without_asking() {
    let mut h = harness!(1);
    for (i, kind) in KINDS.iter().enumerate() {
        let (title, _) = open(&mut h, 1 + i as u32, &sample(&format!("{kind}-owner")), "").unwrap();
        assert_eq!(title, format!("Sealed sample ({kind})"));
    }
}

#[test]
fn saving_keeps_the_protection() {
    let mut h = harness!(1);
    let mut doc = 1;
    for kind in KINDS {
        for (name, password) in [(kind.to_string(), "reader"), (kind.to_string(), "owner"), (format!("{kind}-owner"), "")] {
            let src = sample(&name);
            let original = std::fs::read(&src).unwrap();
            let out = h.dir.join(format!("{name}-{password}-saved.pdf"));
            let saved = save(&mut h, &src, &out, password, "folio-0000000000000001").unwrap_or_else(|e| panic!("{name} with {password:?}: {e:?}"));
            assert!(saved.incremental);
            let bytes = std::fs::read(&out).unwrap();
            assert!(bytes.starts_with(&original), "{name}: an update keeps the original bytes");
            let clear = |needle: &str| bytes.windows(needle.len()).any(|w| w == needle.as_bytes());
            assert!(!clear("A private note") && !clear("folio-0000000000000001"), "{name}: what was added is encrypted too");
            // It asks as it did, and takes both passwords as it did
            let asks = !name.ends_with("-owner");
            assert_eq!(open(&mut h, doc, &out, "").is_err(), asks, "{name}");
            for p in if asks { vec!["reader", "owner"] } else { vec!["owner"] } {
                doc += 1;
                open(&mut h, doc, &out, p).unwrap_or_else(|e| panic!("{name} saved with {password:?}, opened with {p}: {e:?}"));
                assert_eq!(lifted(&mut h, doc), ["folio-0000000000000001"]);
                assert!(words(&mut h, doc, 0).contains("Protected page 1"));
            }
            doc += 1;
            // …and in another reader (which knows nothing of Folio's workers)
            if let Some(text) = pdftotext(&out, "reader") {
                assert_eq!(text.contains("walrus"), asks, "{name}: poppler with the reader's password");
                assert_eq!(pdftotext(&out, "").unwrap().contains("walrus"), !asks, "{name}: poppler with none");
            }
        }
    }
}

/// The document's text as poppler reads it with `password` ("" if it won't open), if installed
fn pdftotext(pdf: &Path, password: &str) -> Option<String> {
    let mut c = std::process::Command::new("pdftotext");
    if !password.is_empty() {
        c.args(["-upw", password]);
    }
    let o = c.arg(pdf).arg("-").output().ok()?;
    Some(String::from_utf8_lossy(&o.stdout).into_owned())
}

/// The sample with its cross-reference table's place wrong: pdfium finds it by reading the whole
/// file, and a save has to write the whole file again
fn broken(mut bytes: Vec<u8>) -> Vec<u8> {
    let at = bytes.windows(9).rposition(|w| w == b"startxref").unwrap() + 10;
    bytes.truncate(at);
    bytes.extend_from_slice(b"9\n%%EOF\n");
    bytes
}

/// `out` was saved from a protected file: it asks, and both passwords still open it
fn still_locked(h: &mut Harness, doc: &mut DocId, out: &Path, nm: &str, what: &str) {
    *doc += 1;
    assert_eq!(open(h, *doc, out, ""), Err(OpenError::Password), "{what}: still asks");
    for p in ["reader", "owner"] {
        *doc += 1;
        assert!(open(h, *doc, out, p).is_ok(), "{what}: {p} still opens it");
        assert_eq!(lifted(h, *doc), [nm]);
    }
    if let Some(text) = pdftotext(out, "reader") {
        assert!(text.contains("walrus"), "{what}: poppler reads it");
    }
}

/// A file pdfium had to repair is written whole, where a lost password or lost protection could
/// slip in: it comes out protected with the same passwords, whichever of them opened it
#[test]
fn a_whole_rewrite_keeps_both_passwords() {
    let mut h = harness!(1);
    let mut doc = 1;
    for kind in KINDS {
        let bytes = broken(std::fs::read(sample(kind)).unwrap());
        let src = PathBuf::from(h.file(&format!("{kind}-broken.pdf"), &bytes));
        for password in ["reader", "owner"] {
            let out = h.dir.join(format!("{kind}-{password}-whole.pdf"));
            let saved = save(&mut h, &src, &out, password, "folio-0000000000000002").unwrap();
            assert!(!saved.incremental);
            still_locked(&mut h, &mut doc, &out, "folio-0000000000000002", &format!("{kind} written whole with {password}"));
        }
    }
}

/// Without an `/ID`, pdfium would write a damaged file under new keys, made from the one
/// password it has: refused. An update of a sound one keeps the keys it has.
#[test]
fn a_rewrite_that_would_lose_a_password_is_refused() {
    let mut h = harness!(1);
    let mut doc = 100;
    let mut bytes = std::fs::read(sample("aes-256")).unwrap();
    let at = bytes.windows(3).rposition(|w| w == b"/ID").unwrap();
    bytes[at + 1] = b'X';
    let sound = PathBuf::from(h.file("no-id.pdf", &bytes));
    let damaged = PathBuf::from(h.file("no-id-broken.pdf", &broken(bytes)));
    for password in ["reader", "owner"] {
        let out = h.dir.join(format!("no-id-{password}.pdf"));
        assert!(save(&mut h, &sound, &out, password, "folio-0000000000000004").unwrap().incremental);
        still_locked(&mut h, &mut doc, &out, "folio-0000000000000004", &format!("no /ID, updated with {password}"));
        let out = h.dir.join(format!("no-id-broken-{password}.pdf"));
        let refused = save(&mut h, &damaged, &out, password, "folio-0000000000000004");
        assert_eq!(refused.map(|_| ()).map_err(|e| e.0), Err(SaveError::Protected), "with {password}");
        assert!(!out.exists(), "nothing is left behind");
    }
}

#[test]
fn a_save_without_the_password_writes_nothing() {
    let mut h = harness!(1);
    let out = h.dir.join("no.pdf");
    assert_eq!(save(&mut h, &sample("aes-128"), &out, "nope", "folio-0000000000000003").unwrap_err().0, SaveError::Open);
    assert!(!out.exists());
}
