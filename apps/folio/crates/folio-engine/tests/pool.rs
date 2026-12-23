//! The pool against real worker processes and the real pdfium (fetched by script/fetch-pdfium),
//! on a small PDF written here.

use folio_engine::*;
#[macro_use]
mod common;

use common::*;

/// Two 600 x 800 pages: on page 1 a link to page 2 halfway down and a web link along the
/// bottom; an outline of two entries, the first with a child
fn linked_pdf() -> Vec<u8> {
    pdf(vec![
        "<< /Type /Catalog /Pages 2 0 R /Outlines 7 0 R >>".into(),
        "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".into(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 600 800] /Annots [5 0 R 6 0 R] >>".into(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 600 800] >>".into(),
        "<< /Type /Annot /Subtype /Link /Rect [60 700 300 760] /Dest [4 0 R /XYZ 0 400 0] >>".into(),
        "<< /Type /Annot /Subtype /Link /Rect [0 0 600 100] /A << /S /URI /URI (https://example.com/x) >> >>".into(),
        "<< /Type /Outlines /First 8 0 R /Last 9 0 R /Count 2 >>".into(),
        "<< /Title (Intro) /Parent 7 0 R /Next 9 0 R /Dest [3 0 R /XYZ 0 800 0] /First 10 0 R /Last 10 0 R /Count 1 >>".into(),
        "<< /Title (Second\n  part) /Parent 7 0 R /Prev 8 0 R /Dest [4 0 R /Fit] >>".into(),
        "<< /Title (Intro detail) /Parent 8 0 R /Dest [4 0 R /XYZ 0 200 0] >>".into(),
    ])
}

#[test]
fn workers_open_size_and_render_into_shared_memory() {
    let mut h = harness!(2);
    let path = h.file("tiny.pdf", &tiny_pdf());
    let mut ready = 0;
    while ready < 2 {
        if let Event::Ready { .. } = h.next() {
            ready += 1;
        }
    }
    h.pool.send(0, &ToWorker::Open { doc: 1, path: path.into(), password: None });
    let Event::Opened { pages, first, .. } = h.next() else { panic!("not opened") };
    assert_eq!((pages, first), (3, (612., 792.)));

    h.pool.send(0, &ToWorker::Sizes { doc: 1, start: 0, end: 3 });
    let Event::Sizes { start, sizes, .. } = h.next() else { panic!("no sizes") };
    assert_eq!((start, sizes), (0, vec![(612., 792.), (792., 612.), (200., 100.)]));

    // Page 1 at 1/4 size: the box (100,100)-(300,400) in points, y up from the bottom
    let spec = RenderSpec { page: 0, page_w: 153, page_h: 198, region: Region::Full, night: false, rotation: 0 };
    h.pool.send(0, &ToWorker::Render { id: 7, doc: 1, spec });
    let Event::Rendered { id, bitmap, .. } = h.next() else { panic!("not rendered") };
    assert_eq!((id, bitmap.w, bitmap.h, bitmap.data.len()), (7, 153, 198, 153 * 198 * 4));
    let px = |x: usize, y: usize| &bitmap.data[(y * 153 + x) * 4..][..4];
    assert_eq!(px(5, 5), &[255, 255, 255, 255], "white paper, opaque");
    // Inside the box: x 25..75, y (792-400)/4=98 .. (792-100)/4=173
    assert_eq!(px(50, 130), &[0, 0, 0, 255], "the black box");

    // A tile of the same page at 4x: the box's top-left corner region
    let spec = RenderSpec { page: 0, page_w: 2448, page_h: 3168, region: Region::Tile { x: 300, y: 1500, w: 256, h: 256 }, night: false, rotation: 0 };
    h.pool.send(1, &ToWorker::Open { doc: 1, path: h.dir.join("tiny.pdf"), password: None });
    let Event::Opened { worker: 1, .. } = h.next() else { panic!("worker 1 didn't open") };
    h.pool.send(1, &ToWorker::Render { id: 8, doc: 1, spec });
    let Event::Rendered { id: 8, bitmap, .. } = h.next() else { panic!("tile not rendered") };
    // Box left edge at x=400 (100pt*4), top at y=(792-400)*4=1568: tile pixel (150, 100) is inside
    let px = |x: usize, y: usize| bitmap.data[(y * 256 + x) * 4];
    assert_eq!(px(150, 100), 0);
    assert_eq!(px(50, 20), 255, "left of and above the box");
}

