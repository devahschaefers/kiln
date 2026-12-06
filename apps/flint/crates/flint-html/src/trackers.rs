//! Tracking pixels: images that exist to report that a message was opened.
//!
//! Remote images load by default, so these are dropped instead: never
//! fetched, and counted. Blitz requests an image while it parses, before any
//! style is computed, so they are recognised from the markup:
//!
//! - an `<img>` sized 2px or less by its attributes or inline style, unless
//!   the same image is also shown at size elsewhere in the message,
//! - any image whose URL has a known open-tracking path or host.
//!
//! Hiding alone isn't a signal: mail hides one of two copies of an image
//! inline and shows it again from its stylesheet (mobile and desktop
//! variants), and hidden pixels are 1x1 anyway. Images from a mailer's
//! tracking domain are kept too: blocking by host alone would also drop logos
//! and photos served from it.

use std::collections::HashSet;

/// URL path fragments that only open-tracking endpoints use (lowercase)
const TRACKING_PATHS: &[&str] = &[
    "/track/open",
    "/wf/open",
    "/open.php",
    "/open.aspx",
    "/e/o/",
    "/e2t/o/",
    "/trk/open",
    "/tracking/open",
    "/mail/open",
    "/emailopen",
    "/email/open",
    "/pixel.gif",
    "/pixel.png",
    "/beacon",
    "/imp?",
    "/o.gif",
    "/t.gif",
    "/1x1.gif",
    "/spacer.gif?",
];

/// Hosts that serve nothing but read receipts (lowercase, matched as a suffix)
const TRACKING_HOSTS: &[&str] = &[
    "mailtrack.io",
    "mailtrack.com",
    "t.yesware.com",
    "bananatag.com",
    "app.mixmax.com",
    "t.sidekickopen.com",
    "mailstat.us",
    "pixel.watch",
    "getnotify.com",
    "trk.mailchimp.com",
];

/// The image URLs in a message that are tracking pixels, as written in the
/// source (with `&amp;` decoded)
pub fn tracking_images(html: &str) -> HashSet<String> {
    let mut out = HashSet::new();
    let mut small_or_hidden = HashSet::new();
    let mut shown = HashSet::new();
    let lower = html.to_ascii_lowercase();
    let mut at = 0;
    while let Some(i) = lower[at..].find("<img") {
        let start = at + i;
        let end = lower[start..].find('>').map(|e| start + e).unwrap_or(lower.len());
        let tag = &html[start..end];
        at = end.max(start + 4);
        let Some(src) = attr(tag, "src") else { continue };
        let style = attr(tag, "style").unwrap_or_default().to_ascii_lowercase();
        let tiny = |dim: &str| {
            let attr_px = attr(tag, dim).and_then(|v| px(&v));
            let css_px = css_value(&style, dim).and_then(|v| px(&v));
            css_px.or(attr_px).is_some_and(|v| v <= 2.0)
        };
        if is_tracking_url(&src) {
            out.insert(src);
        } else if tiny("width") && tiny("height") {
            small_or_hidden.insert(src);
        } else {
            shown.insert(src);
        }
    }
    // A mail often carries the same image twice, one copy hidden (a mobile or
    // desktop variant): a URL that's also shown at size isn't a pixel
    out.extend(small_or_hidden.into_iter().filter(|src| !shown.contains(src)));
    out
}

/// The remote `<img>` URLs a message shows (tracking pixels left out), as a
/// render requests them: absolute, normalized, scheme-relative ones as https.
/// In source order, without repeats. Images only a stylesheet names
/// (backgrounds) aren't found here; a render asks for those itself.
pub fn shown_images(html: &str) -> Vec<String> {
    let trackers = tracking_images(html);
    let lower = html.to_ascii_lowercase();
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(i) = lower[at..].find("<img") {
        let start = at + i;
        let end = lower[start..].find('>').map(|e| start + e).unwrap_or(lower.len());
        let tag = &html[start..end];
        at = end.max(start + 4);
        let Some(src) = attr(tag, "src") else { continue };
        if trackers.contains(&src) {
            continue;
        }
        let src = src.trim();
        let absolute = if let Some(rest) = src.strip_prefix("//") { format!("https://{rest}") } else { src.to_string() };
        let Ok(url) = url::Url::parse(&absolute) else { continue };
        if !matches!(url.scheme(), "http" | "https") {
            continue;
        }
        let url = url.to_string();
        if seen.insert(url.clone()) {
            out.push(url);
        }
    }
    out
}

