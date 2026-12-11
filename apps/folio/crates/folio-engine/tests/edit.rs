//! Marking up through real workers and the real pdfium: edits drawn into a worker's copy, read
//! back from a file, and saved into a file other readers show (docs/EDITING.md).

#[macro_use]
mod common;

use common::*;
use folio_engine::markup::{PathCmd, Rgba, SaveError, Stamp, VPath};
use folio_engine::*;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const RED: u32 = 0xE0_10_10_FF;

/// A red box over the top half of `rect`
fn red_box(nm: &str, rect: [f32; 4], page: (f32, f32)) -> Stamp {
    let (w, h) = ((rect[2] - rect[0]) * page.0, (rect[3] - rect[1]) * page.1);
    let cmds = vec![PathCmd::Move(0., 0.), PathCmd::Line(w, 0.), PathCmd::Line(w, h / 2.), PathCmd::Line(0., h / 2.), PathCmd::Close];
    Stamp {
        nm: nm.into(),
        rect,
        contents: "Hello".into(),
        meta: format!("{{\"kind\":\"text\",\"nm\":\"{nm}\"}}"),
        paths: vec![VPath { cmds, fill: Some(RED), stroke: None }],
        image: None,
    }
}

/// An 8 x 4 image: the left half opaque blue, the right half clear
fn half_blue() -> Rgba {
    let mut px = Vec::new();
    for _ in 0..4 {
        for x in 0..8 {
            px.extend_from_slice(if x < 4 { &[20, 40, 230, 255] } else { &[255, 255, 255, 0] });
        }
    }
    Rgba { w: 8, h: 4, px: Arc::new(px) }
}

fn signature(nm: &str, rect: [f32; 4]) -> Stamp {
    Stamp { nm: nm.into(), rect, contents: String::new(), meta: "{\"kind\":\"sig\"}".into(), paths: vec![], image: Some(half_blue()) }
}

/// Skip events until `f` takes one
fn until<T>(h: &Harness, mut f: impl FnMut(Event) -> Option<T>) -> T {
    loop {
        if let Some(t) = f(h.next()) {
            return t;
        }
    }
}

fn open(h: &mut Harness, doc: DocId, path: &Path) -> bool {
    h.pool.send(0, &ToWorker::Open { doc, path: path.to_path_buf() });
    until(h, |e| match e {
        Event::Opened { doc: d, editable, .. } if d == doc => Some(editable),
        Event::OpenFailed { doc: d, message, .. } if d == doc => panic!("{} didn't open: {message}", path.display()),
        _ => None,
    })
}

fn render(h: &mut Harness, doc: DocId, page: u32, w: u32, ht: u32) -> Bitmap {
    static ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let id = ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let spec = RenderSpec { page, page_w: w, page_h: ht, region: Region::Full, night: false, rotation: 0 };
    h.pool.send(0, &ToWorker::Render { id, doc, spec });
    until(h, |e| match e {
        Event::Rendered { id: i, bitmap, .. } if i == id => Some(bitmap),
        Event::Failed { id: i, message, .. } if i == id => panic!("render failed: {message}"),
        _ => None,
    })
}

fn lift(h: &mut Harness, doc: DocId, page: u32) -> Vec<folio_engine::markup::Lifted> {
    h.pool.send(0, &ToWorker::Lift { doc, page });
    until(h, |e| match e {
        Event::Lifted { doc: d, page: p, items, .. } if d == doc && p == page => Some(items),
        _ => None,
    })
}

fn save(h: &mut Harness, src: &Path, out: &Path, pages: Vec<(u32, Vec<Stamp>)>) -> Result<folio_engine::markup::Saved, (SaveError, String)> {
    h.pool.send(0, &ToWorker::Save { id: 5, src: src.into(), out: out.into(), pages });
    until(h, |e| match e {
        Event::Saved { id: 5, result, .. } => Some(result),
        _ => None,
    })
}

