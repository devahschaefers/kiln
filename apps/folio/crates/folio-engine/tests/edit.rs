//! Marking up through real workers and the real pdfium: edits drawn into a worker's copy, read
//! back from a file, and saved into a file other readers show (docs/EDITING.md).

#[macro_use]
mod common;

use common::*;
use folio_engine::markup::{AnnotKey, PageMarks, PathCmd, Rgba, SaveError, Stamp, Sub, VPath};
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
        ..Stamp::default()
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
    Stamp { nm: nm.into(), rect, contents: String::new(), meta: "{\"kind\":\"sig\"}".into(), paths: vec![], image: Some(half_blue()), ..Stamp::default() }
}

fn marks(stamps: Vec<Stamp>) -> PageMarks {
    PageMarks { stamps, drop: vec![] }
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
    h.pool.send(0, &ToWorker::Open { doc, path: path.to_path_buf(), password: None });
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
    save_marks(h, src, out, pages.into_iter().map(|(p, stamps)| (p, PageMarks { stamps, drop: vec![] })).collect())
}

fn save_marks(h: &mut Harness, src: &Path, out: &Path, pages: Vec<(u32, PageMarks)>) -> Result<folio_engine::markup::Saved, (SaveError, String)> {
    h.pool.send(0, &ToWorker::Save { id: 5, src: src.into(), out: out.into(), password: None, pages });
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

    h.pool.send(0, &ToWorker::Markup { doc: 1, page: 0, marks: Some(marks(vec![red_box("folio-0000000000000001", BOX, LETTER), signature("folio-0000000000000002", SIG)])) });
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
    h.pool.send(0, &ToWorker::Markup { doc: 1, page: 0, marks: Some(marks(vec![signature("folio-0000000000000002", SIG)])) });
    let changed = render(&mut h, 1, 0, 306, 396);
    assert_eq!(count(&changed, top, red), 0);
    assert!(count(&changed, left, blue) > 0);
    // Back to the file as it is
    h.pool.send(0, &ToWorker::Markup { doc: 1, page: 0, marks: None });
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
    h.pool.send(0, &ToWorker::Markup { doc: 2, page: 0, marks: Some(marks(vec![])) });
    let hidden = render(&mut h, 2, 0, 306, 396);
    assert_eq!(count(&hidden, BOX, red) + count(&hidden, SIG, blue), 0);
    assert_eq!(lift(&mut h, 2, 0).len(), 2, "hidden, not gone");
    h.pool.send(0, &ToWorker::Markup { doc: 2, page: 0, marks: None });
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
    pdftoppm_at(pdf, dir, 36)
}

fn pdftoppm_at(pdf: &Path, dir: &Path, dpi: u32) -> Option<(u32, u32, Vec<u8>)> {
    let stem = dir.join("poppler");
    let ok = std::process::Command::new("pdftoppm").args(["-r", &dpi.to_string(), "-f", "1", "-l", "1", "-singlefile"]).arg(pdf).arg(&stem).status().ok()?.success();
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
    h.pool.send(0, &ToWorker::Markup { doc: 1, page: 0, marks: Some(marks(vec![big])) });
    assert!(t.elapsed() < std::time::Duration::from_millis(50), "sending doesn't wait for the worker");
    // Sent after it, so drawn with it
    let b = render(&mut h, 1, 0, 306, 396);
    let right = [(SIG[0] + SIG[2]) / 2. + 0.01, SIG[1] + 0.01, SIG[2] - 0.01, SIG[3] - 0.01];
    assert!(count(&b, right, blue) > 0);
}

// --- M2: text markup, ink, shapes, notes; other apps' annotations ------------------------------

/// A box of the page (fractions) as a path in content points from `rect`'s corner
fn box_path(b: [f32; 4], rect: [f32; 4], page: (f32, f32)) -> Vec<PathCmd> {
    let (x0, y0) = ((b[0] - rect[0]) * page.0, (b[1] - rect[1]) * page.1);
    let (x1, y1) = ((b[2] - rect[0]) * page.0, (b[3] - rect[1]) * page.1);
    vec![PathCmd::Move(x0, y0), PathCmd::Line(x1, y0), PathCmd::Line(x1, y1), PathCmd::Line(x0, y1), PathCmd::Close]
}

const HL: [f32; 4] = [0.05, 0.6, 0.6, 0.63];
const UL: [f32; 4] = [0.05, 0.10, 0.45, 0.13];
const SO: [f32; 4] = [0.05, 0.15, 0.45, 0.18];
const INK: [f32; 4] = [0.55, 0.05, 0.9, 0.2];
const SQ: [f32; 4] = [0.55, 0.25, 0.9, 0.4];
const CI: [f32; 4] = [0.55, 0.45, 0.9, 0.6];
const NOTE: [f32; 4] = [0.05, 0.25, 0.09, 0.28];
const CYAN_HALF: u32 = 0x00C0_FF80;
const GREEN: u32 = 0x10C0_10FF;
const BLUE: u32 = 0x1010_E0FF;
const YELLOW: u32 = 0xF0D0_10FF;

