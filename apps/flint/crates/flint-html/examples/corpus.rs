//! Render corpus harness: renders mail bodies from a private corpus the way
//! the app does and flags what goes wrong, one JSON line per message.
//!
//! The corpus lives outside the repo; set `FLINT_CORPUS` to its folder
//! (`html/<id>.html`, `manifest.jsonl`, `sample.txt`). Without it every
//! command does nothing, so the repo carries the harness and no mail.
//!
//!   corpus run <name> [ids-file|sample|all|known] [--jobs N] [--scale S] [--png app|both|none]
//!   corpus diff <before> <after>        newly fixed / newly broken / still broken, by flag
//!   corpus sheet <name> <ids-file> [--with <run>...] [--chrome <dir>]
//!                                       side-by-side PNG sheets of renders
//!   corpus compare <run> <chrome-dir>   score each `ref` render against a browser
//!                                       reference (dev/reference.mjs), worst first
//!   corpus outline <file.html> [depth] [light|dark]   the laid-out element tree
//!
//! Reports go to `$FLINT_CORPUS/runs/<name>.jsonl` and renders to
//! `$FLINT_CORPUS/runs/<name>/{app,ref}/<id>.png`. Each message renders in its
//! own child process (this binary, `one`) under a timeout and memory cap, so a
//! panic or hang only costs that message. Nothing is fetched: the renderer has
//! no fetcher, and remote requests are only counted.
//!
//! Two renders per message: `app` is what the reader sees (the app stylesheet,
//! dark scheme, composited over the app ground); `ref` is the same engine with
//! no app styling on a white page, as the sender designed it, which is what
//! a browser reference shows and what tells intended-invisible text apart.
//!
//! Images: mail is shown with its remote images loaded, but nothing may be
//! fetched here. Every http(s) request is answered with the same small gray
//! placeholder PNG instead (dev/reference.mjs does the same for Chromium), so
//! images take up space by their attributes and CSS the way they do in a
//! browser, and both engines lay out the same thing.
//!
//! Flags: panic, timeout, error, blank, slow, oversized, low_contrast.

use flint_html::{Appearance, Fetcher, MailDocument, RenderOptions, APP_GROUND, PAPER_GROUND};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const WIDTH: f32 = 700.0;
const TIMEOUT: Duration = Duration::from_secs(20);
/// Virtual memory cap per child, KiB
const MEM_KB: u64 = 6_000_000;
const SLOW_MS: f64 = 1000.0;
const HUGE_HEIGHT: f32 = 20_000.0;
const HUGE_WIDTH: f32 = 1400.0;
/// Low-contrast characters needed before a message is flagged
const LOW_CONTRAST_MIN_CHARS: usize = 3;
const WHITE: [u8; 3] = [255, 255, 255];

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = args.first().map(String::as_str).unwrap_or("");
    if cmd == "outline" {
        // corpus outline <file.html> [depth] [light]: the laid-out element tree
        let html = String::from_utf8_lossy(&std::fs::read(&args[1]).expect("read")).into_owned();
        let depth = args.get(2).and_then(|v| v.parse().ok()).unwrap_or(12);
        let appearance = match args.get(3).map(String::as_str) {
            Some("light") => Appearance::Original,
            Some("dark") => Appearance::Dark,
            _ => Appearance::Adaptive,
        };
        let fetch = placeholder_fetcher_for(&html, Arc::new(std::sync::atomic::AtomicUsize::new(0)));
        let opts = RenderOptions { width: WIDTH, scale: 1.0, fetch: Some(fetch), parts: None, appearance };
        let doc = MailDocument::new(&html, &opts).expect("render");
        print!("{}", doc.outline(depth));
        return;
    }
    if cmd == "one" {
        // Child: render one file, print one JSON line
        std::process::exit(one(&args[1..]));
    }
    let Some(corpus) = std::env::var_os("FLINT_CORPUS").map(PathBuf::from) else {
        eprintln!("FLINT_CORPUS not set; nothing to do");
        return;
    };
    let result = match cmd {
        "run" => run(&corpus, &args[1..]),
        "diff" => diff(&corpus, &args[1..]),
        "sheet" => sheet(&corpus, &args[1..]),
        "compare" => compare(&corpus, &args[1..]),
        _ => Err("usage: corpus run|diff|sheet ... (see the source header)".into()),
    };
    if let Err(e) = result {
        eprintln!("{e}");
        std::process::exit(2);
    }
}