/// Whether a URL is an open-tracking endpoint by its host or path
pub fn is_tracking_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    let Some(rest) = lower.strip_prefix("https://").or_else(|| lower.strip_prefix("http://")).or_else(|| lower.strip_prefix("//")) else {
        return false;
    };
    let (host, path) = rest.split_once('/').map(|(h, p)| (h, format!("/{p}"))).unwrap_or((rest, String::new()));
    let host = host.rsplit('@').next().unwrap_or(host).split(':').next().unwrap_or(host);
    TRACKING_HOSTS.iter().any(|t| host == *t || host.ends_with(&format!(".{t}")))
        || TRACKING_PATHS.iter().any(|p| path.contains(p))
}

/// An attribute's value in a tag's source, `&amp;` decoded
fn attr(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let mut from = 0;
    while let Some(p) = lower[from..].find(name) {
        let p = from + p;
        from = p + name.len();
        // A whole attribute name: after whitespace or a closing quote
        if !lower[..p].ends_with(|c: char| c.is_whitespace() || c == '"' || c == '\'') {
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
}

/// A property's value in an inline style (the last declaration wins)
fn css_value(style: &str, property: &str) -> Option<String> {
    style
        .split(';')
        .filter_map(|decl| decl.split_once(':'))
        .filter(|(name, _)| name.trim() == property)
        .map(|(_, value)| value.trim().to_string())
        .next_back()
}

/// A length in px: `1`, `1px`, `0`, `1.0px !important`; not percentages or other units
fn px(value: &str) -> Option<f32> {
    let v = value.trim().trim_end_matches("!important").trim();
    let v = v.strip_suffix("px").unwrap_or(v).trim();
    v.parse::<f32>().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shown_images_are_normalized_without_pixels_or_repeats() {
        let html = r#"
            <img src="https://a.example/hero.png" width="600">
            <img src="//cdn.example/logo.png">
            <img src="https://a.example/hero.png">
            <img src="https://a.example/p.gif" width="1" height="1">
            <img src="https://t.example/track/open?id=1">
            <img src="cid:part1">
            <img src="data:image/png;base64,AAAA">
            <img src="https://a.example/a b.png?x=1&amp;y=2">
        "#;
        assert_eq!(
            shown_images(html),
            vec!["https://a.example/hero.png", "https://cdn.example/logo.png", "https://a.example/a%20b.png?x=1&y=2"]
        );
    }

    #[test]
    fn finds_pixels_by_size_hiding_and_url() {
        let html = r#"
            <img src="https://a.example/p.gif" width="1" height="1">
            <img src="https://a.example/q.gif" style="width:1px;height:1px !important">
            <img src="https://a.example/hidden.png" style="display:none">
            <img src="https://news.example/track/open?u=1&amp;id=2" width="600" height="2">
            <img src="https://t.yesware.com/x.gif">
            <img src="https://a.example/logo.png" width="120" height="40">
            <img src="https://a.example/spacer.gif" width="1" height="20">
            <img src="https://a.example/wide.png" width="100%" height="1">
            <img src="https://a.example/hero.jpg" width="1" height="1">
            <img src="https://a.example/hero.jpg" width="600">
        "#;
        let found = tracking_images(html);
        assert!(found.contains("https://a.example/p.gif"));
        assert!(found.contains("https://a.example/q.gif"));
        assert!(!found.contains("https://a.example/hidden.png"), "may be shown by the stylesheet");
        assert!(found.contains("https://news.example/track/open?u=1&id=2"));
        assert!(found.contains("https://t.yesware.com/x.gif"));
        assert!(!found.contains("https://a.example/logo.png"));
        assert!(!found.contains("https://a.example/spacer.gif"), "a 1x20 spacer shapes the layout");
        assert!(!found.contains("https://a.example/wide.png"));
        assert!(!found.contains("https://a.example/hero.jpg"));
    }
}
