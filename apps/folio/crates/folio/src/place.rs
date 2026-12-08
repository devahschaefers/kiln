//! Where the window was: its size and place on the screen, and whether it was maximised. Kept
//! in a small file beside the store and read before the window opens (the store answers too
//! late for that). Scripted runs (`FOLIO_SIZE`, `FOLIO_OPEN`) neither read nor write it.

use gpui_kit::*;
use std::path::PathBuf;

fn file() -> Option<PathBuf> {
    if crate::dev::requested() || std::env::var_os("FOLIO_SIZE").is_some() {
        return None;
    }
    Some(crate::DIRS.data_dir().join("window"))
}

/// The window as it was last left, if that's still on a screen and no smaller than `min`
pub fn remembered(min: Size<Pixels>, cx: &App) -> Option<WindowBounds> {
    let text = std::fs::read_to_string(file()?).ok()?;
    let (maximized, b) = parse(&text)?;
    let b = Bounds { origin: point(px(b.0), px(b.1)), size: size(px(b.2.max(f32::from(min.width))), px(b.3.max(f32::from(min.height)))) };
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
    use super::{format, parse};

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