/// Pixels in a region (fractions of the bitmap) that pass `f` (given r, g, b)
fn count(b: &Bitmap, r: [f32; 4], f: impl Fn(u8, u8, u8) -> bool) -> usize {
    let (x0, y0) = ((r[0] * b.w as f32) as u32, (r[1] * b.h as f32) as u32);
    let (x1, y1) = ((r[2] * b.w as f32) as u32, (r[3] * b.h as f32) as u32);
    let mut n = 0;
    for y in y0..y1 {
        for x in x0..x1 {
            let i = ((y * b.w + x) * 4) as usize;
            let (bl, g, rd) = (b.data[i], b.data[i + 1], b.data[i + 2]);
            n += usize::from(f(rd, g, bl));
        }
    }
    n
}

fn red(r: u8, g: u8, b: u8) -> bool {
    r > 180 && g < 80 && b < 80
}

fn blue(r: u8, g: u8, b: u8) -> bool {
    b > 180 && r < 80 && g < 100
}

const LETTER: (f32, f32) = (612., 792.);
const BOX: [f32; 4] = [0.5, 0.05, 0.9, 0.25];
const SIG: [f32; 4] = [0.1, 0.6, 0.3, 0.7];

#[test]
fn edits_draw_into_a_workers_copy_and_go_again() {
    let mut h = harness!(1);
    let path = PathBuf::from(h.file("tiny.pdf", &tiny_pdf()));
    assert!(open(&mut h, 1, &path), "a plain file is editable");
    let before = render(&mut h, 1, 0, 306, 396);
    assert_eq!(count(&before, BOX, red), 0);

    h.pool.send(0, &ToWorker::Markup { doc: 1, page: 0, stamps: Some(vec![red_box("folio-0000000000000001", BOX, LETTER), signature("folio-0000000000000002", SIG)]) });
    let on = render(&mut h, 1, 0, 306, 396);
    // The box's top half is red, its bottom half isn't
    let top = [BOX[0] + 0.02, BOX[1] + 0.01, BOX[2] - 0.02, (BOX[1] + BOX[3]) / 2. - 0.01];
    let bottom = [BOX[0] + 0.02, (BOX[1] + BOX[3]) / 2. + 0.01, BOX[2] - 0.02, BOX[3] - 0.01];
    let area = |r: [f32; 4]| ((r[2] - r[0]) * 306. * (r[3] - r[1]) * 396.) as usize;
    assert!(count(&on, top, red) > area(top) * 9 / 10, "box drawn");
    assert_eq!(count(&on, bottom, red), 0);
    // The signature's left half is blue, its right half shows the page through
    let left = [SIG[0] + 0.01, SIG[1] + 0.01, (SIG[0] + SIG[2]) / 2. - 0.01, SIG[3] - 0.01];
    let right = [(SIG[0] + SIG[2]) / 2. + 0.01, SIG[1] + 0.01, SIG[2] - 0.01, SIG[3] - 0.01];
    assert!(count(&on, left, blue) > area(left) * 9 / 10, "image drawn");
    assert_eq!(count(&on, right, blue), 0, "clear pixels stay clear");
    // A worker's own edits aren't the file's
    assert!(lift(&mut h, 1, 0).is_empty());

    // Changed: the old ones go
    h.pool.send(0, &ToWorker::Markup { doc: 1, page: 0, stamps: Some(vec![signature("folio-0000000000000002", SIG)]) });
    let changed = render(&mut h, 1, 0, 306, 396);
    assert_eq!(count(&changed, top, red), 0);
    assert!(count(&changed, left, blue) > 0);
    // Back to the file as it is
    h.pool.send(0, &ToWorker::Markup { doc: 1, page: 0, stamps: None });
    assert_eq!(render(&mut h, 1, 0, 306, 396).data, before.data);
}