type Res<T> = Result<T, Box<dyn std::error::Error>>;

fn flag_value(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1).cloned())
}

fn read_ids(corpus: &Path, which: &str) -> Res<Vec<String>> {
    let ids = match which {
        "sample" => std::fs::read_to_string(corpus.join("sample.txt"))?,
        "all" => std::fs::read_to_string(corpus.join("manifest.jsonl"))?
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .filter_map(|v| v["id"].as_str().map(str::to_string))
            .collect::<Vec<_>>()
            .join("\n"),
        "known" => std::fs::read_to_string(corpus.join("known-cases.jsonl"))?
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .filter_map(|v| v["id"].as_str().map(str::to_string))
            .collect::<Vec<_>>()
            .join("\n"),
        path => std::fs::read_to_string(path)?,
    };
    Ok(ids.split_whitespace().map(str::to_string).collect())
}

// ---------- run ----------

fn run(corpus: &Path, args: &[String]) -> Res<()> {
    let name = args.first().ok_or("run <name> [ids]")?.clone();
    let which = args.get(1).filter(|a| !a.starts_with("--")).cloned().unwrap_or_else(|| "sample".into());
    let jobs: usize = flag_value(args, "--jobs").and_then(|v| v.parse().ok()).unwrap_or(10);
    let scale = flag_value(args, "--scale").unwrap_or_else(|| "1".into());
    let png = flag_value(args, "--png").unwrap_or_else(|| "both".into());
    let ids = read_ids(corpus, &which)?;
    let runs = corpus.join("runs");
    let out_dir = runs.join(&name);
    for sub in ["app", "ref"] {
        std::fs::create_dir_all(out_dir.join(sub))?;
    }
    let report_path = runs.join(format!("{name}.jsonl"));
    let report = Arc::new(Mutex::new(std::fs::File::create(&report_path)?));
    let queue = Arc::new(Mutex::new(ids.clone().into_iter()));
    let exe = std::env::current_exe()?;
    let done = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let flagged = Arc::new(Mutex::new(BTreeMap::<String, usize>::new()));
    let started = Instant::now();
    let total = ids.len();

    let workers: Vec<_> = (0..jobs)
        .map(|_| {
            let (queue, report, exe, corpus, out_dir) = (queue.clone(), report.clone(), exe.clone(), corpus.to_path_buf(), out_dir.clone());
            let (scale, png, done, flagged) = (scale.clone(), png.clone(), done.clone(), flagged.clone());
            std::thread::spawn(move || loop {
                let Some(id) = queue.lock().unwrap().next() else { break };
                let line = render_isolated(&exe, &corpus, &out_dir, &id, &scale, &png);
                for f in line["flags"].as_array().into_iter().flatten() {
                    *flagged.lock().unwrap().entry(f.as_str().unwrap_or("?").to_string()).or_default() += 1;
                }
                writeln!(report.lock().unwrap(), "{line}").ok();
                let n = done.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
                if n % 250 == 0 || n == total {
                    eprintln!("{n}/{total} in {:.0?}  {:?}", started.elapsed(), flagged.lock().unwrap());
                }
            })
        })
        .collect();
    for w in workers {
        w.join().ok();
    }
    eprintln!("report: {}", report_path.display());
    Ok(())
}