#[test]
fn cancelled_requests_come_back_cancelled_or_done_never_lost() {
    let mut h = harness!(1);
    let path = h.file("tiny.pdf", &tiny_pdf());
    h.pool.send(0, &ToWorker::Open { doc: 1, path: path.into(), password: None });
    for id in 1..=20u64 {
        let spec = RenderSpec { page: (id % 3) as u32, page_w: 400, page_h: 400, region: Region::Full, night: false, rotation: 0 };
        h.pool.send(0, &ToWorker::Render { id, doc: 1, spec });
    }
    for id in (1..=20u64).filter(|i| i % 2 == 0) {
        h.pool.cancel(0, id);
    }
    let mut answered = std::collections::HashSet::new();
    while answered.len() < 20 {
        match h.next() {
            Event::Rendered { id, .. } => {
                assert!(answered.insert(id));
            }
            Event::Cancelled { id, .. } | Event::Failed { id, .. } => {
                assert!(id % 2 == 0, "only cancelled ones may be dropped");
                assert!(answered.insert(id));
            }
            _ => {}
        }
    }
}

#[test]
fn a_killed_worker_is_reported_and_respawns() {
    let mut h = harness!(1);
    let Event::Ready { life: 1, .. } = h.next() else { panic!("not ready") };
    h.pool.kill(0);
    loop {
        if let Event::Died { worker: 0, life: 1 } = h.next() {
            break;
        }
    }
    h.pool.respawn(0).unwrap();
    let Event::Ready { life: 2, .. } = h.next() else { panic!("no second life") };
    let path = h.file("tiny.pdf", &tiny_pdf());
    h.pool.send(0, &ToWorker::Open { doc: 4, path: path.into(), password: None });
    assert!(matches!(h.next(), Event::Opened { doc: 4, pages: 3, .. }));
}

#[test]
fn bad_files_fail_calmly() {
    let mut h = harness!(1);
    let missing = h.dir.join("nope.pdf");
    let junk = h.file("junk.pdf", b"this is not a pdf at all");
    h.pool.send(0, &ToWorker::Open { doc: 1, path: missing, password: None });
    h.pool.send(0, &ToWorker::Open { doc: 2, path: junk.into(), password: None });
    let mut got = Vec::new();
    while got.len() < 2 {
        if let Event::OpenFailed { doc, error, .. } = h.next() {
            got.push((doc, error));
        }
    }
    assert_eq!(got, vec![(1, OpenError::NotFound), (2, OpenError::NotPdf)]);
    // A render for a document that never opened fails instead of hanging
    let spec = RenderSpec { page: 0, page_w: 10, page_h: 10, region: Region::Full, night: false, rotation: 0 };
    h.pool.send(0, &ToWorker::Render { id: 1, doc: 2, spec });
    loop {
        if let Event::Failed { id: 1, .. } = h.next() {
            break;
        }
    }
}

#[test]
#[cfg_attr(target_os = "macos", ignore = "APFS refuses file names that aren't UTF-8 (EILSEQ)")]
fn a_file_whose_name_isnt_utf8_opens() {
    use std::os::unix::ffi::OsStrExt;
    let mut h = harness!(1);
    let path = h.dir.join(std::ffi::OsStr::from_bytes(b"caf\xe9 \xff.pdf"));
    std::fs::write(&path, tiny_pdf()).unwrap();
    assert!(path.to_str().is_none());
    h.pool.send(0, &ToWorker::Open { doc: 3, path, password: None });
    loop {
        match h.next() {
            Event::Opened { doc: 3, pages, .. } => {
                assert_eq!(pages, 3);
                break;
            }
            Event::OpenFailed { message, .. } => panic!("didn't open: {message}"),
            _ => {}
        }
    }
}

#[test]
fn the_outline_and_links_come_back_with_their_targets() {
    use folio_engine::protocol::{Dest, LinkTarget};
    let mut h = harness!(1);
    let path = h.file("linked.pdf", &linked_pdf());
    h.pool.send(0, &ToWorker::Open { doc: 1, path: path.into(), password: None });
    h.pool.send(0, &ToWorker::Outline { doc: 1 });
    h.pool.send(0, &ToWorker::Links { doc: 1, page: 0 });
    let (mut outline, mut links) = (None, None);
    while outline.is_none() || links.is_none() {
        match h.next() {
            Event::Outline { doc: 1, items, .. } => outline = Some(items),
            Event::Links { doc: 1, page: 0, links: l, .. } => links = Some(l),
            Event::OpenFailed { message, .. } => panic!("{message}"),
            _ => {}
        }
    }
    let outline: Vec<(u16, String, Option<Dest>)> = outline.unwrap().into_iter().map(|i| (i.level, i.title, i.dest)).collect();
    assert_eq!(
        outline,
        vec![
            (0, "Intro".into(), Some(Dest { page: 0, y: Some(0.) })),
            (1, "Intro detail".into(), Some(Dest { page: 1, y: Some(0.75) })),
            (0, "Second part".into(), Some(Dest { page: 1, y: None })),
        ]
    );
    let links = links.unwrap();
    assert_eq!(links.len(), 2, "{links:?}");
    let close = |a: [f32; 4], b: [f32; 4]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-3);
    assert!(close(links[0].rect, [0.1, 0.05, 0.5, 0.125]), "{:?}", links[0].rect);
    assert_eq!(links[0].target, LinkTarget::Page(Dest { page: 1, y: Some(0.5) }));
    assert!(close(links[1].rect, [0., 0.875, 1., 1.]), "{:?}", links[1].rect);
    assert_eq!(links[1].target, LinkTarget::Uri("https://example.com/x".into()));
}

