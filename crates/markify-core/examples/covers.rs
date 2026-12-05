//! Contact sheet of fixture covers: `cargo run -p markify-core --example covers -- out.png`
fn main() {
    let out = std::env::args().nth(1).unwrap_or_else(|| "covers.png".into());
    let (n, size, gap) = (6u32, 160u32, 12u32);
    let mut sheet = image::RgbaImage::from_pixel(n * (size + gap) + gap, 4 * (size + gap) + gap, image::Rgba([0x15, 0x15, 0x15, 255]));
    for i in 0..n * 4 {
        let c = markify_core::fixture::cover(i as u64 * 7919 + 13, size);
        image::imageops::overlay(&mut sheet, &c, (gap + (i % n) * (size + gap)) as i64, (gap + (i / n) * (size + gap)) as i64);
    }
    sheet.save(&out).unwrap();
}