/// Run `one` for a message in a child process with a timeout and memory cap
fn render_isolated(exe: &Path, corpus: &Path, out_dir: &Path, id: &str, scale: &str, png: &str) -> Value {
    let html = corpus.join("html").join(format!("{id}.html"));
    let app_png = if png == "none" { String::new() } else { out_dir.join("app").join(format!("{id}.png")).display().to_string() };
    let ref_png = if png == "both" { out_dir.join("ref").join(format!("{id}.png")).display().to_string() } else { String::new() };
    let script = format!("ulimit -v {MEM_KB} 2>/dev/null; exec \"$0\" \"$@\"");
    let started = Instant::now();
    let child = Command::new("/bin/sh")
        .arg("-c")
        .arg(script)
        .arg(exe)
        .args(["one", &html.display().to_string(), scale, &app_png, &ref_png])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) => return json!({"id": id, "flags": ["error"], "error": e.to_string()}),
    };
    // Drain pipes on threads so a chatty child can't block on a full pipe
    let mut stdout = child.stdout.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();
    let out_t = std::thread::spawn(move || {
        let mut s = String::new();
        std::io::Read::read_to_string(&mut stdout, &mut s).ok();
        s
    });
    let err_t = std::thread::spawn(move || {
        let mut s = String::new();
        std::io::Read::read_to_string(&mut stderr, &mut s).ok();
        s
    });
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if started.elapsed() > TIMEOUT => {
                child.kill().ok();
                child.wait().ok();
                break None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(_) => break None,
        }
    };
    let ms = started.elapsed().as_secs_f64() * 1000.0;
    let stdout = out_t.join().unwrap_or_default();
    let stderr = err_t.join().unwrap_or_default();
    let Some(status) = status else {
        return json!({"id": id, "flags": ["timeout"], "wall_ms": ms});
    };
    if let Some(line) = stdout.lines().rev().find(|l| l.starts_with('{')) {
        if let Ok(mut v) = serde_json::from_str::<Value>(line) {
            v["id"] = json!(id);
            v["wall_ms"] = json!(ms);
            return v;
        }
    }
    let panicked = stderr.contains("panicked at");
    let message: String = stderr
        .lines()
        .skip_while(|l| !l.contains("panicked at"))
        .take(3)
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(300)
        .collect();
    let flag = if panicked {
        "panic"
    } else if stderr.contains("memory allocation") || status.code().is_none() {
        "crash"
    } else {
        "error"
    };
    json!({"id": id, "flags": [flag], "exit": status.code(), "message": if message.is_empty() { stderr.chars().take(300).collect() } else { message }, "wall_ms": ms})
}

// ---------- one (child) ----------

