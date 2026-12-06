//! The fonts mail is laid out with: the system's, plus metric-compatible
//! stand-ins for the families mail names most, where they're missing.
//!
//! Mail is written for Windows and Mac fonts (Arial, Helvetica, Times New
//! Roman, Courier New, Georgia...). On a Mac they exist and nothing is added.
//! Where they don't (Linux, where tests and the render corpus run), fontique
//! doesn't apply fontconfig's aliases the way browsers do, so text would fall
//! back to the default serif with different widths and line heights. Each
//! missing family is registered again under its own name from a local font
//! with the same metrics, as fontconfig's metric aliases do for browsers.

use blitz_dom::FontContext;
use parley::fontique::{Blob, Collection, CollectionOptions, FontInfoOverride, GenericFamily, SourceCache, SourceKind};
use std::sync::Arc;

/// Family → metric-compatible stand-ins, best first (fontconfig's 30-metric-aliases)
const METRIC_ALIASES: &[(&str, &[&str])] = &[
    ("Arial", &["Liberation Sans", "Arimo"]),
    ("Helvetica", &["Liberation Sans", "Arimo"]),
    ("Helvetica Neue", &["Liberation Sans", "Arimo"]),
    ("Times New Roman", &["Liberation Serif", "Tinos"]),
    ("Times", &["Liberation Serif", "Tinos"]),
    ("Courier New", &["Liberation Mono", "Cousine"]),
    ("Courier", &["Liberation Mono", "Cousine"]),
    ("Georgia", &["Gelasio"]),
    ("Calibri", &["Carlito"]),
    ("Cambria", &["Caladea"]),
];

thread_local! {
    static CONTEXT: FontContext = build();
}

/// A font context for one document. Documents on a thread share one
/// collection, so system fonts are scanned once per thread.
pub(crate) fn context() -> FontContext {
    CONTEXT.with(|c| c.clone())
}

fn build() -> FontContext {
    let mut collection = Collection::new(CollectionOptions { shared: true, system_fonts: true });
    collection.register_fonts(Blob::new(Arc::new(blitz_dom::BULLET_FONT) as _), None);
    let mut added = Vec::new();
    for (family, stand_ins) in METRIC_ALIASES {
        if collection.family_id(family).is_some() {
            continue;
        }
        for stand_in in *stand_ins {
            let Some(info) = collection.family_by_name(stand_in) else { continue };
            let sources: Vec<Blob<u8>> = info
                .fonts()
                .iter()
                .filter_map(|font| match font.source().kind() {
                    SourceKind::Memory(blob) => Some(blob.clone()),
                    SourceKind::Path(path) => std::fs::read(path).ok().map(|b| Blob::new(Arc::new(b) as _)),
                })
                .collect();
            for blob in sources {
                collection.register_fonts(blob, Some(FontInfoOverride { family_name: Some(family), ..Default::default() }));
            }
            added.push(*family);
            break;
        }
    }
    // Text in a family that isn't installed falls back to the default serif.
    // Browsers and the Mac use Times there, so when Times New Roman is a
    // stand-in, put it first (fontconfig's own default serif is wider)
    // Likewise the default sans-serif: Arial in browsers, Helvetica on the Mac
    if added.contains(&"Arial") {
        if let Some(arial) = collection.family_id("Arial") {
            let rest: Vec<_> = collection.generic_families(GenericFamily::SansSerif).filter(|id| *id != arial).collect();
            collection.set_generic_families(GenericFamily::SansSerif, std::iter::once(arial).chain(rest));
        }
    }
    if added.contains(&"Times New Roman") {
        if let Some(times) = collection.family_id("Times New Roman") {
            let rest: Vec<_> = collection.generic_families(GenericFamily::Serif).filter(|id| *id != times).collect();
            collection.set_generic_families(GenericFamily::Serif, std::iter::once(times).chain(rest));
        }
    }
    FontContext { collection, source_cache: SourceCache::new_shared() }
}

#[cfg(test)]
mod tests {
    #[test]
    fn named_mail_fonts_resolve() {
        let mut ctx = super::context();
        // On any platform with either the real family or a stand-in installed
        for family in ["Arial", "Times New Roman"] {
            let has = ctx.collection.family_id(family).is_some();
            let stand_in = ctx.collection.family_id("Liberation Sans").is_some();
            assert!(has || !stand_in, "{family} not registered although a stand-in exists");
        }
    }
}