/// One of each of M2's kinds on a letter page
fn m2_stamps() -> Vec<Stamp> {
    let p = LETTER;
    let nm = |i: u32| format!("folio-00000000000001{i:02x}");
    let markup = |i, sub, q: [f32; 4], line: Option<(f32, f32)>, color| {
        // A highlight fills the line's box; an underline or strike-out is a band across it
        let band = line.map_or(q, |(a, b)| [q[0], q[1] + (q[3] - q[1]) * a, q[2], q[1] + (q[3] - q[1]) * b]);
        Stamp {
            nm: nm(i),
            rect: q,
            meta: format!("{{\"kind\":\"mark{i}\"}}"),
            paths: vec![VPath { cmds: box_path(band, q, p), fill: Some(color), stroke: None }],
            sub,
            quads: vec![q],
            color,
            ..Stamp::default()
        }
    };
    let (iw, ih) = ((INK[2] - INK[0]) * p.0, (INK[3] - INK[1]) * p.1);
    let ink = Stamp {
        nm: nm(4),
        rect: INK,
        meta: "{\"kind\":\"ink\"}".into(),
        paths: vec![VPath { cmds: vec![PathCmd::Move(4., 4.), PathCmd::Line(iw - 4., ih - 4.), PathCmd::Line(iw - 4., 4.)], fill: None, stroke: Some((RED, 4.)) }],
        sub: Sub::Ink,
        ink: vec![vec![(4., 4.), (iw - 4., ih - 4.), (iw - 4., 4.)]],
        color: RED,
        width: 4.,
        ..Stamp::default()
    };
    let (sw, sh) = ((SQ[2] - SQ[0]) * p.0, (SQ[3] - SQ[1]) * p.1);
    let inset = |w: f32, h: f32| vec![PathCmd::Move(2., 2.), PathCmd::Line(w - 2., 2.), PathCmd::Line(w - 2., h - 2.), PathCmd::Line(2., h - 2.), PathCmd::Close];
    let square = Stamp {
        nm: nm(5),
        rect: SQ,
        meta: "{\"kind\":\"rect\"}".into(),
        paths: vec![VPath { cmds: inset(sw, sh), fill: Some(GREEN), stroke: Some((BLUE, 4.)) }],
        sub: Sub::Square,
        color: BLUE,
        fill: Some(GREEN),
        width: 4.,
        ..Stamp::default()
    };
    let (cw, ch) = ((CI[2] - CI[0]) * p.0, (CI[3] - CI[1]) * p.1);
    let circle = Stamp {
        nm: nm(6),
        rect: CI,
        meta: "{\"kind\":\"oval\"}".into(),
        paths: vec![VPath { cmds: inset(cw, ch), fill: None, stroke: Some((BLUE, 4.)) }],
        sub: Sub::Circle,
        color: BLUE,
        width: 4.,
        ..Stamp::default()
    };
    let note = Stamp {
        nm: nm(7),
        rect: NOTE,
        contents: "A note — “for later”".into(),
        meta: r#"{"v":1,"kind":"note","text":"stale"}"#.into(),
        paths: vec![VPath { cmds: box_path(NOTE, NOTE, p), fill: Some(YELLOW), stroke: None }],
        sub: Sub::Note,
        color: YELLOW,
        ..Stamp::default()
    };
    vec![
        markup(1, Sub::Highlight, HL, None, CYAN_HALF),
        markup(2, Sub::Underline, UL, Some((0.8, 1.)), RED),
        markup(3, Sub::StrikeOut, SO, Some((0.45, 0.55)), BLUE),
        ink,
        square,
        circle,
        note,
    ]
}

fn green(r: u8, g: u8, b: u8) -> bool {
    g > 150 && r < 80 && b < 80
}

fn yellow(r: u8, g: u8, b: u8) -> bool {
    r > 200 && g > 170 && b < 80
}