fn one(args: &[String]) -> i32 {
    let path = &args[0];
    let scale: f32 = args.get(1).and_then(|v| v.parse().ok()).unwrap_or(1.0);
    let app_png = args.get(2).filter(|s| !s.is_empty());
    let ref_png = args.get(3).filter(|s| !s.is_empty());
    let html = match std::fs::read(path) {
        Ok(b) => String::from_utf8_lossy(&b).into_owned(),
        Err(e) => {
            eprintln!("read {path}: {e}");
            return 1;
        }
    };

    let mut flags: Vec<&str> = Vec::new();
    let images = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let fetch = placeholder_fetcher_for(&html, images.clone());
    let t = Instant::now();
    let opts = RenderOptions { width: WIDTH, scale, fetch: Some(fetch.clone()), parts: None, appearance: Appearance::Adaptive };
    let mut doc = match MailDocument::new(&html, &opts) {
        Ok(d) => d,
        Err(e) => {
            println!("{}", json!({"flags": ["error"], "error": e.to_string()}));
            return 0;
        }
    };
    let layout_ms = t.elapsed().as_secs_f64() * 1000.0;
    let painted = match doc.paint() {
        Ok(p) => p,
        Err(e) => {
            println!("{}", json!({"flags": ["error"], "error": e.to_string()}));
            return 0;
        }
    };
    let total_ms = t.elapsed().as_secs_f64() * 1000.0;
    let ground = if painted.paper { PAPER_GROUND } else { APP_GROUND };
    let audit = doc.audit(ground);
    let pixels = painted.picture.whole().expect("its own slices unpack");
    let painted_any = pixels.as_chunks::<4>().0.iter().any(|p| p[3] > 0);
    let hash = fnv(&pixels) ^ ((painted.picture.width as u64) << 32 | painted.picture.height as u64) ^ painted.paper as u64;
    if let Some(p) = app_png {
        save_png(&pixels, painted.picture.width, painted.picture.height, ground, p);
    }

    // The sender's design: same engine, no app styling, light scheme, white page
    let ref_opts = RenderOptions { width: WIDTH, scale: 1.0, fetch: Some(fetch), parts: None, appearance: Appearance::Original };
    let reference = MailDocument::new(&html, &ref_opts).ok().map(|mut d| {
        let audit = d.audit(WHITE);
        if let Some(p) = ref_png {
            if let Ok(picture) = d.paint().map(|p| p.picture) {
                save_png(&picture.whole().expect("its own slices unpack"), picture.width, picture.height, WHITE, p);
            }
        }
        (d.height(), audit)
    });

    // Painted nothing at all; on paper, nothing but the background either
    let painted_any = painted_any && !(painted.paper && audit.visible_chars > 0 && pixels.as_chunks::<4>().0.iter().all(|p| p[3] == 0 || p[..3] == pixels[..3]));
    if painted.height <= 1.0 || (!painted_any && audit.visible_chars > 0) {
        flags.push("blank");
    }
    if total_ms > SLOW_MS {
        flags.push("slow");
    }
    if painted.height > HUGE_HEIGHT || painted.content_width > HUGE_WIDTH {
        flags.push("oversized");
    }
    // Low contrast that the sender didn't design in: runs that read fine on
    // the sender's own page but not in the app
    let ref_low: usize = reference.as_ref().map(|(_, a)| a.low_contrast_chars).unwrap_or(0);
    let app_low = audit.low_contrast_chars;
    if app_low >= LOW_CONTRAST_MIN_CHARS && app_low > ref_low {
        flags.push("low_contrast");
    }
    let worst = audit.worst.map(|w| json!({"ratio": (w.ratio * 100.0).round() / 100.0, "fg": hex(w.fg), "bg": hex(w.bg), "chars": w.chars}));
    println!(
        "{}",
        json!({
            "flags": flags,
            "paper": painted.paper,
            "height": painted.height,
            "width": painted.content_width,
            "ref_height": reference.as_ref().map(|r| r.0),
            "layout_ms": (layout_ms * 10.0).round() / 10.0,
            "total_ms": (total_ms * 10.0).round() / 10.0,
            "remote_requests": images.load(std::sync::atomic::Ordering::Relaxed),
            "trackers": painted.trackers,
            "visible_chars": audit.visible_chars,
            "low_contrast_chars": app_low,
            "ref_low_contrast_chars": ref_low,
            "over_image_chars": audit.over_image_chars,
            "worst_contrast": worst,
            "painted": painted_any,
            "hash": format!("{hash:016x}"),
        })
    );
    0
}

/// A fetcher that never touches the network: every remote URL gets a gray
/// placeholder image. Its natural size is the width and height attributes of
/// the `<img>` that asks for it (as a real image's usually is), otherwise
/// 2x2. `dev/reference.mjs` serves Chromium the same SVGs.
fn placeholder_fetcher_for(html: &str, count: Arc<std::sync::atomic::AtomicUsize>) -> Fetcher {
    let sizes = image_sizes(html);
    Arc::new(move |url: &str| {
        count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let (w, h) = sizes.get(url).copied().unwrap_or((2, 2));
        Some(placeholder_svg(w, h).into_bytes())
    })
}

fn placeholder_svg(w: u32, h: u32) -> String {
    format!("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h}\"><rect width=\"100%\" height=\"100%\" fill=\"#d0d0d0\"/></svg>")
}

