//! What the engine's integration tests share: a PDF writer and a pool of real workers.
#![allow(dead_code)]

use folio_engine::markup::{PageMarks, PathCmd, SaveError, Saved, Stamp, VPath};
use folio_engine::*;
use std::path::Path;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// A three-page PDF: letter with a black box, a landscape page, a small card
pub fn tiny_pdf() -> Vec<u8> {
    let content = b"0 0 0 rg 100 100 200 300 re f";
    pdf(vec![
        "<< /Type /Catalog /Pages 2 0 R >>".into(),
        "<< /Type /Pages /Kids [3 0 R 4 0 R 5 0 R] /Count 3 >>".into(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 6 0 R >>".into(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 792 612] >>".into(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] >>".into(),
        format!("<< /Length {} >>\nstream\n{}\nendstream", content.len(), std::str::from_utf8(content).unwrap()),
    ])
}

pub fn pdf(objs: Vec<String>) -> Vec<u8> {
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offsets = Vec::new();
    for (i, o) in objs.iter().enumerate() {
        offsets.push(out.len());
        out.extend(format!("{} 0 obj\n{}\nendobj\n", i + 1, o).as_bytes());
    }
    let xref = out.len();
    out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
    for o in offsets {
        out.extend(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objs.len() + 1).as_bytes());
    out
}

pub struct Harness {
    pub pool: Pool,
    pub rx: mpsc::Receiver<Event>,
    pub dir: std::path::PathBuf,
}

impl Harness {
    pub fn new(workers: usize) -> Option<Harness> {
        let lib = find_pdfium()?;
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let sink: Sink = Arc::new(move |e| {
            let _ = tx.lock().unwrap().send(e);
        });
        let exe = std::path::PathBuf::from(env!("CARGO_BIN_EXE_folio-engine-probe"));
        let pool = Pool::spawn(PoolConfig { workers, exe, lib }, sink).unwrap();
        // One folder per harness: tests run in parallel and each removes its own
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("folio-pool-test-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Some(Harness { pool, rx, dir })
    }

    pub fn next(&self) -> Event {
        self.rx.recv_timeout(Duration::from_secs(20)).expect("no event within 20 s")
    }

    pub fn file(&self, name: &str, bytes: &[u8]) -> String {
        let p = self.dir.join(name);
        std::fs::write(&p, bytes).unwrap();
        p.to_string_lossy().into_owned()
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        self.pool.shutdown();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

macro_rules! harness {
    ($n:expr) => {
        match Harness::new($n) {
            Some(h) => h,
            None => {
                eprintln!("skipped: no libpdfium (run script/fetch-pdfium)");
                return;
            }
        }
    };
}

pub fn stamp(nm: &str) -> Stamp {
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

pub fn pw(s: &str) -> Option<Password> {
    (!s.is_empty()).then(|| Password::new(s).unwrap())
}

pub fn save(h: &mut Harness, src: &Path, out: &Path, password: &str, pages: Vec<(u32, PageMarks)>) -> Result<Saved, (SaveError, String)> {
    h.pool.send(0, &ToWorker::Save { id: 9, src: src.into(), out: out.into(), password: pw(password), pages });
    loop {
        if let Event::Saved { result, .. } = h.next() {
            return result;
        }
    }
}

/// Opens it and answers each page's annotations as Folio lists them: its own by name, others' by
/// what they say
pub fn listed(h: &mut Harness, path: &Path, password: &str) -> Result<Vec<Vec<String>>, OpenError> {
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