/// What the page shows of each M2 kind (`b` a render of the whole page)
fn shows_m2(b: &Bitmap, who: &str) {
    // The highlight is see-through: light cyan over the paper, dark cyan over the black box
    let light = |r: u8, g: u8, bl: u8| bl > 220 && g > 190 && (100..170).contains(&r);
    let dark = |r: u8, g: u8, bl: u8| r < 30 && (60..140).contains(&g) && (90..160).contains(&bl);
    assert!(count(b, [0.06, 0.605, 0.14, 0.625], light) > 0, "{who}: highlight over paper");
    assert!(count(b, [0.2, 0.605, 0.45, 0.625], dark) > 0, "{who}: highlight over ink, which shows through");
    assert!(count(b, [0.06, 0.125, 0.44, 0.13], red) > 0, "{who}: underline");
    assert_eq!(count(b, [0.06, 0.1, 0.44, 0.115], red), 0, "{who}: underline only at the bottom");
    assert!(count(b, [0.06, 0.16, 0.44, 0.17], blue) > 0, "{who}: strike-out");
    assert!(count(b, INK, red) > 0, "{who}: ink");
    assert!(count(b, [0.6, 0.3, 0.85, 0.35], green) > 0, "{who}: square's inside");
    assert!(count(b, SQ, blue) > 0, "{who}: square's border");
    assert!(count(b, CI, blue) > 0, "{who}: circle");
    assert_eq!(count(b, [0.65, 0.5, 0.8, 0.55], blue), 0, "{who}: circle's inside is clear");
    assert!(count(b, NOTE, yellow) > 0, "{who}: note");
}

#[test]
fn m2_kinds_draw_save_lift_and_show_in_poppler() {
    let mut h = harness!(1);
    let src = PathBuf::from(h.file("tiny.pdf", &tiny_pdf()));
    assert!(open(&mut h, 1, &src));
    h.pool.send(0, &ToWorker::Markup { doc: 1, page: 0, marks: Some(marks(m2_stamps())) });
    shows_m2(&render(&mut h, 1, 0, 612, 792), "pdfium, drawing");
    assert!(lift(&mut h, 1, 0).is_empty(), "a worker's own edits aren't the file's");

    let out = h.dir.join("m2.pdf");
    let saved = save(&mut h, &src, &out, vec![(0, m2_stamps())]).expect("saved");
    assert!(saved.incremental);
    let bytes = std::fs::read(&out).unwrap();
    for key in ["/Highlight", "/Underline", "/StrikeOut", "/Ink", "/Square", "/Circle", "/Text", "/QuadPoints", "/InkList", "/IC", "/AP", "/FolioEdit"] {
        assert!(bytes.windows(key.len()).any(|w| w == key.as_bytes()), "the file has {key}");
    }
    assert!(open(&mut h, 2, &out));
    let items = lift(&mut h, 2, 0);
    assert_eq!(items.len(), 7, "all read back as Folio's");
    assert!(items.iter().all(|i| i.theirs.is_none() && i.nm.starts_with("folio-") && i.image.is_none()));
    let note = items.iter().find(|i| i.meta.contains("\"note\"")).unwrap();
    assert!(note.meta.contains("A note — “for later”") && !note.meta.contains("stale"));
    let ink = items.iter().find(|i| i.meta.contains("\"ink\"")).unwrap();
    for (got, want) in ink.rect.iter().zip(INK) {
        assert!((got - want).abs() < 1e-3, "{:?}", ink.rect);
    }
    shows_m2(&render(&mut h, 2, 0, 612, 792), "pdfium, saved");
    if let Some((w, ht, px)) = pdftoppm_at(&out, &h.dir, 72) {
        shows_m2(&Bitmap { w, h: ht, data: px }, "poppler");
    }
    // Saved again with the note alone: the rest go, the note stays
    let again = h.dir.join("m2-again.pdf");
    let note = m2_stamps().pop().unwrap();
    save(&mut h, &out, &again, vec![(0, vec![note])]).expect("saved again");
    assert!(open(&mut h, 3, &again));
    assert_eq!(lift(&mut h, 3, 0).len(), 1);
}