/// src -> (width, height) for every `<img>` with both as whole numbers
fn image_sizes(html: &str) -> HashMap<String, (u32, u32)> {
    let mut out = HashMap::new();
    let lower = html.to_ascii_lowercase();
    let mut at = 0;
    while let Some(i) = lower[at..].find("<img") {
        let start = at + i;
        let end = lower[start..].find('>').map(|e| start + e).unwrap_or(lower.len());
        let tag = &html[start..end];
        let tl = &lower[start..end];
        let attr = |name: &str| -> Option<String> {
            let mut from = 0;
            while let Some(p) = tl[from..].find(name) {
                let p = from + p;
                from = p + name.len();
                // Attributes may follow a quoted value without a space
                if !tl[..p].ends_with(|c: char| c.is_whitespace() || c == '"' || c == '\'') {
                    continue;
                }
                let Some(rest) = tag[p + name.len()..].trim_start().strip_prefix('=') else { continue };
                let rest = rest.trim_start();
                let value = match rest.chars().next() {
                    Some(q @ ('"' | '\'')) => rest[1..].split(q).next().unwrap_or(""),
                    _ => rest.split(|c: char| c.is_whitespace() || c == '>').next().unwrap_or(""),
                };
                return Some(value.replace("&amp;", "&"));
            }
            None
        };
        let num = |v: Option<String>| {
            v.and_then(|v| v.trim().trim_end_matches("px").parse::<f32>().ok()).map(|n| n.round() as u32).filter(|n| *n > 0 && *n < 5000)
        };
        if let (Some(src), Some(w), Some(h)) = (attr("src"), num(attr("width")), num(attr("height"))) {
            out.insert(src, (w, h));
        }
        at = end.max(start + 4);
    }
    out
}

