//! Document modes. Mail is old-fashioned HTML: a quarter of it has no
//! doctype, so browsers (and every mail client built on one) lay it out in
//! quirks mode, and another fifth has an XHTML 1.0 / HTML 4.01 Transitional
//! doctype, which gets limited-quirks mode. Senders test in those modes, so
//! the quirks that change layout are reproduced here.

/// A document's mode, chosen from its doctype as the HTML parser does
/// (<https://html.spec.whatwg.org/#the-initial-insertion-mode>)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    NoQuirks,
    LimitedQuirks,
    Quirks,
}

/// Public identifier prefixes that put a document in quirks mode (the
/// spec's list, abridged to the families seen in mail and old editors)
const QUIRKS_PUBLIC_PREFIXES: &[&str] = &[
    "+//silmaril//dtd html pro v0r11 19970101//",
    "-//as//dtd html 3.0 aswedit + extensions//",
    "-//advasoft ltd//dtd html 3.0 aswedit + extensions//",
    "-//ietf//dtd html",
    "-//metrius//dtd metrius presentational//",
    "-//microsoft//dtd internet explorer",
    "-//netscape comm. corp.//dtd",
    "-//o'reilly and associates//dtd html",
    "-//spyglass//dtd html 2.0 extended//",
    "-//sq//dtd html 2.0 hotmetal + extensions//",
    "-//sun microsystems corp.//dtd hotjava",
    "-//w3c//dtd html 3",
    "-//w3c//dtd html 4.0 frameset//",
    "-//w3c//dtd html 4.0 transitional//",
    "-//w3c//dtd html experimental",
    "-//w3c//dtd w3 html//",
    "-//w3o//dtd w3 html",
    "-//webtechs//dtd mozilla html",
];

pub fn mode(html: &str) -> Mode {
    let Some((name, public, system)) = doctype(html) else { return Mode::Quirks };
    let public = public.map(|p| p.to_ascii_lowercase());
    let system = system.map(|s| s.to_ascii_lowercase());
    if name != "html" {
        return Mode::Quirks;
    }
    if let Some(p) = &public {
        if p == "-//w3o//dtd w3 html strict 3.0//en//" || p == "-/w3c/dtd html 4.0 transitional/en" || p == "html" {
            return Mode::Quirks;
        }
        if QUIRKS_PUBLIC_PREFIXES.iter().any(|q| p.starts_with(q)) {
            return Mode::Quirks;
        }
        let html401_loose = p.starts_with("-//w3c//dtd html 4.01 frameset//") || p.starts_with("-//w3c//dtd html 4.01 transitional//");
        if html401_loose && system.is_none() {
            return Mode::Quirks;
        }
        if p.starts_with("-//w3c//dtd xhtml 1.0 frameset//") || p.starts_with("-//w3c//dtd xhtml 1.0 transitional//") || html401_loose {
            return Mode::LimitedQuirks;
        }
    }
    if system.as_deref() == Some("http://www.ibm.com/data/dtd/v11/ibmxhtml1-transitional.dtd") {
        return Mode::Quirks;
    }
    Mode::NoQuirks
}

/// The doctype at the start of a document, if any: name, public id, system id.
/// Only whitespace, a BOM and comments may come before it.
fn doctype(html: &str) -> Option<(String, Option<String>, Option<String>)> {
    let mut rest = html.trim_start_matches('\u{feff}');
    loop {
        rest = rest.trim_start();
        if let Some(after) = rest.strip_prefix("<!--") {
            rest = &after[after.find("-->")? + 3..];
        } else {
            break;
        }
    }
    if rest.len() < 9 || !rest[..9].eq_ignore_ascii_case("<!doctype") {
        return None;
    }
    let body = &rest[9..rest.find('>')?];
    let mut tokens = Tokens(body.trim());
    let name = tokens.word()?.to_ascii_lowercase();
    let (mut public, mut system) = (None, None);
    match tokens.word().map(|w| w.to_ascii_lowercase()).as_deref() {
        Some("public") => {
            public = Some(tokens.quoted().unwrap_or_default());
            system = tokens.quoted();
        }
        Some("system") => system = tokens.quoted(),
        _ => {}
    }
    Some((name, public, system))
}

struct Tokens<'a>(&'a str);

impl<'a> Tokens<'a> {
    fn word(&mut self) -> Option<&'a str> {
        let s = self.0.trim_start();
        let end = s.find(|c: char| c.is_whitespace() || c == '"' || c == '\'').unwrap_or(s.len());
        if end == 0 {
            return None;
        }
        self.0 = &s[end..];
        Some(&s[..end])
    }

    fn quoted(&mut self) -> Option<String> {
        let s = self.0.trim_start();
        let quote = s.chars().next().filter(|c| *c == '"' || *c == '\'')?;
        let inner = &s[1..];
        let end = inner.find(quote).unwrap_or(inner.len());
        self.0 = inner.get(end + 1..).unwrap_or("");
        Some(inner[..end].to_string())
    }
}

/// Quirks-mode rules that can be written as CSS, applied to mail shown as
/// designed. Tables don't inherit text styles (HTML spec, rendering §15.3.3),
/// and the default margins of the first and last blocks in the body and in
/// table cells collapse away ("quirky margins"); author margins still win,
/// since these are user-agent rules.
pub const QUIRKS_STYLESHEET: &str = r#"
table {
  font-weight: initial; font-style: initial; font-variant: initial;
  font-size: initial; line-height: initial; white-space: initial; text-align: initial;
}
img[align=left i] { margin-right: 3px; }
img[align=right i] { margin-left: 3px; }
body > :is(p, h1, h2, h3, h4, h5, h6, ul, ol, dl, dir, menu, blockquote, pre, form, figure, hr):first-child,
:is(td, th) > :is(p, h1, h2, h3, h4, h5, h6, ul, ol, dl, dir, menu, blockquote, pre, form, figure, hr):first-child {
  margin-top: 0;
}
:is(td, th) > :is(p, h1, h2, h3, h4, h5, h6, ul, ol, dl, dir, menu, blockquote, pre, form, figure, hr):last-child {
  margin-bottom: 0;
}
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes_from_doctypes() {
        assert_eq!(mode("<p>hi"), Mode::Quirks);
        assert_eq!(mode("<!DOCTYPE html><p>"), Mode::NoQuirks);
        assert_eq!(mode("\u{feff}  <!-- c --> <!doctype HTML>"), Mode::NoQuirks);
        assert_eq!(mode("<meta charset=utf-8><!DOCTYPE html>"), Mode::Quirks);
        assert_eq!(
            mode(r#"<!DOCTYPE html PUBLIC "-//W3C//DTD XHTML 1.0 Transitional//EN" "http://www.w3.org/TR/xhtml1/DTD/xhtml1-transitional.dtd">"#),
            Mode::LimitedQuirks
        );
        assert_eq!(mode(r#"<!DOCTYPE HTML PUBLIC "-//W3C//DTD HTML 4.01 Transitional//EN">"#), Mode::Quirks);
        assert_eq!(
            mode(r#"<!DOCTYPE HTML PUBLIC "-//W3C//DTD HTML 4.01 Transitional//EN" "http://www.w3.org/TR/html4/loose.dtd">"#),
            Mode::LimitedQuirks
        );
        assert_eq!(mode(r#"<!DOCTYPE html PUBLIC "-//W3C//DTD XHTML 1.0 Strict//EN" "x">"#), Mode::NoQuirks);
        assert_eq!(mode(r#"<!DOCTYPE HTML PUBLIC "-//W3C//DTD HTML 3.2 Final//EN">"#), Mode::Quirks);
    }
}
