//! The engine on its own, without the app: a worker when started as one, otherwise a small
//! benchmark of the pool (IPC and shared memory included). Used by the engine's tests and by
//! `script/bench-engine`.
//!
//!   folio-engine-probe open <pdf> [--workers N] [--width PX]     spawn, open, render page 1
//!   folio-engine-probe previews <pdf> [--workers N] [--width PX] [--n N]   throughput
//!   folio-engine-probe sharp <pdf> [--workers N] [--width PX] [--n N]      latency per page
//!   folio-engine-probe outline <pdf> [--workers N]                         read the outline
//!   folio-engine-probe text <pdf> --page N                                 one page's text (printed)
//!   folio-engine-probe index <pdf> [--workers N] [--out FILE]              every page's text: pages/s
//!   folio-engine-probe glyphs <pdf> --page N [--from X --to Y]   the page's characters as drawn,
//!       one per line: `c x0 y0 x1 y1 flags` (in-process; a fixture for the text tests)
//!
//! Prints one JSON object per run.

use folio_engine::worker::{self, WorkerArgs};
use folio_engine::*;
use std::sync::mpsc;
use std::time::{Duration, Instant};

fn main() {
    let os: Vec<std::ffi::OsString> = std::env::args_os().collect();
    if let Some(w) = WorkerArgs::parse(&os) {
        std::process::exit(worker::run(w));
    }
    let args: Vec<String> = os.iter().map(|a| a.to_string_lossy().into_owned()).collect();
    let cmd = args.get(1).cloned().unwrap_or_default();
    let Some(pdf) = args.get(2).cloned() else {
        eprintln!("usage: folio-engine-probe <open|previews|sharp> <pdf> [--workers N] [--width PX] [--n N]");
        std::process::exit(2);
    };
    let opt = |name: &str, default: usize| -> usize {
        args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).and_then(|v| v.parse().ok()).unwrap_or(default)
    };
    let workers = opt("--workers", 4);
    let lib = find_pdfium().expect("no libpdfium: run script/fetch-pdfium or set FOLIO_PDFIUM");
    if cmd == "glyphs" {
        use folio_engine::backend::PdfBackend;
        let pdfium = folio_engine::pdfium::Pdfium::load(&lib).unwrap();
        let mut doc = pdfium.open(&pdf, None).map_err(|e| e.1).unwrap();
        let page = opt("--page", 1).saturating_sub(1) as u32;
        let (from, to) = (opt("--from", 0), opt("--to", usize::MAX));
        let (w, h, glyphs, _) = doc.glyphs(page).unwrap();
        println!("page {w} {h}");
        for g in glyphs.iter().skip(from).take(to.saturating_sub(from)) {
            let c = if g.c == ' ' { "_".to_string() } else { g.c.to_string() };
            println!("{c} {:.2} {:.2} {:.2} {:.2} {}", g.r[0], g.r[1], g.r[2], g.r[3], g.flags);
        }
        return;
    }
    let exe = std::env::current_exe().unwrap();
    let t0 = Instant::now();
    let (tx, rx) = mpsc::channel();
    let tx = std::sync::Mutex::new(tx);
    let sink: Sink = std::sync::Arc::new(move |e| {
        let _ = tx.lock().unwrap().send((Instant::now(), e));
    });
    let mut pool = Pool::spawn(PoolConfig { workers, exe, lib }, sink).unwrap();
    let path = std::fs::canonicalize(&pdf).unwrap().to_string_lossy().into_owned();
    pool.broadcast(&ToWorker::Open { doc: 1, path: path.into(), password: None });
    let recv = || rx.recv_timeout(Duration::from_secs(60)).expect("worker timed out");
    let mut ready = 0;
    let mut opened = Vec::new();
    let mut ready_ms = 0.;
    let mut first_open: Option<(usize, u32, (f32, f32), f64)> = None;
    while opened.len() < workers {
        match recv() {
            (t, Event::Ready { .. }) => {
                ready += 1;
                if ready == workers {
                    ready_ms = ms(t - t0);
                }
            }
            (t, Event::Opened { worker, pages, first, .. }) => {
                first_open.get_or_insert((worker, pages, first, ms(t - t0)));
                opened.push(worker);
            }
            (_, Event::OpenFailed { message, .. }) => panic!("open failed: {message}"),
            (_, e) => panic!("unexpected {e:?}"),
        }
    }
    let (_, pages, first, open_ms) = first_open.unwrap();
    let width = opt("--width", if cmd == "previews" { 192 } else { 1600 }) as u32;
    let spec = |page: u32, (w, h): (f32, f32)| {
        let ph = ((h / w) * width as f32).round().max(1.) as u32;
        RenderSpec { page, page_w: width, page_h: ph, region: Region::Full, night: false, rotation: 0 }
    };
    match cmd.as_str() {
        "open" => {
            let t = Instant::now();
            pool.send(0, &ToWorker::Render { id: 1, doc: 1, spec: spec(0, first) });
            let (done, render_ms, copy_ms) = loop {
                if let (t2, Event::Rendered { render_ms, copy_ms, .. }) = recv() {
                    break (t2, render_ms, copy_ms);
                }
            };
            println!(
                "{{\"cmd\":\"open\",\"pdf\":\"{pdf}\",\"pages\":{pages},\"workers_ready_ms\":{ready_ms:.1},\"first_open_ms\":{open_ms:.1},\"render_ms\":{render_ms:.1},\"copy_ms\":{copy_ms:.2},\"render_roundtrip_ms\":{:.1},\"total_ms\":{:.1}}}",
                ms(done - t),
                ms(done - t0)
            );
        }
        "outline" => {
            let t = Instant::now();
            pool.send(0, &ToWorker::Outline { doc: 1 });
            let (done, items) = loop {
                if let (t2, Event::Outline { items, .. }) = recv() {
                    break (t2, items);
                }
            };
            let with_dest = items.iter().filter(|i| i.dest.is_some()).count();
            println!(
                "{{\"cmd\":\"outline\",\"pdf\":\"{pdf}\",\"pages\":{pages},\"items\":{},\"with_dest\":{with_dest},\"outline_ms\":{:.1}}}",
                items.len(),
                ms(done - t)
            );
        }
        "text" => {
            let page = opt("--page", 1).saturating_sub(1) as u32;
            let t = Instant::now();
            pool.send(0, &ToWorker::Text { doc: 1, page });
            let (done, text) = loop {
                if let (t2, Event::Text { text, .. }) = recv() {
                    break (t2, text);
                }
            };
            eprintln!("{}", text.text);
            println!(
                "{{\"cmd\":\"text\",\"pdf\":\"{pdf}\",\"page\":{},\"chars\":{},\"lines\":{},\"bytes\":{},\"text_ms\":{:.1}}}",
                page + 1,
                text.chars.len(),
                text.lines.len(),
                text.text.len(),
                ms(done - t)
            );
        }
        "index" => {
            // Every page, split between the workers as the app's index does
            let t = Instant::now();
            let per = pages.div_ceil(workers as u32);
            for w in 0..workers {
                let (a, b) = (w as u32 * per, ((w as u32 + 1) * per).min(pages));
                if a < b {
                    pool.send(w, &ToWorker::Index { doc: 1, start: a, end: b });
                }
            }
            let (mut got, mut bytes, mut empty) = (0u32, 0usize, 0u32);
            let mut done = t;
            // With --out FILE: every page's text, in page order, pages split by form feeds
            let mut texts = vec![String::new(); pages as usize];
            while got < pages {
                if let (t2, Event::PageString { page, text, .. }) = recv() {
                    got += 1;
                    bytes += text.len();
                    empty += u32::from(text.is_empty());
                    done = t2;
                    texts[page as usize] = text.to_string();
                }
            }
            if let Some(out) = args.iter().position(|a| a == "--out").and_then(|i| args.get(i + 1)) {
                std::fs::write(out, texts.join("\u{c}")).unwrap();
            }
            let secs = (done - t).as_secs_f64();
            println!(
                "{{\"cmd\":\"index\",\"pdf\":\"{pdf}\",\"workers\":{workers},\"pages\":{pages},\"bytes\":{bytes},\"pages_without_text\":{empty},\"index_ms\":{:.0},\"pages_per_s\":{:.0}}}",
                secs * 1000.,
                f64::from(pages) / secs
            );
        }
        "previews" | "sharp" => {
            let n = opt("--n", if cmd == "previews" { 500 } else { 30 }).min(pages as usize) as u32;
            // Sizes of the pages we'll render
            pool.send(0, &ToWorker::Sizes { doc: 1, start: 0, end: pages });
            let mut sizes = vec![first; pages as usize];
            let mut got = 0;
            while got < pages as usize {
                if let (_, Event::Sizes { start, sizes: s, .. }) = recv() {
                    got += s.len();
                    for (i, z) in s.into_iter().enumerate() {
                        sizes[start as usize + i] = z;
                    }
                }
            }
            let pages_to_do: Vec<u32> = if cmd == "sharp" {
                (0..n).map(|i| (i as u64 * pages as u64 / n as u64) as u32).collect()
            } else {
                (0..n).collect()
            };
            let depth = if cmd == "sharp" { 1 } else { 2 };
            let mut next = 0usize;
            let mut inflight = vec![0usize; workers];
            let mut sent_at = std::collections::HashMap::new();
            let mut lat = Vec::new();
            let start = Instant::now();
            let mut done = 0;
            let mut bytes = 0usize;
            while done < pages_to_do.len() {
                for (w, inflight) in inflight.iter_mut().enumerate() {
                    while *inflight < depth && next < pages_to_do.len() {
                        let p = pages_to_do[next];
                        let id = next as u64 + 1;
                        sent_at.insert(id, Instant::now());
                        pool.send(w, &ToWorker::Render { id, doc: 1, spec: spec(p, sizes[p as usize]) });
                        *inflight += 1;
                        next += 1;
                    }
                }
                match recv() {
                    (t, Event::Rendered { worker, id, bitmap, .. }) => {
                        inflight[worker] -= 1;
                        done += 1;
                        bytes += bitmap.data.len();
                        lat.push(ms(t - sent_at[&id]));
                    }
                    (_, Event::Failed { worker, message, .. }) => {
                        inflight[worker] -= 1;
                        done += 1;
                        eprintln!("failed: {message}");
                    }
                    _ => {}
                }
            }
            let secs = start.elapsed().as_secs_f64();
            lat.sort_by(f64::total_cmp);
            let q = |f: f64| lat[((lat.len() - 1) as f64 * f).round() as usize];
            println!(
                "{{\"cmd\":\"{cmd}\",\"pdf\":\"{pdf}\",\"workers\":{workers},\"width\":{width},\"n\":{},\"pages_per_s\":{:.1},\"p50_ms\":{:.1},\"p95_ms\":{:.1},\"max_ms\":{:.1},\"mb\":{:.1}}}",
                lat.len(),
                lat.len() as f64 / secs,
                q(0.5),
                q(0.95),
                q(1.0),
                bytes as f64 / 1e6
            );
        }
        _ => {
            eprintln!("unknown command {cmd}");
            std::process::exit(2);
        }
    }
    pool.shutdown();
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.
}