#[test]
fn saved_edits_reopen_lift_and_replace() {
    let mut h = harness!(1);
    let src = PathBuf::from(h.file("tiny.pdf", &tiny_pdf()));
    let original = std::fs::read(&src).unwrap();
    let out = h.dir.join("tiny-saved.pdf");
    let stamps = vec![red_box("folio-00000000000000aa", BOX, LETTER), signature("folio-00000000000000bb", SIG)];
    let saved = save(&mut h, &src, &out, vec![(0, stamps)]).expect("saved");
    assert!(saved.incremental, "a sound file gets an update appended");
    assert_eq!(saved.bytes, std::fs::metadata(&out).unwrap().len());
    assert_eq!(std::fs::read(&src).unwrap(), original, "the source is untouched");
    assert!(std::fs::read(&out).unwrap().starts_with(&original), "an update keeps the original bytes");

    assert!(open(&mut h, 2, &out));
    let items = lift(&mut h, 2, 0);
    assert_eq!(items.len(), 2);
    let b = items.iter().find(|i| i.nm == "folio-00000000000000aa").expect("box read back");
    assert!(b.meta.contains("\"kind\":\"text\""));
    for (got, want) in b.rect.iter().zip(BOX) {
        assert!((got - want).abs() < 1e-3, "{:?} vs {BOX:?}", b.rect);
    }
    assert!(b.image.is_none());
    let s = items.iter().find(|i| i.nm == "folio-00000000000000bb").expect("signature read back");
    let img = s.image.as_ref().expect("its image");
    assert_eq!((img.w, img.h), (8, 4));
    assert_eq!(&img.px[..4], &[20, 40, 230, 255], "opaque pixel");
    assert_eq!(img.px[4 * 7 + 3], 0, "clear pixel");
    let shown = render(&mut h, 2, 0, 306, 396);
    assert!(count(&shown, BOX, red) > 0);
    assert!(count(&shown, SIG, blue) > 0);

    // Editing the saved file: its own edits hide behind the worker's
    h.pool.send(0, &ToWorker::Markup { doc: 2, page: 0, stamps: Some(vec![]) });
    let hidden = render(&mut h, 2, 0, 306, 396);
    assert_eq!(count(&hidden, BOX, red) + count(&hidden, SIG, blue), 0);
    assert_eq!(lift(&mut h, 2, 0).len(), 2, "hidden, not gone");
    h.pool.send(0, &ToWorker::Markup { doc: 2, page: 0, stamps: None });
    assert!(count(&render(&mut h, 2, 0, 306, 396), BOX, red) > 0);

    // Saved again with one edit left: the file holds just that one
    let again = h.dir.join("tiny-again.pdf");
    save(&mut h, &out, &again, vec![(0, vec![signature("folio-00000000000000bb", SIG)])]).expect("saved again");
    assert!(open(&mut h, 3, &again));
    let items = lift(&mut h, 3, 0);
    assert_eq!(items.iter().map(|i| i.nm.as_str()).collect::<Vec<_>>(), ["folio-00000000000000bb"]);
    let shown = render(&mut h, 3, 0, 306, 396);
    assert_eq!(count(&shown, BOX, red), 0);
    assert!(count(&shown, SIG, blue) > 0);

    // Another reader shows them too
    if let Some(png) = pdftoppm(&out, &h.dir) {
        let (w, ht, px) = png;
        let b = Bitmap { w, h: ht, data: px };
        assert!(count(&b, BOX, red) > 0, "poppler shows the box");
        assert!(count(&b, SIG, blue) > 0, "poppler shows the signature");
    }
}

/// Page 1 of `pdf` as poppler draws it (BGRA), if poppler is installed
fn pdftoppm(pdf: &Path, dir: &Path) -> Option<(u32, u32, Vec<u8>)> {
    let stem = dir.join("poppler");
    let ok = std::process::Command::new("pdftoppm").args(["-r", "36", "-f", "1", "-l", "1", "-singlefile"]).arg(pdf).arg(&stem).status().ok()?.success();
    if !ok {
        return None;
    }
    // A binary PPM: P6, width, height, 255, then RGB
    let bytes = std::fs::read(stem.with_extension("ppm")).ok()?;
    let mut fields = Vec::new();
    let mut i = 0;
    while fields.len() < 4 {
        while bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let s = i;
        while !bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        fields.push(String::from_utf8_lossy(&bytes[s..i]).into_owned());
    }
    let (w, h): (u32, u32) = (fields[1].parse().ok()?, fields[2].parse().ok()?);
    let rgb = &bytes[i + 1..];
    let px = rgb.as_chunks::<3>().0.iter().flat_map(|p| [p[2], p[1], p[0], 255]).collect();
    Some((w, h, px))
}

