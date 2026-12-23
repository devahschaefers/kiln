//! What a save writes is a correct PDF, not merely one pdfium opens again: for every layout
//! (cross-reference tables and streams, object streams, linearized) and cipher, the update
//! appended is well formed, what was encrypted stays encrypted (the XMP metadata too), and other
//! readers find no fault. The samples come from fixtures/make-structures.py.
//!
//! The checks here share nothing with the engine's own (`finish.rs`). qpdf and Ghostscript
//! (`FOLIO_GS`, or `gs`) add theirs where they're installed.

#[macro_use]
mod common;

use common::*;
use folio_engine::markup::{AnnotKey, PageMarks, PathCmd, SaveError, Saved, Stamp, VPath};
use folio_engine::*;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

const CIPHERS: [&str; 7] = ["clear", "rc4-40", "rc4-128", "aes-128", "aes-256", "aes-128-open", "aes-256-open"];
const LAYOUTS: [&str; 4] = ["table", "packed", "web", "webpacked"];

fn sample(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/structures").join(format!("{name}.pdf"))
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

fn pw(s: &str) -> Option<Password> {
    (!s.is_empty()).then(|| Password::new(s).unwrap())
}

fn save(h: &mut Harness, src: &Path, out: &Path, password: &str, pages: Vec<(u32, PageMarks)>) -> Result<Saved, (SaveError, String)> {
    h.pool.send(0, &ToWorker::Save { id: 9, src: src.into(), out: out.into(), password: pw(password), pages });
    loop {
        if let Event::Saved { result, .. } = h.next() {
            return result;
        }
    }
}

/// Opens it and answers each page's annotations as Folio lists them: its own by name, others' by
/// what they say
fn listed(h: &mut Harness, path: &Path, password: &str) -> Result<Vec<Vec<String>>, OpenError> {
    static DOC: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
    let doc = DOC.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    h.pool.send(0, &ToWorker::Open { doc, path: path.into(), password: pw(password) });
    let pages = loop {
        match h.next() {
            Event::Opened { doc: d, pages, .. } if d == doc => break pages,
            Event::OpenFailed { doc: d, error, .. } if d == doc => return Err(error),
            _ => {}
        }
    };
    let mut out = Vec::new();
    for page in 0..pages {
        h.pool.send(0, &ToWorker::Lift { doc, page });
        out.push(loop {
            if let Event::Lifted { doc: d, page: p, items, .. } = h.next() {
                if d == doc && p == page {
                    break items.into_iter().map(|i| i.theirs.map_or(i.nm, |t| t.contents)).collect();
                }
            }
        });
    }
    Ok(out)
}

// --- a look at the bytes ----------------------------------------------------------------------------

fn find(b: &[u8], what: &[u8], from: usize) -> Option<usize> {
    b[from..].windows(what.len()).position(|w| w == what).map(|i| i + from)
}

fn rfind(b: &[u8], what: &[u8]) -> Option<usize> {
    b.windows(what.len()).rposition(|w| w == what)
}

/// The whole numbers a piece of the file starts with
fn numbers(b: &[u8]) -> Vec<usize> {
    let end = b.iter().position(|c| !(c.is_ascii_digit() || c.is_ascii_whitespace())).unwrap_or(b.len());
    std::str::from_utf8(&b[..end]).unwrap().split_whitespace().map(|n| n.parse().unwrap()).collect()
}

/// The numbers in the array (or the number) `key` names in a dictionary's text
fn key(dict: &[u8], key: &str) -> Vec<usize> {
    let at = find(dict, key.as_bytes(), 0).unwrap_or_else(|| panic!("no {key} in {}", String::from_utf8_lossy(dict))) + key.len();
    let at = at + dict[at..].iter().position(|c| !b" [\r\n".contains(c)).unwrap();
    numbers(&dict[at..])
}

/// Every object the file's last cross-reference section lists: its number and place
fn last_section(b: &[u8], what: &str) -> Vec<(usize, usize)> {
    assert!(b.trim_ascii_end().ends_with(b"%%EOF"), "{what}: ends as it should");
    let at = numbers(&b[rfind(b, b"startxref").unwrap() + 9..])[0];
    let mut out = Vec::new();
    if b[at..].starts_with(b"xref") {
        let trailer = find(b, b"trailer", at).unwrap();
        let mut lines = std::str::from_utf8(&b[at + 4..trailer]).unwrap().lines().filter(|l| !l.trim().is_empty());
        while let Some(l) = lines.next() {
            let n = numbers(l.as_bytes());
            for i in 0..n[1] {
                let e: Vec<&str> = lines.next().unwrap().split_whitespace().collect();
                if e[2] == "n" {
                    out.push((n[0] + i, e[0].parse().unwrap()));
                }
            }
        }
    } else {
        // A cross-reference stream: an object like any other, that says what it is
        let own = numbers(&b[at..]);
        let start = find(b, b"stream", at).unwrap();
        let dict = &b[at..start];
        assert!(find(dict, b"/Type /XRef", 0).or(find(dict, b"/Type/XRef", 0)).is_some(), "{what}: its cross-reference stream has a type");
        let len = key(dict, "/Length")[0];
        let data = start + 6 + b[start + 6..].iter().position(|c| *c == b'\n').unwrap() + 1;
        let rest: Vec<&[u8]> = b[data + len..].split(|c| c.is_ascii_whitespace()).filter(|w| !w.is_empty()).take(2).collect();
        assert_eq!(rest, [&b"endstream"[..], b"endobj"], "{what}: its cross-reference stream ends as an object does");
        let w = key(dict, "/W");
        let size = key(dict, "/Size")[0];
        let mut rows = b[data..data + len].chunks(w.iter().sum());
        for run in key(dict, "/Index").chunks(2) {
            for i in 0..run[1] {
                let row = rows.next().unwrap();
                let num = |from: usize, n: usize| row[from..from + n].iter().fold(0usize, |v, c| v << 8 | *c as usize);
                assert!(run[0] + i < size, "{what}: /Size covers every number");
                assert_eq!(num(0, w[0]), 1, "{what}: a save writes no packed objects");
                out.push((run[0] + i, num(w[0], w[1])));
            }
        }
        assert!(rows.next().is_none());
        assert!(out.contains(&(own[0], at)), "{what}: it lists itself");
    }
    out
}

/// Everything legible in the file: its bytes, and every stream that unpacks as it lies there
fn legible(b: &[u8]) -> Vec<u8> {
    let mut out = b.to_vec();
    let mut at = 0;
    while let Some(i) = find(b, b"stream", at) {
        at = i + 6;
        let data = at + b[at..].iter().take(2).take_while(|c| b"\r\n".contains(c)).count();
        let _ = flate2::read::ZlibDecoder::new(&b[data..]).take(1 << 20).read_to_end(&mut out);
    }
    out
}

fn has(b: &[u8], what: &str) -> bool {
    find(b, what.as_bytes(), 0).is_some()
}

fn gs() -> Option<PathBuf> {
    let gs = std::env::var_os("FOLIO_GS").map_or_else(|| "gs".into(), PathBuf::from);
    Command::new(&gs).arg("--version").output().ok()?.status.success().then_some(gs)
}

/// `out`, saved from `src`, is sound: its own structure, what may be read in it, and other
/// readers' opinion. Answers its text once unlocked, if qpdf is there to do it.
fn sound(src: &[u8], out: &Path, cipher: &str, incremental: bool, what: &str) -> Option<Vec<u8>> {
    let b = std::fs::read(out).unwrap();
    if incremental {
        assert!(b.starts_with(src), "{what}: an update keeps the original's bytes");
    }
    let section = last_section(&b, what);
    assert!(!section.is_empty());
    for (n, at) in section {
        let head = numbers(&b[at..]);
        assert_eq!(head[0], n, "{what}: object {n} is where it's said to be");
        assert!(b[at..].trim_ascii_start().splitn(3, |c| *c == b' ').nth(2).unwrap().starts_with(b"obj"), "{what}: object {n}");
    }
    // The metadata is as private as it was, and so is all that Folio added
    let text = legible(&b);
    // (A file that says its metadata is open may mean the document's alone: as it was, then)
    let was = legible(src);
    let open = |s: &str| cipher == "clear" || (cipher.ends_with("-open") && has(&was, s));
    for s in ["Secret title of the document", "Secret title of page 2"] {
        assert_eq!(has(&text, s), open(s), "{what}: {s:?}");
    }
    assert!(!cipher.ends_with("-open") || open("Secret title of the document"));
    if cipher != "clear" {
        for secret in ["A private note", "folio-", "Their note", "Structure page", "Secret title in the Info"] {
            assert!(!has(&text, secret), "{what}: {secret:?} can be read without the password");
        }
    }
    if let Some(gs) = gs() {
        let mut c = Command::new(gs);
        if cipher != "clear" {
            c.arg("-sPDFPassword=reader");
        }
        let o = c.args(["-q", "-dNOPAUSE", "-dBATCH", "-sDEVICE=nullpage"]).arg(out).output().unwrap();
        let said = String::from_utf8_lossy(&[o.stdout, o.stderr].concat()).into_owned();
        assert!(o.status.success() && said.trim().is_empty(), "{what}: Ghostscript: {said}");
    }
    let clear = out.with_extension("clear");
    let mut unlocked = None;
    for password in if cipher == "clear" { vec![""] } else { vec!["reader", "owner"] } {
        let p = format!("--password={password}");
        let Ok(o) = Command::new("qpdf").args(["--check", &p]).arg(out).output() else {
            eprintln!("skipped: no qpdf");
            return None;
        };
        // (3: warnings)
        assert_eq!(o.status.code(), Some(0), "{what}: qpdf --check with {password:?}: {}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
        assert_eq!(String::from_utf8_lossy(&o.stdout).contains("not encrypted"), cipher == "clear", "{what}");
        let o = Command::new("qpdf").args([&p, "--decrypt", "--stream-data=uncompress", "--object-streams=disable"]).arg(out).arg(&clear).output().unwrap();
        assert!(o.status.success(), "{what}: {}", String::from_utf8_lossy(&o.stderr));
        let t = std::fs::read(&clear).unwrap();
        for kept in ["Secret title of the document", "Secret title of page 2", "Secret title in the Info", "Structure page 3", "Their note"] {
            assert!(has(&t, kept), "{what}: {kept:?} is still there with {password:?}");
        }
        unlocked = Some(t);
    }
    unlocked
}

fn put(nm: &str) -> PageMarks {
    PageMarks { stamps: vec![stamp(nm)], drop: vec![] }
}

/// Their highlight, as Folio names one to take off
const HIGHLIGHT: AnnotKey = AnnotKey { index: 0, subtype: 9, rect: [50., 700., 250., 720.] };

/// Saved, changed and saved again, then its marks taken off: each one sound, each its own update
fn three_saves(h: &mut Harness, name: &str, cipher: &str) {
    let src = sample(name);
    let password = if cipher == "clear" { "" } else { "reader" };
    let bytes = std::fs::read(&src).unwrap();
    let step = |h: &mut Harness, n: u32, from: &Path, password: &str, pages: Vec<(u32, PageMarks)>, want: [&[&str]; 3]| {
        let what = format!("{name}, save {n}");
        let out = h.dir.join(format!("{name}-{n}.pdf"));
        let before = std::fs::read(from).unwrap();
        let saved = save(h, from, &out, password, pages).unwrap_or_else(|e| panic!("{what}: {e:?}"));
        assert!(saved.incremental, "{what}: an update");
        assert_eq!(saved.bytes, std::fs::metadata(&out).unwrap().len());
        let text = sound(&before, &out, cipher, true, &what);
        assert_eq!(listed(h, &out, password).unwrap(), want, "{what}");
        if !password.is_empty() {
            assert_eq!(listed(h, &out, ""), Err(OpenError::Password), "{what}: still asks");
        }
        (out, text)
    };
    let first = PageMarks { stamps: vec![stamp("folio-0000000000000001")], drop: vec![HIGHLIGHT] };
    let (one, text) = step(h, 1, &src, password, vec![(0, first), (1, put("folio-0000000000000002"))], [&["Their note", "folio-0000000000000001"], &["folio-0000000000000002"], &[]]);
    if let Some(t) = text {
        assert!(has(&t, "folio-0000000000000001") && !has(&t, "Their words"), "{name}: their highlight is off the page");
    }
    // (the other password, where there is one)
    let other = if password.is_empty() { "" } else { "owner" };
    let (two, _) = step(h, 2, &one, other, vec![(1, put("folio-0000000000000003")), (2, put("folio-0000000000000004"))], [&["Their note", "folio-0000000000000001"], &["folio-0000000000000003"], &["folio-0000000000000004"]]);
    let none = || PageMarks { stamps: vec![], drop: vec![] };
    let (_, text) = step(h, 3, &two, password, vec![(0, none()), (1, none()), (2, none())], [&["Their note"], &[], &[]]);
    if let Some(t) = text {
        assert!(!has(&t, "folio-"), "{name}: nothing of Folio's is left on its pages");
    }
    assert_eq!(std::fs::read(&src).unwrap(), bytes, "{name}: the original is untouched");
}

fn every_layout(cipher: &str) {
    let mut h = harness!(1);
    for layout in LAYOUTS {
        three_saves(&mut h, &format!("{cipher}-{layout}"), cipher);
    }
}

#[test]
fn updates_of_unprotected_files_are_sound() {
    every_layout("clear");
}

#[test]
fn updates_of_rc4_files_are_sound() {
    every_layout("rc4-40");
    every_layout("rc4-128");
}

#[test]
fn updates_of_aes_128_files_are_sound() {
    every_layout("aes-128");
    every_layout("aes-128-open");
}

#[test]
fn updates_of_aes_256_files_are_sound() {
    every_layout("aes-256");
    every_layout("aes-256-open");
}

#[test]
fn updates_of_hybrid_files_and_reused_numbers_are_sound() {
    let mut h = harness!(1);
    three_saves(&mut h, "clear-hybrid", "clear");
    three_saves(&mut h, "clear-reused", "clear");
}

/// Its cross-reference is lost, so the file is written whole: the metadata stays as private
#[test]
fn a_damaged_file_written_whole_is_sound() {
    let mut h = harness!(1);
    let mut whole = 0;
    for cipher in CIPHERS {
        for layout in LAYOUTS {
            let name = format!("{cipher}-{layout}");
            let mut bytes = std::fs::read(sample(&name)).unwrap();
            bytes.truncate(rfind(&bytes, b"startxref").unwrap());
            bytes.extend_from_slice(b"startxref\n9\n%%EOF\n");
            let src = PathBuf::from(h.file(&format!("{name}-damaged.pdf"), &bytes));
            for password in if cipher == "clear" { vec![""] } else { vec!["reader", "owner"] } {
                if listed(&mut h, &src, password).is_err() {
                    // (pdfium can't repair a protected file whose objects are packed: not opened,
                    // so never saved)
                    assert!(cipher != "clear" && layout.ends_with("packed"), "{name} opens");
                    continue;
                }
                let out = h.dir.join(format!("{name}-{password}-whole.pdf"));
                let what = format!("{name}, damaged, with {password:?}");
                let saved = save(&mut h, &src, &out, password, vec![(0, put("folio-0000000000000005"))]).unwrap_or_else(|e| panic!("{what}: {e:?}"));
                assert!(!saved.incremental, "{what}");
                sound(&bytes, &out, cipher, false, &what);
                assert_eq!(listed(&mut h, &out, password).unwrap()[0], ["Their words", "Their note", "folio-0000000000000005"], "{what}");
                whole += 1;
            }
        }
    }
    assert!(whole >= 26, "{whole}");
}

/// Bytes before the header (a mail gateway's, a server's): places in the file count from the
/// header, and what's saved starts with it
#[test]
fn a_file_with_something_before_its_header_is_sound() {
    let mut h = harness!(1);
    for name in ["clear-table", "clear-packed", "aes-256-packed"] {
        let (cipher, password) = if name.starts_with("clear") { ("clear", "") } else { ("aes-256", "reader") };
        let bytes = std::fs::read(sample(name)).unwrap();
        let src = PathBuf::from(h.file(&format!("{name}-late.pdf"), &[b"HTTP/1.1 200 OK\r\n\r\n", &bytes[..]].concat()));
        let out = h.dir.join(format!("{name}-late-saved.pdf"));
        let saved = save(&mut h, &src, &out, password, vec![(0, put("folio-0000000000000006"))]).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        sound(&bytes, &out, cipher, saved.incremental, name);
        assert_eq!(listed(&mut h, &out, password).unwrap()[0].len(), 3);
    }
}

/// Files saved by a Folio that left pdfium's work as it was (`old-…`: metadata open, or its
/// `/Filter` lost; a cross-reference stream that isn't one): the next save puts them right
#[test]
fn what_an_earlier_folio_spoiled_is_put_right() {
    let mut h = harness!(1);
    for (name, cipher, password) in [("old-aes-256-table", "aes-256", "reader"), ("old-aes-128-packed", "aes-128", "owner"), ("old-clear-packed", "clear", "")] {
        let bytes = std::fs::read(sample(name)).unwrap();
        let out = h.dir.join(format!("{name}-again.pdf"));
        let saved = save(&mut h, &sample(name), &out, password, vec![(1, put("folio-0000000000000007"))]).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        assert!(!saved.incremental, "{name}: only a new file is without what was left open");
        sound(&bytes, &out, cipher, false, name);
        let marks = listed(&mut h, &out, password).unwrap();
        assert_eq!((marks[0].len(), marks[1].as_slice()), (3, &["folio-0000000000000007".to_string()][..]), "{name}");
        // …and the save after that is an update again
        let next = h.dir.join(format!("{name}-next.pdf"));
        assert!(save(&mut h, &out, &next, password, vec![(2, put("folio-0000000000000008"))]).unwrap().incremental, "{name}");
        sound(&std::fs::read(&out).unwrap(), &next, cipher, true, name);
    }
}