/// A one-page PDF with an outline of `n` entries in a row
fn long_outline_pdf(n: usize) -> Vec<u8> {
    let mut objs: Vec<String> = vec![
        "<< /Type /Catalog /Pages 2 0 R /Outlines 4 0 R >>".into(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".into(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 600 800] >>".into(),
        format!("<< /Type /Outlines /First 5 0 R /Last {} 0 R /Count {n} >>", 4 + n),
    ];
    for i in 0..n {
        let me = 5 + i;
        let prev = if i > 0 { format!(" /Prev {} 0 R", me - 1) } else { String::new() };
        let next = if i + 1 < n { format!(" /Next {} 0 R", me + 1) } else { String::new() };
        objs.push(format!("<< /Title (Entry {i}) /Parent 4 0 R{prev}{next} /Dest [3 0 R /XYZ 0 {} 0] >>", 800 - i % 800));
    }
    pdf(objs)
}

#[test]
fn a_render_asked_for_while_a_long_outline_is_read_comes_back_first() {
    let mut h = harness!(1);
    let n = 60_000;
    let path = h.file("long-outline.pdf", &long_outline_pdf(n));
    h.pool.send(0, &ToWorker::Open { doc: 1, path: path.into(), password: None });
    h.pool.send(0, &ToWorker::Outline { doc: 1 });
    h.pool.send(0, &ToWorker::Render { id: 7, doc: 1, spec: RenderSpec { page: 0, page_w: 60, page_h: 80, region: Region::Full, night: false, rotation: 0 } });
    let mut order = Vec::new();
    while order.len() < 2 {
        match h.next() {
            Event::Rendered { id: 7, .. } => order.push("render"),
            Event::Outline { doc: 1, items, .. } => {
                // Capped at the most entries an outline keeps
                assert!(items.len() >= 50_000 && items.len() <= n, "{}", items.len());
                assert_eq!(items[3].title, "Entry 3");
                order.push("outline");
            }
            Event::OpenFailed { message, .. } => panic!("{message}"),
            _ => {}
        }
    }
    assert_eq!(order, ["render", "outline"]);
}

#[test]
fn a_late_render_uses_the_open_pdf_after_an_in_place_rewrite() {
    let mut h = harness!(2);
    let content = "0 0 0 rg 0 0 100 100 re f";
    // Keep the last page and its stream out of the initial read buffer. The worker
    // asked for the sharp render hasn't seen that page when the file is rebuilt.
    let original = pdf(vec![
        "<< /Type /Catalog /Pages 2 0 R >>".into(),
        "<< /Type /Pages /Kids [3 0 R 5 0 R] /Count 2 >>".into(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] >>".into(),
        format!("({})", "x".repeat(128 * 1024)),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 6 0 R >>".into(),
        format!("<< /Length {} >>\nstream\n{content}\nendstream", content.len()),
    ]);
    let path = h.dir.join("rebuilt.pdf");
    std::fs::write(&path, original).unwrap();
    h.pool.broadcast(&ToWorker::Open { doc: 1, path: path.clone(), password: None });
    let mut opened = 0;
    while opened < 2 {
        match h.next() {
            Event::Ready { .. } => {}
            Event::Opened { pages: 2, .. } => opened += 1,
            e => panic!("unexpected {e:?}"),
        }
    }
    let spec = |side| RenderSpec { page: 1, page_w: side, page_h: side, region: Region::Full, night: false, rotation: 0 };
    h.pool.send(0, &ToWorker::Render { id: 1, doc: 1, spec: spec(24) });
    assert!(matches!(h.next(), Event::Rendered { id: 1, .. }));
    std::fs::write(&path, tiny_pdf()).unwrap();
    h.pool.send(1, &ToWorker::Render { id: 2, doc: 1, spec: spec(400) });
    let Event::Rendered { id: 2, bitmap, .. } = h.next() else { panic!("the sharp render failed") };
    assert_eq!(&bitmap.data[4 * (200 * 400 + 200)..][..4], &[0, 0, 0, 255], "the original black page");

    h.pool.broadcast(&ToWorker::Close { doc: 1 });
    h.pool.send(1, &ToWorker::Open { doc: 2, path, password: None });
    assert!(matches!(h.next(), Event::Opened { doc: 2, pages: 3, .. }), "a fresh open sees the rebuilt PDF");
}