/// A letter page with other apps' annotations: a highlight (with its own look and a popup), a
/// note, a link, and a highlight hidden by its flags
fn theirs_pdf() -> Vec<u8> {
    let ap = "0 0.8 0 rg 50 700 200 20 re f";
    pdf(vec![
        "<< /Type /Catalog /Pages 2 0 R >>".into(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".into(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Annots [4 0 R 5 0 R 6 0 R 7 0 R 9 0 R] >>".into(),
        "<< /Type /Annot /Subtype /Highlight /Rect [50 700 250 720] /QuadPoints [50 720 250 720 50 700 250 700] /C [0 0.8 0] /Contents (Their words) /Popup 5 0 R /AP << /N 8 0 R >> >>".into(),
        "<< /Type /Annot /Subtype /Popup /Rect [300 600 500 700] /Parent 4 0 R >>".into(),
        "<< /Type /Annot /Subtype /Text /Rect [400 740 420 760] /Contents (Their note) /C [1 0.85 0] >>".into(),
        "<< /Type /Annot /Subtype /Link /Rect [50 50 150 70] /Border [0 0 0] /A << /S /URI /URI (https://example.com) >> >>".into(),
        format!("<< /Type /XObject /Subtype /Form /BBox [50 700 250 720] /Length {} >>\nstream\n{ap}\nendstream", ap.len()),
        "<< /Type /Annot /Subtype /Highlight /F 2 /Rect [50 600 250 620] /QuadPoints [50 620 250 620 50 600 250 600] /C [1 0 0] >>".into(),
    ])
}

/// Their highlight's place, as fractions of the page
const THEIR_HL: [f32; 4] = [50. / 612., 72. / 792., 250. / 612., 92. / 792.];

#[test]
fn other_apps_annotations_are_listed_hidden_and_taken_off() {
    let mut h = harness!(1);
    let src = PathBuf::from(h.file("theirs.pdf", &theirs_pdf()));
    let original = std::fs::read(&src).unwrap();
    assert!(open(&mut h, 1, &src));
    let items = lift(&mut h, 1, 0);
    // The highlight and the note; not the popup, the link, or the hidden one
    let theirs: Vec<_> = items.iter().filter_map(|i| i.theirs.clone()).collect();
    assert_eq!(theirs.len(), 2, "{items:?}");
    let hl = theirs.iter().find(|t| t.key.subtype == 9).expect("their highlight");
    assert_eq!((hl.key.index, hl.contents.as_str()), (0, "Their words"));
    let note = theirs.iter().find(|t| t.key.subtype == 1).expect("their note");
    assert_eq!((note.key.index, note.contents.as_str()), (2, "Their note"));
    let r = items.iter().find(|i| i.theirs.as_ref().is_some_and(|t| t.key.index == 0)).unwrap().rect;
    assert!(r.iter().zip(THEIR_HL).all(|(a, b)| (a - b).abs() < 1e-3), "{r:?}");
    assert!(count(&render(&mut h, 1, 0, 612, 792), THEIR_HL, green) > 0, "theirs shows");

    // Taken off in the worker's copy (with an edit of Folio's beside it), then back
    let drop = vec![hl.key];
    h.pool.send(0, &ToWorker::Markup { doc: 1, page: 0, marks: Some(PageMarks { stamps: vec![red_box("folio-0000000000000201", BOX, LETTER)], drop: drop.clone() }) });
    let off = render(&mut h, 1, 0, 612, 792);
    assert_eq!(count(&off, THEIR_HL, green), 0, "hidden");
    assert!(count(&off, BOX, red) > 0);
    assert_eq!(lift(&mut h, 1, 0).iter().filter(|i| i.theirs.is_some()).count(), 2, "hidden in the copy, still the file's");
    h.pool.send(0, &ToWorker::Markup { doc: 1, page: 0, marks: Some(marks(vec![])) });
    assert!(count(&render(&mut h, 1, 0, 612, 792), THEIR_HL, green) > 0, "shown again");

    // Saved without it: it and its popup go, the note and the link stay
    let out = h.dir.join("theirs-saved.pdf");
    save_marks(&mut h, &src, &out, vec![(0, PageMarks { stamps: vec![red_box("folio-0000000000000202", BOX, LETTER)], drop })]).expect("saved");
    assert_eq!(std::fs::read(&src).unwrap(), original);
    assert!(open(&mut h, 2, &out));
    let items = lift(&mut h, 2, 0);
    assert_eq!(items.iter().filter(|i| i.theirs.is_none()).count(), 1);
    let left: Vec<_> = items.iter().filter_map(|i| i.theirs.as_ref()).collect();
    assert_eq!(left.len(), 1);
    assert_eq!((left[0].key.subtype, left[0].contents.as_str()), (1, "Their note"));
    assert_eq!(count(&render(&mut h, 2, 0, 612, 792), THEIR_HL, green), 0);
    let bytes = std::fs::read(&out).unwrap();
    assert!(bytes.starts_with(&original), "an update; their objects are still in the file's first part");
    if let Some((w, ht, px)) = pdftoppm_at(&out, &h.dir, 72) {
        let b = Bitmap { w, h: ht, data: px };
        assert_eq!(count(&b, THEIR_HL, green), 0, "poppler doesn't show it either");
        assert!(count(&b, BOX, red) > 0);
    }

    // A key that doesn't match what's there (another annotation in its place): nothing written
    let wrong = AnnotKey { index: 2, subtype: 9, rect: hl.key.rect };
    let out2 = h.dir.join("theirs-wrong.pdf");
    let err = save_marks(&mut h, &src, &out2, vec![(0, PageMarks { stamps: vec![], drop: vec![wrong] })]).unwrap_err();
    assert_eq!(err.0, SaveError::Other);
    assert!(!out2.exists());
    // A link is never theirs to take off
    let link = AnnotKey { index: 3, subtype: 2, rect: [50., 50., 150., 70.] };
    assert!(save_marks(&mut h, &src, &out2, vec![(0, PageMarks { stamps: vec![], drop: vec![link] })]).is_err());
    assert!(!out2.exists());
}
