//! Where the window was: its size and place on the screen, and whether it was maximised. Kept
//! in a small file beside the store and read before the window opens (the store answers too
//! late for that). Scripted runs (`FOLIO_SIZE`, `FOLIO_OPEN`) neither read nor write it.

use gpui_kit::*;
use std::path::PathBuf;

/// The file it's kept in
pub fn window_file() -> PathBuf {
    crate::DIRS.data_dir().join("window")
}

fn file() -> Option<PathBuf> {
    if crate::dev::requested() || std::env::var_os("FOLIO_SIZE").is_some() {
        return None;
    }
    Some(window_file())
}

/// The window as it was last left, if that's still on a screen and no smaller than `min`
pub fn remembered(min: Size<Pixels>, cx: &App) -> Option<WindowBounds> {
    let text = std::fs::read_to_string(file()?).ok()?;
    let (maximized, b) = parse(&text)?;
    let mut b = Bounds { origin: point(px(b.0), px(b.1)), size: size(px(b.2.max(f32::from(min.width))), px(b.3.max(f32::from(min.height)))) };
    // Kept from a bigger screen: made to fit this one's free area, edges within reach
    if let Some(d) = cx.displays().into_iter().find(|d| d.bounds().contains(&b.center())) {
        let v = d.visible_bounds();
        let (w, h) = fit(f32::from(b.size.width), f32::from(b.size.height), v.size, min);
        b.size = size(px(w), px(h));
        b.origin.x = b.origin.x.max(v.origin.x).min(v.origin.x + v.size.width - b.size.width);
        b.origin.y = b.origin.y.max(v.origin.y).min(v.origin.y + v.size.height - b.size.height);
    }
    // A screen since unplugged: start afresh, centred
    let shown = cx.displays().iter().any(|d| {
        let s = d.bounds();
        let (x0, y0) = (s.origin.x.max(b.origin.x), s.origin.y.max(b.origin.y));
        let (x1, y1) = ((s.origin.x + s.size.width).min(b.origin.x + b.size.width), (s.origin.y + s.size.height).min(b.origin.y + b.size.height));
        x1 - x0 >= px(120.) && y1 - y0 >= px(80.)
    });
    if !shown {
        return None;
    }
    Some(if maximized { WindowBounds::Maximized(b) } else { WindowBounds::Windowed(b) })
}

/// `w`×`h` made to fit a screen's free area `free` (with a margin), never below `min`
pub fn fit(w: f32, h: f32, free: Size<Pixels>, min: Size<Pixels>) -> (f32, f32) {
    let (fw, fh) = (f32::from(free.width), f32::from(free.height));
    if fw < 1. || fh < 1. {
        return (w, h);
    }
    (w.min(fw - 24.).max(f32::from(min.width)), h.min(fh - 24.).max(f32::from(min.height)))
}

/// Keep `b` for the next launch (full screen is presentation's: the window behind it is kept)
pub fn remember(b: WindowBounds) {
    let Some(path) = file() else { return };
    let (maximized, r) = match b {
        WindowBounds::Windowed(r) | WindowBounds::Fullscreen(r) => (false, r),
        WindowBounds::Maximized(r) => (true, r),
    };
    let text = format(maximized, (f32::from(r.origin.x), f32::from(r.origin.y), f32::from(r.size.width), f32::from(r.size.height)));
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Err(e) = std::fs::write(&path, text) {
        log::warn!("couldn't keep the window's place: {e}");
    }
}

fn format(maximized: bool, (x, y, w, h): (f32, f32, f32, f32)) -> String {
    format!("{} {x:.0} {y:.0} {w:.0} {h:.0}\n", if maximized { "maximized" } else { "windowed" })
}

fn parse(text: &str) -> Option<(bool, (f32, f32, f32, f32))> {
    let mut it = text.split_whitespace();
    let maximized = match it.next()? {
        "maximized" => true,
        "windowed" => false,
        _ => return None,
    };
    let mut n = || it.next()?.parse::<f32>().ok().filter(|v| v.is_finite());
    let b = (n()?, n()?, n()?, n()?);
    (b.2 > 0. && b.3 > 0. && b.2 < 100_000. && b.3 < 100_000.).then_some((maximized, b))
}

#[cfg(test)]
mod tests {
    use super::{fit, format, parse};
    use gpui_kit::{px, size};

    #[test]
    fn a_window_fits_the_screen_with_its_edges_in_reach() {
        let min = size(px(520.), px(380.));
        // The old default on a 13\" MacBook's free area: no taller than the screen
        assert_eq!(fit(960., 1040., size(px(1470.), px(889.)), min), (960., 865.));
        assert_eq!(fit(960., 1040., size(px(2560.), px(1400.)), min), (960., 1040.));
        assert_eq!(fit(960., 1040., size(px(400.), px(300.)), min), (520., 380.));
    }

    #[test]
    fn a_window_place_reads_back_and_nonsense_is_ignored() {
        let t = format(true, (40., -12., 1280., 900.5));
        assert_eq!(parse(&t), Some((true, (40., -12., 1280., 900.))));
        assert_eq!(parse("windowed 0 0 960 1040"), Some((false, (0., 0., 960., 1040.))));
        for bad in ["", "windowed", "windowed 1 2 3", "tiled 0 0 10 10", "windowed 0 0 -5 10", "windowed 0 0 NaN 10", "windowed 0 0 inf 9"] {
            assert_eq!(parse(bad), None, "{bad:?}");
        }
    }
}
