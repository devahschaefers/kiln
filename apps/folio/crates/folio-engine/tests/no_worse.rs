//! Files with a fault of their own, or that say something unusual: a save never does worse by
//! them than pdfium's own update did (what Folio saved before `finish.rs`; `Before` is what it
//! did with each). Every one that was saved is saved, by an update if it was one, and a valid
//! signature stays valid.
//!
//! The samples are in fixtures/faults: `sig-…` signed by a test key, `main-…` saved by a Folio
//! from before (some signed or protected, their metadata left open), `h-…` hostile. The rest are
//! named for what's odd about them.

#[macro_use]
mod common;

use common::*;
use folio_engine::markup::PageMarks;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Before {
    Update,
    Whole,
    Not,
}
use Before::*;

const FAULTS: &[(&str, Before)] = &[
    // Signed: the old save broke the last two
    ("sig-xs", Update),
    ("sig-os", Update),
    ("sig-xsnoendobj", Update),
    ("sig-xsnotype", Update),
    ("sig-tail", Update),
    ("sig-junk", Update),
    ("sig-first1", Whole),
    ("main-sig-os", Update),
    ("main-sig-xs", Update),
    // Metadata that lies open though the file says it's encrypted, or only seems to
    ("aes-oo-openxmp", Update),
    ("aes-u-openxmp", Not),
    ("rc4-oo-openxmp-xs", Update),
    ("main-brk-aes-oo", Update),
    ("main-brk-rc4-oo", Update),
    ("main-aes-oo", Update),
    ("aes-oo-lenref-cr", Update),
    // A place past the end of the file
    ("stray-aes-oo", Update),
    ("stray-rc4-oo", Update),
    // A cross-reference with four thousand million rows
    ("h-w000", Update),
    ("h-hyb-w000", Update),
    // One other readers stumble over
    ("main-none-o-os-1", Update),
    ("rev2-nosize", Update),
    ("rev2-xs-noendobj", Update),
    ("rev2-xs-notype", Update),
    ("tail3000", Update),
    ("tail5000", Whole),
    ("first1", Whole),
    ("pagetype-ind", Update),
    ("brk-infoind", Whole),
    ("aes-oo-gens", Not),
    // An object whose own generation isn't the one its cross-reference gives, in one other readers
    // stumble over: a page's content, a field, an attached file; the last two as an old Folio
    // saved them
    ("g-head1-content-notype", Update),
    ("g-head1-field-notype", Update),
    ("g-head1-file-notype", Update),
    ("g-row1-content-nosize", Update),
    ("sig-headgen-notype", Update),
    ("main-gen-xs", Update),
    ("main-genrow-xs", Update),
    // It says it has four million objects
    ("big-size-notype", Update),
    ("big-size-nosize", Update),
    // Another program's newer metadata, left open in a protected file
    ("aes-oo-newer", Update),
    ("rc4-oo-newer", Update),
    // Words that don't belong in the `/Info`; a page's content that has lost its dictionary's end
    ("brk-infodict", Whole),
    ("brk-signdict", Whole),
];

fn fault(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/faults").join(format!("{name}.pdf"))
}

/// What a program says of a file, on both its outputs; None if it isn't here
fn ask(program: &str, args: &[&str], file: &Path) -> Option<(bool, String)> {
    match Command::new(program).args(args).arg(file).output() {
        Ok(o) => Some((o.status.success(), String::from_utf8_lossy(&[o.stdout, o.stderr].concat()).into_owned())),
        Err(_) => {
            eprintln!("skipped: no {program}");
            None
        }
    }
}

fn put(n: u32) -> PageMarks {
    PageMarks { stamps: vec![stamp(&format!("folio-000000000000000{n}"))], drop: vec![] }
}

fn mine(pages: &[Vec<String>]) -> Vec<usize> {
    pages.iter().map(|p| p.iter().filter(|a| a.starts_with("folio-")).count()).collect()
}