#[test]
fn a_damaged_file_is_saved_whole() {
    let mut h = harness!(1);
    // The cross-reference points nowhere: pdfium repairs the file to read it
    let mut bytes = tiny_pdf();
    let at = bytes.windows(9).rposition(|w| w == b"startxref").unwrap() + 10;
    bytes[at] = b'9';
    let src = PathBuf::from(h.file("damaged.pdf", &bytes));
    let out = h.dir.join("damaged-saved.pdf");
    let saved = save(&mut h, &src, &out, vec![(0, vec![red_box("folio-0000000000000003", BOX, LETTER)])]).expect("saved");
    assert!(!saved.incremental, "a repaired file is written whole");
    assert!(open(&mut h, 1, &out));
    assert_eq!(lift(&mut h, 1, 0).len(), 1);
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)
}

#[test]
fn a_document_that_forbids_changes_is_left_alone() {
    let mut h = harness!(1);
    let src = fixture("locked.pdf");
    assert!(!open(&mut h, 1, &src), "says it can't be edited");
    let out = h.dir.join("locked-saved.pdf");
    let err = save(&mut h, &src, &out, vec![(0, vec![red_box("folio-0000000000000004", BOX, (300., 200.))])]).unwrap_err();
    assert_eq!(err.0, SaveError::Forbidden);
    assert!(!out.exists(), "nothing written");
}

#[test]
fn an_encrypted_document_that_allows_notes_saves() {
    let mut h = harness!(1);
    let src = fixture("annotatable.pdf");
    assert!(open(&mut h, 1, &src));
    let out = h.dir.join("annotatable-saved.pdf");
    save(&mut h, &src, &out, vec![(0, vec![red_box("folio-0000000000000005", BOX, (300., 200.))])]).expect("saved");
    assert!(open(&mut h, 2, &out));
    let items = lift(&mut h, 2, 0);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].nm, "folio-0000000000000005", "strings read back through the encryption");
    assert!(count(&render(&mut h, 2, 0, 300, 200), BOX, red) > 0);
}

#[test]
fn save_refuses_to_write_over_a_file() {
    let mut h = harness!(1);
    let src = PathBuf::from(h.file("tiny.pdf", &tiny_pdf()));
    let out = PathBuf::from(h.file("there.pdf", b"already here"));
    let err = save(&mut h, &src, &out, vec![(0, vec![])]).unwrap_err();
    assert_eq!(err.0, SaveError::Write);
    assert_eq!(std::fs::read(&out).unwrap(), b"already here");
}

#[test]
fn a_big_edit_keeps_its_place_among_small_messages() {
    let mut h = harness!(1);
    let path = PathBuf::from(h.file("tiny.pdf", &tiny_pdf()));
    open(&mut h, 1, &path);
    // 1000 x 500 opaque blue: 2 MB, far past what a socket holds
    let img = Rgba { w: 1000, h: 500, px: Arc::new([20u8, 40, 230, 255].repeat(500_000)) };
    let big = Stamp { image: Some(img), ..signature("folio-0000000000000009", SIG) };
    let t = std::time::Instant::now();
    h.pool.send(0, &ToWorker::Markup { doc: 1, page: 0, stamps: Some(vec![big]) });
    assert!(t.elapsed() < std::time::Duration::from_millis(50), "sending doesn't wait for the worker");
    // Sent after it, so drawn with it
    let b = render(&mut h, 1, 0, 306, 396);
    let right = [(SIG[0] + SIG[2]) / 2. + 0.01, SIG[1] + 0.01, SIG[2] - 0.01, SIG[3] - 0.01];
    assert!(count(&b, right, blue) > 0);
}