fn hex(c: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

fn fnv(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// Premultiplied RGBA over an opaque ground, saved as PNG
fn save_png(rgba: &[u8], w: u32, h: u32, ground: [u8; 3], path: &str) {
    let mut px = rgba.to_vec();
    for p in px.as_chunks_mut::<4>().0 {
        let a = p[3] as u32;
        for i in 0..3 {
            p[i] = (p[i] as u32 + ground[i] as u32 * (255 - a) / 255).min(255) as u8;
        }
        p[3] = 255;
    }
    if let Some(img) = image::RgbaImage::from_raw(w, h, px) {
        img.save(path).ok();
    }
}

// ---------- diff ----------

fn load(corpus: &Path, name: &str) -> Res<HashMap<String, Value>> {
    let path = if name.ends_with(".jsonl") { PathBuf::from(name) } else { corpus.join("runs").join(format!("{name}.jsonl")) };
    let mut map = HashMap::new();
    for line in std::io::BufReader::new(std::fs::File::open(&path)?).lines() {
        let v: Value = serde_json::from_str(&line?)?;
        if let Some(id) = v["id"].as_str() {
            map.insert(id.to_string(), v);
        }
    }
    Ok(map)
}

fn flags_of(v: &Value) -> BTreeSet<String> {
    v["flags"].as_array().into_iter().flatten().filter_map(|f| f.as_str().map(str::to_string)).collect()
}

fn diff(corpus: &Path, args: &[String]) -> Res<()> {
    let (a, b) = (args.first().ok_or("diff <before> <after>")?, args.get(1).ok_or("diff <before> <after>")?);
    let before = load(corpus, a)?;
    let after = load(corpus, b)?;
    let mut all_flags = BTreeSet::new();
    for v in before.values().chain(after.values()) {
        all_flags.extend(flags_of(v));
    }
    let common: BTreeSet<&String> = before.keys().filter(|k| after.contains_key(*k)).collect();
    println!("{} messages in both ({} only before, {} only after)\n", common.len(), before.len() - common.len(), after.len() - common.len());
    println!("{:<14} {:>8} {:>8} {:>8} {:>8} {:>8}", "flag", "before", "after", "fixed", "broken", "still");
    let mut details = Vec::new();
    for flag in &all_flags {
        let (mut nb, mut na, mut fixed, mut broken, mut still) = (0, 0, vec![], vec![], 0);
        for id in &common {
            let fb = flags_of(&before[*id]).contains(flag);
            let fa = flags_of(&after[*id]).contains(flag);
            nb += fb as usize;
            na += fa as usize;
            match (fb, fa) {
                (true, false) => fixed.push(id.to_string()),
                (false, true) => broken.push(id.to_string()),
                (true, true) => still += 1,
                _ => {}
            }
        }
        println!("{flag:<14} {nb:>8} {na:>8} {:>8} {:>8} {still:>8}", fixed.len(), broken.len());
        if !broken.is_empty() {
            details.push(format!("newly {flag}: {}", broken.join(" ")));
        }
    }
    let changed: Vec<&String> = common.iter().copied().filter(|id| before[*id]["hash"] != after[*id]["hash"]).collect();
    let taller = changed.iter().filter(|id| after[**id]["height"].as_f64() > before[**id]["height"].as_f64()).count();
    println!("\nrender changed: {} ({} taller, {} shorter or same height)", changed.len(), taller, changed.len() - taller);
    for d in details {
        println!("{d}");
    }
    let list = corpus.join("runs").join(format!("changed-{}-{}.txt", stem(a), stem(b)));
    std::fs::write(&list, changed.iter().map(|s| s.as_str()).collect::<Vec<_>>().join("\n"))?;
    println!("changed ids: {}", list.display());
    Ok(())
}

fn stem(name: &str) -> String {
    Path::new(name).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

// ---------- sheet ----------

/// Side-by-side sheets: for each id, a row with one column per source
/// (`<run>/app` renders, then the Chrome reference if given), each scaled to
/// a fixed column width and cut at a fixed height, labelled by id. Writes
/// `runs/sheets/<name>-NNN.png`, a few ids per sheet.
fn sheet(corpus: &Path, args: &[String]) -> Res<()> {
    let name = args.first().ok_or("sheet <name> <ids-file> --with <run> [--with <run>] [--chrome dir] [--ref]")?;
    let ids = read_ids(corpus, args.get(1).ok_or("ids file")?)?;
    let runs_dir = corpus.join("runs");
    let mut sources: Vec<PathBuf> = Vec::new();
    let mut i = 2;
    while i < args.len() {
        match args[i].as_str() {
            "--with" => sources.push(runs_dir.join(&args[i + 1]).join("app")),
            "--ref" => sources.push(runs_dir.join(&args[i + 1]).join("ref")),
            "--chrome" => sources.push(PathBuf::from(&args[i + 1])),
            _ => {}
        }
        i += 2;
    }
    let col_w: u32 = flag_value(args, "--col").and_then(|v| v.parse().ok()).unwrap_or(500);
    let max_h: u32 = flag_value(args, "--max-height").and_then(|v| v.parse().ok()).unwrap_or(1400);
    let per_sheet: usize = flag_value(args, "--per").and_then(|v| v.parse().ok()).unwrap_or(1);
    let out_dir = runs_dir.join("sheets");
    std::fs::create_dir_all(&out_dir)?;
    let gap = 8u32;
    for (n, chunk) in ids.chunks(per_sheet).enumerate() {
        let mut rows: Vec<Vec<image::RgbaImage>> = Vec::new();
        for id in chunk {
            let mut row = Vec::new();
            for src in &sources {
                let img = image::open(src.join(format!("{id}.png"))).map(|i| i.to_rgba8()).unwrap_or_else(|_| {
                    image::RgbaImage::from_pixel(col_w, 40, image::Rgba([255, 0, 255, 255]))
                });
                let scale = col_w as f32 / img.width().max(1) as f32;
                let h = ((img.height() as f32 * scale).round() as u32).max(1);
                let mut scaled = image::imageops::resize(&img, col_w, h, image::imageops::FilterType::Triangle);
                if scaled.height() > max_h {
                    scaled = image::imageops::crop_imm(&scaled, 0, 0, col_w, max_h).to_image();
                }
                row.push(scaled);
            }
            rows.push(row);
        }
        let width = sources.len() as u32 * (col_w + gap) + gap;
        let height: u32 = rows.iter().map(|r| r.iter().map(|i| i.height()).max().unwrap_or(0) + gap * 2).sum::<u32>() + gap;
        let mut canvas = image::RgbaImage::from_pixel(width, height, image::Rgba([80, 80, 90, 255]));
        let mut y = gap;
        for row in &rows {
            let mut x = gap;
            for img in row {
                image::imageops::overlay(&mut canvas, img, x as i64, y as i64);
                x += col_w + gap;
            }
            y += row.iter().map(|i| i.height()).max().unwrap_or(0) + gap * 2;
        }
        let file = out_dir.join(format!("{name}-{:03}.png", n));
        canvas.save(&file)?;
        if chunk.len() == 1 {
            std::fs::write(out_dir.join(format!("{name}-{:03}.txt", n)), &chunk[0])?;
        }
    }
    eprintln!("sheets in {}", out_dir.display());
    Ok(())
}

// ---------- compare ----------

/// Grayscale thumbnail `w` px wide
fn thumb(path: &Path, w: u32) -> Option<(image::GrayImage, u32)> {
    let img = image::open(path).ok()?.to_luma8();
    let full_h = img.height();
    let h = ((img.height() as f32 * w as f32 / img.width().max(1) as f32).round() as u32).max(1);
    Some((image::imageops::resize(&img, w, h, image::imageops::FilterType::Triangle), full_h))
}

/// Share of pixels that aren't (near) white
fn ink(img: &image::GrayImage) -> f32 {
    let n = img.pixels().filter(|p| p.0[0] < 235).count();
    n as f32 / (img.width() * img.height()).max(1) as f32
}

/// How far each `ref` render (Blitz, sender's design on white) is from the
/// browser's render of the same mail: height ratio, ink (non-white share) of
/// each, and mean gray difference over the overlapping rows. Writes
/// `runs/<run>-vs-chrome.jsonl`, worst first.
fn compare(corpus: &Path, args: &[String]) -> Res<()> {
    let run = args.first().ok_or("compare <run> <chrome-dir>")?;
    let chrome = PathBuf::from(args.get(1).ok_or("compare <run> <chrome-dir>")?);
    let runs = corpus.join("runs");
    let report = load(corpus, run)?;
    let mut rows = Vec::new();
    for id in report.keys() {
        let (Some((b, bh)), Some((c, ch))) = (thumb(&runs.join(run).join("ref").join(format!("{id}.png")), 140), thumb(&chrome.join(format!("{id}.png")), 140)) else {
            continue;
        };
        let h = b.height().min(c.height());
        let mut sum = 0u64;
        for y in 0..h {
            for x in 0..140 {
                sum += (b.get_pixel(x, y).0[0] as i32 - c.get_pixel(x, y).0[0] as i32).unsigned_abs() as u64;
            }
        }
        let diff = sum as f32 / (h.max(1) * 140) as f32 / 255.0;
        let ratio = bh as f32 / ch.max(1) as f32;
        let (ib, ic) = (ink(&b), ink(&c));
        // Height mismatch dominates; a lost-content render (little ink where
        // the browser has plenty) and pixel difference add to it
        let score = ratio.ln().abs() + diff * 2.0 + (ic - ib).max(0.0) * 2.0;
        rows.push((score, json!({"id": id, "score": score, "blitz_h": bh, "chrome_h": ch, "ratio": ratio, "diff": diff, "ink_blitz": ib, "ink_chrome": ic})));
    }
    rows.sort_by(|a, b| b.0.total_cmp(&a.0));
    let out = runs.join(format!("{run}-vs-chrome.jsonl"));
    let mut f = std::fs::File::create(&out)?;
    for (_, v) in &rows {
        writeln!(f, "{v}")?;
    }
    let n = rows.len().max(1) as f32;
    let off = |t: f32| rows.iter().filter(|(_, v)| (v["ratio"].as_f64().unwrap_or(1.0) as f32).ln().abs() > t).count();
    eprintln!(
        "{} compared; height off by >10%: {}, >25%: {}, >50%: {}; mean score {:.3}\n{}",
        rows.len(),
        off(0.0953),
        off(0.2231),
        off(0.4055),
        rows.iter().map(|r| r.0).sum::<f32>() / n,
        out.display()
    );
    Ok(())
}