fn saved_as_before(h: &mut Harness, name: &str, src: &Path, before: Before) {
    let password = if name.contains("-u-") { "usr" } else { "" };
    let p = format!("--password={password}");
    let bytes = std::fs::read(src).unwrap();
    let signed = |f: &Path| ask("pdfsig", &[], f).is_some_and(|(_, s)| s.contains("Signature is Valid"));
    let sound = |f: &Path| ask("qpdf", &["--check", &p], f).is_some_and(|(ok, _)| ok);
    let (was_signed, was_sound) = (signed(src), sound(src));
    let theirs = listed(h, src, password).unwrap();
    assert!(!name.starts_with("sig-") || was_signed || ask("pdfsig", &[], src).is_none(), "{name} is signed to begin with");
    let already = mine(&theirs)[0];
    let all = contents(src, password);
    let mut from = src.to_path_buf();
    // Put on, changed, taken off again
    for (n, marks, want) in [(1, put(1), 1), (2, put(2), 1), (3, PageMarks { stamps: vec![], drop: vec![] }, 0)] {
        let what = format!("{name}, save {n}");
        let out = h.dir.join(format!("{name}-{n}.pdf"));
        let saved = save(h, &from, &out, password, vec![(0, marks)]).unwrap_or_else(|e| panic!("{what}: {e:?}"));
        let b = std::fs::read(&out).unwrap();
        // (Only a file pdfium has to repair, or whose numbers were used before, is written whole)
        assert!(saved.incremental || (n == 1 && before != Update), "{what}: an update");
        if was_signed || (name.starts_with("sig-") || name.starts_with("main-sig-")) {
            assert!(b.starts_with(&bytes), "{what}: every signed byte is where it was");
        }
        if was_signed {
            assert!(signed(&out), "{what}: its signature holds");
        }
        let now = listed(h, &out, password).unwrap();
        assert_eq!(mine(&now)[0], want, "{what} (it had {already})");
        assert_eq!(now.iter().map(Vec::len).sum::<usize>() - mine(&now).iter().sum::<usize>(), theirs.iter().map(Vec::len).sum::<usize>() - mine(&theirs).iter().sum::<usize>(), "{what}: theirs are all there");
        assert_eq!(contents(&out, password), all, "{what}: all that's in it is there");
        assert!(b.len() < bytes.len() + 40_000 * n, "{what}: {} bytes, from {}", b.len(), bytes.len());
        // As sound as it was, or better: what pdfium wrote has nothing wrong with it any more
        if was_sound || name.starts_with("main-") || name.starts_with("h-") || name.contains("xs-no") || name.starts_with("sig-xsno") {
            if let Some((ok, said)) = ask("qpdf", &["--check", &p], &out) {
                assert!(ok, "{what}: qpdf: {said}");
            }
        }
        from = out;
    }
    // Nothing to write: still a file others call right
    let out = h.dir.join(format!("{name}-same.pdf"));
    save(h, &from, &out, password, vec![]).unwrap_or_else(|e| panic!("{name}, unchanged: {e:?}"));
    assert_eq!(contents(&out, password), all, "{name}, unchanged");
    if was_sound {
        assert!(sound(&out), "{name}, unchanged: {:?}", ask("qpdf", &["--check", &p], &out));
    }
    if let (Some((_, was)), Some((_, now))) = (ask("pdftotext", &["-upw", password, "-q"], src), ask("pdftotext", &["-upw", password, "-q"], &from)) {
        // (they write beside the file they read)
        let text = |f: &Path| std::fs::read_to_string(f.with_extension("txt")).unwrap_or_default();
        assert_eq!((was, now), (String::new(), String::new()), "{name}");
        let there = all.iter().any(|l| l.contains("SECRETTEXT page 2"));
        assert!(!there || text(&from).contains("SECRETTEXT page 2"), "{name}: {:?}", text(&from));
    }
    assert_eq!(std::fs::read(src).unwrap(), bytes, "{name}: the original is untouched");
}

fn some(part: usize) {
    let mut h = harness!(1);
    for (name, before) in FAULTS.iter().skip(part).step_by(3) {
        // (a copy: nothing is written beside the samples)
        let src = PathBuf::from(h.file(&format!("{name}.pdf"), &std::fs::read(fault(name)).unwrap()));
        saved_as_before(&mut h, name, &src, *before);
    }
}

#[test]
fn faulty_files_are_saved_no_worse_than_before_1() {
    some(0);
}

#[test]
fn faulty_files_are_saved_no_worse_than_before_2() {
    some(1);
}

#[test]
fn faulty_files_are_saved_no_worse_than_before_3() {
    some(2);
}

/// Where the file says object `num` is, if qpdf is here to tell
fn place(f: &Path, num: u32) -> Option<usize> {
    let (_, s) = ask("qpdf", &["--show-xref"], f)?;
    let row = s.lines().find(|l| l.starts_with(&format!("{num}/"))).unwrap_or_else(|| panic!("no {num} in {s}"));
    row.rsplit(' ').next()?.parse().ok()
}

