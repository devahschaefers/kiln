//! What the worst records cost: for each shape in `tests/shapes`, the time
//! to parse and assemble it (the best of five runs), what came out ("nothing
//! read" when the document was refused or held no lyrics), and how
//! large that is in the cache. No network, no account.
//!
//! `cargo run -p markify-lyrics --release --example hostile_timing`

#[path = "../tests/shapes/mod.rs"]
mod shapes;

use std::time::{Duration, Instant};

fn main() {
    println!("{:<14} {:<40} {:>7} {:>9} {:>6} {:>8} {:>9}", "kind", "shape", "KB in", "ms", "lines", "words", "KB cached");
    let mut worst = Duration::ZERO;
    for shape in shapes::worst() {
        let mut best = Duration::MAX;
        let mut out = None;
        for _ in 0..5 {
            let started = Instant::now();
            out = shape.doc.read();
            best = best.min(started.elapsed());
        }
        worst = worst.max(best);
        let ms = best.as_secs_f64() * 1000.0;
        match out {
            Some(l) => {
                let words: usize = l.lines.iter().map(|l| l.words.len()).sum();
                let cached = serde_json::to_vec(&l).map(|v| v.len()).unwrap_or(0);
                println!("{:<14} {:<40} {:>7} {:>9.2} {:>6} {:>8} {:>9}", shape.doc.kind(), shape.what, shape.doc.len() / 1024, ms, l.lines.len(), words, cached / 1024);
            }
            None => println!("{:<14} {:<40} {:>7} {:>9.2} nothing read", shape.doc.kind(), shape.what, shape.doc.len() / 1024, ms),
        }
    }
    println!("worst: {:.2} ms ({})", worst.as_secs_f64() * 1000.0, if cfg!(debug_assertions) { "debug" } else { "release" });
}
