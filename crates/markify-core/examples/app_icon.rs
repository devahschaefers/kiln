//! Draws Markify's app icon: `cargo run -p markify-core --example app_icon <out.png>`.
//! script/app_icon turns the 1024 px PNG into packaging/macos/AppIcon.icns.
//!
//! A dark rounded square (macOS's icon grid: 824 px on a 1024 canvas) with
//! four rounded level bars in the accent blue, lighter toward the top.

use image::{imageops, Rgba, RgbaImage};

const S: f32 = 2048.; // drawn at 2×, then scaled down for smooth edges

fn rounded_rect(x: f32, y: f32, x0: f32, y0: f32, x1: f32, y1: f32, r: f32) -> bool {
    let cx = x.clamp(x0 + r, x1 - r);
    let cy = y.clamp(y0 + r, y1 - r);
    (x - cx).powi(2) + (y - cy).powi(2) <= r * r && x >= x0 && x <= x1 && y >= y0 && y <= y1
}

fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

fn hex(v: u32) -> [f32; 3] {
    [((v >> 16) & 255) as f32, ((v >> 8) & 255) as f32, (v & 255) as f32]
}

fn main() {
    let out = std::env::args().nth(1).unwrap_or_else(|| "AppIcon.png".into());
    let n = S as u32;
    let mut img = RgbaImage::new(n, n);
    let k = S / 1024.;
    let (x0, y0, x1, y1) = (100. * k, 100. * k, 924. * k, 924. * k);
    let radius = 185. * k;
    let top = hex(0x232a38);
    let bottom = hex(0x121315);
    let accent = hex(0x6f9df0);
    let light = hex(0xb4cdf8);
    // Four bars, centred, rising like a level meter
    let heights = [0.42, 0.74, 0.56, 0.30];
    let bar_w = 92. * k;
    let gap = 58. * k;
    let total = bar_w * 4. + gap * 3.;
    let base = 684. * k;
    let span = 460. * k;
    for py in 0..n {
        for px in 0..n {
            let (x, y) = (px as f32 + 0.5, py as f32 + 0.5);
            if !rounded_rect(x, y, x0, y0, x1, y1, radius) {
                continue;
            }
            let t = (y - y0) / (y1 - y0);
            let mut col = mix(top, bottom, t);
            for (i, h) in heights.iter().enumerate() {
                let bx0 = S / 2. - total / 2. + i as f32 * (bar_w + gap);
                let by0 = base - span * h;
                if rounded_rect(x, y, bx0, by0, bx0 + bar_w, base, bar_w / 2.) {
                    let u = ((y - (base - span)) / span).clamp(0., 1.);
                    col = mix(light, accent, u);
                }
            }
            img.put_pixel(px, py, Rgba([col[0] as u8, col[1] as u8, col[2] as u8, 255]));
        }
    }
    let small = imageops::resize(&img, 1024, 1024, imageops::FilterType::Lanczos3);
    small.save(&out).expect("save icon");
    println!("{out}");
}