/// Metadata an old Folio left open gives way to the encrypted copy it was made from; what another
/// program wrote since then doesn't, whatever it left open
#[test]
fn open_metadata_gives_way_only_to_what_says_the_same() {
    let mut h = harness!(1);
    for (name, closes) in [("main-aes-oo", true), ("aes-oo-newer", false), ("rc4-oo-newer", false)] {
        let src = PathBuf::from(h.file(&format!("{name}.pdf"), &std::fs::read(fault(name)).unwrap()));
        let out = h.dir.join(format!("{name}-out.pdf"));
        save(&mut h, &src, &out, "", vec![(0, put(1))]).unwrap();
        let (Some(was), Some(now)) = (place(&src, 13), place(&out, 13)) else { return };
        assert_eq!(was != now, closes, "{name}: at {was}, then at {now}");
        let b = std::fs::read(&out).unwrap();
        assert!(!closes || now < was, "{name}: an earlier copy");
        assert!(b[now..].starts_with(b"13 0 obj"), "{name}");
    }
}

/// Streams whose dictionary names a /Length, or a /Type, of something else before its own, as the
/// parameters of a filter may
#[test]
fn a_length_within_a_streams_dictionary_isnt_its_own() {
    let mut h = harness!(1);
    let words = b"BT /F1 24 Tf 72 700 Td (SECRETTEXT page 1) Tj ET";
    let content = |inner: &str| [format!("<<{inner}/Length {}>>\nstream\n", words.len()).as_bytes(), words, b"\nendstream"].concat();
    for (name, inner) in [("nested-length", "/A<</Length 5/Type/Metadata>>"), ("nested-parms", "/DecodeParms[<</Length 3 0 R>>]"), ("nested-string", "/A(/Length 5 \\) <<)")] {
        let objects = [
            b"<</Type/Catalog/Pages 2 0 R>>".to_vec(),
            b"<</Type/Pages/Kids[3 0 R]/Count 1>>".to_vec(),
            b"<</Type/Page/Parent 2 0 R/MediaBox[0 0 612 792]/Contents 4 0 R/Resources<</Font<</F1 5 0 R>>>>>>".to_vec(),
            content(inner),
            b"<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>".to_vec(),
        ];
        let mut b = b"%PDF-1.7\n".to_vec();
        let mut rows = String::from("0000000000 65535 f \n");
        for (i, o) in objects.iter().enumerate() {
            rows += &format!("{:010} 00000 n \n", b.len());
            b.extend(format!("{} 0 obj\n", i + 1).as_bytes());
            b.extend(o);
            b.extend(b"\nendobj\n");
        }
        let at = b.len();
        b.extend(format!("xref\n0 6\n{rows}trailer\n<</Size 6/Root 1 0 R>>\nstartxref\n{at}\n%%EOF\n").as_bytes());
        let src = PathBuf::from(h.file(&format!("{name}.pdf"), &b));
        saved_as_before(&mut h, name, &src, Update);
    }
}

/// Rows that unpack to a quarter of a gigabyte from a few hundred KB, in a hybrid file's stream
#[test]
fn a_cross_reference_that_unpacks_without_end_is_left_behind() {
    let mut h = harness!(1);
    const ROWS: usize = 255 << 20;
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::new(6));
    let zeros = vec![0; 1 << 20];
    for _ in 0..ROWS >> 20 {
        z.write_all(&zeros).unwrap();
    }
    let bomb = z.finish().unwrap();
    let mut b = std::fs::read(fault("h-hyb-w000")).unwrap();
    let find = |b: &[u8], w: &[u8]| b.windows(w.len()).position(|x| x == w).unwrap();
    // The hostile stream is replaced by one at the end, before a new table
    let at = b.len();
    b.extend(format!("20 0 obj\n<< /Type /XRef /Size 5 /W [0 1 0] /Index [0 {ROWS}] /Filter /FlateDecode /Length {} >>\nstream\n", bomb.len()).as_bytes());
    b.extend(&bomb);
    b.extend(b"\nendstream\nendobj\n");
    let table = find(&b[..at], b"\nxref\n") + 1;
    let mut end = b[table..at].to_vec();
    let from = find(&end, b"/XRefStm ") + 9;
    let to = from + find(&end[from..], b" ");
    end.splice(from..to, at.to_string().into_bytes());
    let start = find(&end, b"startxref\n") + 10;
    end.truncate(start);
    end.extend(format!("{}\n%%EOF\n", b.len()).as_bytes());
    b.extend(end);
    let src = PathBuf::from(h.file("bomb.pdf", &b));
    let out = h.dir.join("bomb-out.pdf");
    let t = std::time::Instant::now();
    let saved = save(&mut h, &src, &out, "", vec![(0, put(1))]).unwrap();
    assert!(saved.incremental && t.elapsed().as_secs() < 15, "{:?}", t.elapsed());
    assert_eq!(mine(&listed(&mut h, &out, "").unwrap())[0], 1);
}
