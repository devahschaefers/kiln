//! cargo run -p flint-html --example render -- <in.html> <out.png> [width] [scale]
use flint_html::{Appearance, MailDocument, RenderOptions, APP_GROUND, PAPER_GROUND};

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let html = std::fs::read_to_string(&args[1])?;
    let width: f32 = args.get(3).and_then(|v| v.parse().ok()).unwrap_or(700.0);
    let scale: f32 = args.get(4).and_then(|v| v.parse().ok()).unwrap_or(2.0);
    let t = std::time::Instant::now();
    let mut doc = MailDocument::new(&html, &RenderOptions { width, scale, fetch: None, parts: None, appearance: Appearance::Adaptive })?;
    let laid = t.elapsed();
    let painted = doc.paint()?;
    eprintln!(
        "{}x{} css h={} blocked={} paper={} layout={:?} total={:?}",
        painted.picture.width, painted.picture.height, painted.height, painted.blocked, painted.paper, laid, t.elapsed()
    );
    // Composite over the app's ground so the PNG reads like the app
    let mut px = painted.picture.whole()?;
    for p in px.chunks_mut(4) {
        let a = p[3] as u32;
        let ground = if painted.paper { PAPER_GROUND } else { APP_GROUND };
        for (i, bg) in ground.iter().enumerate() {
            p[i] = (p[i] as u32 + *bg as u32 * (255 - a) / 255).min(255) as u8;
        }
        p[3] = 255;
    }
    image::RgbaImage::from_raw(painted.picture.width, painted.picture.height, px).unwrap().save(&args[2])?;
    Ok(())
}
