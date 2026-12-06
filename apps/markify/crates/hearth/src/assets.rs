//! Hearth's glyphs: transport controls drawn for Markify (the `-fill` ones)
//! and a few Lucide icons (ISC, see `assets/LICENSE-LUCIDE`), with GPUI Kit's
//! icon set behind them for anything the components ask for.

use gpui_kit::{AssetSource, Result, SharedString};
use std::borrow::Cow;

pub struct Assets;

const OWN: &[(&str, &[u8])] = &[
    ("icons/arrow-down.svg", include_bytes!("../assets/icons/arrow-down.svg")),
    ("icons/arrow-up.svg", include_bytes!("../assets/icons/arrow-up.svg")),
    ("icons/car.svg", include_bytes!("../assets/icons/car.svg")),
    ("icons/check.svg", include_bytes!("../assets/icons/check.svg")),
    ("icons/chevron-down.svg", include_bytes!("../assets/icons/chevron-down.svg")),
    ("icons/chevron-left.svg", include_bytes!("../assets/icons/chevron-left.svg")),
    ("icons/chevron-right.svg", include_bytes!("../assets/icons/chevron-right.svg")),
    ("icons/circle-alert.svg", include_bytes!("../assets/icons/circle-alert.svg")),
    ("icons/clock.svg", include_bytes!("../assets/icons/clock.svg")),
    ("icons/command.svg", include_bytes!("../assets/icons/command.svg")),
    ("icons/corner-down-left.svg", include_bytes!("../assets/icons/corner-down-left.svg")),
    ("icons/disc-3.svg", include_bytes!("../assets/icons/disc-3.svg")),
    ("icons/ellipsis.svg", include_bytes!("../assets/icons/ellipsis.svg")),
    ("icons/gamepad-2.svg", include_bytes!("../assets/icons/gamepad-2.svg")),
    ("icons/grip-vertical.svg", include_bytes!("../assets/icons/grip-vertical.svg")),
    ("icons/heart-fill.svg", include_bytes!("../assets/icons/heart-fill.svg")),
    ("icons/heart.svg", include_bytes!("../assets/icons/heart.svg")),
    ("icons/hourglass.svg", include_bytes!("../assets/icons/hourglass.svg")),
    ("icons/house.svg", include_bytes!("../assets/icons/house.svg")),
    ("icons/info.svg", include_bytes!("../assets/icons/info.svg")),
    ("icons/keyboard.svg", include_bytes!("../assets/icons/keyboard.svg")),
    ("icons/laptop.svg", include_bytes!("../assets/icons/laptop.svg")),
    ("icons/layout-grid.svg", include_bytes!("../assets/icons/layout-grid.svg")),
    ("icons/library.svg", include_bytes!("../assets/icons/library.svg")),
    ("icons/list-end.svg", include_bytes!("../assets/icons/list-end.svg")),
    ("icons/list-filter.svg", include_bytes!("../assets/icons/list-filter.svg")),
    ("icons/list-music.svg", include_bytes!("../assets/icons/list-music.svg")),
    ("icons/list-plus.svg", include_bytes!("../assets/icons/list-plus.svg")),
    ("icons/list-start.svg", include_bytes!("../assets/icons/list-start.svg")),
    ("icons/list.svg", include_bytes!("../assets/icons/list.svg")),
    ("icons/log-in.svg", include_bytes!("../assets/icons/log-in.svg")),
    ("icons/mic-vocal.svg", include_bytes!("../assets/icons/mic-vocal.svg")),
    ("icons/minus.svg", include_bytes!("../assets/icons/minus.svg")),
    ("icons/music.svg", include_bytes!("../assets/icons/music.svg")),
    ("icons/next-fill.svg", include_bytes!("../assets/icons/next-fill.svg")),
    ("icons/pause-fill.svg", include_bytes!("../assets/icons/pause-fill.svg")),
    ("icons/play-fill.svg", include_bytes!("../assets/icons/play-fill.svg")),
    ("icons/plus.svg", include_bytes!("../assets/icons/plus.svg")),
    ("icons/previous-fill.svg", include_bytes!("../assets/icons/previous-fill.svg")),
    ("icons/repeat-1.svg", include_bytes!("../assets/icons/repeat-1.svg")),
    ("icons/repeat.svg", include_bytes!("../assets/icons/repeat.svg")),
    ("icons/search.svg", include_bytes!("../assets/icons/search.svg")),
    ("icons/shuffle.svg", include_bytes!("../assets/icons/shuffle.svg")),
    ("icons/smartphone.svg", include_bytes!("../assets/icons/smartphone.svg")),
    ("icons/speaker.svg", include_bytes!("../assets/icons/speaker.svg")),
    ("icons/monitor-speaker.svg", include_bytes!("../assets/icons/monitor-speaker.svg")),
    ("icons/tv.svg", include_bytes!("../assets/icons/tv.svg")),
    ("icons/undo-2.svg", include_bytes!("../assets/icons/undo-2.svg")),
    ("icons/user.svg", include_bytes!("../assets/icons/user.svg")),
    ("icons/volume-1.svg", include_bytes!("../assets/icons/volume-1.svg")),
    ("icons/volume-2.svg", include_bytes!("../assets/icons/volume-2.svg")),
    ("icons/volume-x.svg", include_bytes!("../assets/icons/volume-x.svg")),
    ("icons/wifi-off.svg", include_bytes!("../assets/icons/wifi-off.svg")),
    ("icons/x.svg", include_bytes!("../assets/icons/x.svg")),
];

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some((_, bytes)) = OWN.iter().find(|(p, _)| *p == path) {
            return Ok(Some(Cow::Borrowed(bytes)));
        }
        gpui_kit::assets::Assets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut out: Vec<SharedString> = OWN.iter().filter(|(p, _)| p.starts_with(path)).map(|(p, _)| (*p).into()).collect();
        out.extend(gpui_kit::assets::Assets.list(path)?);
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_glyph_is_an_svg() {
        for (path, bytes) in super::OWN {
            assert!(std::str::from_utf8(bytes).unwrap().contains("<svg"), "{path}");
        }
    }
}
