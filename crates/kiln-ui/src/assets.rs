//! An app's own bundled files in front of GPUI Kit's icon set.
//!
//! Each app lists what it bundles (usually `icons/*.svg` read with
//! `include_bytes!`); anything not in its list, such as the icons GPUI Kit's
//! components ask for, comes from the layer behind ([`gpui_kit::assets::Assets`]
//! unless the app picks another with [`Layered::over`]).
//!
//! ```ignore
//! const OWN: &[(&str, &[u8])] = &[("icons/compose.svg", include_bytes!("../assets/icons/compose.svg"))];
//! pub const ASSETS: kiln_ui::assets::Layered = kiln_ui::assets::Layered::new(OWN);
//! gpui_kit::application().with_assets(ASSETS)
//! ```

use gpui_kit::{AssetSource, Result, SharedString};
use std::borrow::Cow;

/// An app's files: `(path, bytes)`, looked up by exact path
pub type Own = &'static [(&'static str, &'static [u8])];

/// The app's own files first, then `B`'s
#[derive(Clone, Copy)]
pub struct Layered<B = gpui_kit::assets::Assets> {
    own: Own,
    base: B,
}

impl Layered {
    /// `own` in front of GPUI Kit's icon set
    pub const fn new(own: Own) -> Layered {
        Layered { own, base: gpui_kit::assets::Assets }
    }
}

impl<B> Layered<B> {
    /// The same files in front of another source
    pub fn over<C: AssetSource>(self, base: C) -> Layered<C> {
        Layered { own: self.own, base }
    }

    /// The app's own files
    pub const fn own(&self) -> Own {
        self.own
    }
}

impl<B: AssetSource> AssetSource for Layered<B> {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some((_, bytes)) = self.own.iter().find(|(p, _)| *p == path) {
            return Ok(Some(Cow::Borrowed(bytes)));
        }
        self.base.load(path)
    }

    /// The app's files under `path` (in its order), then the base's
    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut out: Vec<SharedString> = self.own.iter().filter(|(p, _)| p.starts_with(path)).map(|(p, _)| (*p).into()).collect();
        out.extend(self.base.list(path)?);
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWN: Own = &[("icons/mine.svg", b"<svg>mine</svg>"), ("icons/search.svg", b"<svg>own search</svg>"), ("other/x.txt", b"x")];

    struct Base;
    impl AssetSource for Base {
        fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
            Ok((path == "icons/search.svg" || path == "icons/kit.svg").then_some(Cow::Borrowed(b"<svg>base</svg>".as_slice())))
        }
        fn list(&self, path: &str) -> Result<Vec<SharedString>> {
            Ok(["icons/kit.svg", "icons/search.svg"].into_iter().filter(|p| p.starts_with(path)).map(Into::into).collect())
        }
    }

    #[test]
    fn own_files_come_first() {
        let assets = Layered::new(OWN).over(Base);
        assert_eq!(assets.load("icons/search.svg").unwrap().as_deref(), Some(b"<svg>own search</svg>".as_slice()));
        assert_eq!(assets.load("icons/kit.svg").unwrap().as_deref(), Some(b"<svg>base</svg>".as_slice()));
        assert_eq!(assets.load("icons/none.svg").unwrap(), None);
        let listed: Vec<String> = assets.list("icons/").unwrap().iter().map(|s| s.to_string()).collect();
        assert_eq!(listed, ["icons/mine.svg", "icons/search.svg", "icons/kit.svg", "icons/search.svg"]);
    }

    #[test]
    fn gpui_kit_icons_are_behind_by_default() {
        let assets = Layered::new(OWN);
        assert_eq!(assets.own().len(), 3);
        // An icon only GPUI Kit has
        let kit = gpui_kit::assets::Assets.list("icons/").unwrap();
        let theirs = kit.iter().find(|p| !OWN.iter().any(|(o, _)| *o == p.as_ref())).expect("GPUI Kit has icons");
        assert!(assets.load(theirs).unwrap().is_some());
        assert_eq!(assets.load("icons/mine.svg").unwrap().as_deref(), Some(b"<svg>mine</svg>".as_slice()));
    }
}
