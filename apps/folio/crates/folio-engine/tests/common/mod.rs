//! What the engine's integration tests share: a PDF writer and a pool of real workers.
#![allow(dead_code)]

use folio_engine::*;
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

