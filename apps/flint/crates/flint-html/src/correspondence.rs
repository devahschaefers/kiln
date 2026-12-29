//! Plain correspondence: mail a person typed, with no design of its own.
//!
//! Its font and line height are leftovers of the program it was written in
//! (Word's Times New Roman, a Mac's `font: 16px Times`, an iPhone font that no
//! other system has), not a choice made for the reader. In the dark reading
//! look such mail is set like the app's own text: in the app's reading font,
//! with lines no tighter than [`MIN_LINE_HEIGHT`]. What the writer did choose
//! stays: sizes, weights, italics, colors, code, and the space between
//! paragraphs, also where it is none.

use crate::audit::{has_text, Audit};
use crate::boxes::NORMAL_LINE_HEIGHT;
use blitz_dom::{BaseDocument, CopyStyleGetters, Node, NodeId};
use style::values::computed::font::{FontFamilyList, GenericFontFamily, SingleFontFamily};
use style::values::computed::{Display, LineHeight};

/// The font the app sets text in, as `APP_STYLESHEET` gives it to the body
pub(crate) const READING_FONT: &str = "'Helvetica Neue', Helvetica, Arial, sans-serif";

/// The tightest lines correspondence is shown with, as a multiple of the font size
pub(crate) const MIN_LINE_HEIGHT: f32 = 1.5;

/// Whether mail is plain correspondence: it paints no backgrounds, and nothing
/// in it is laid out as a design is (tables, columns, floats, placed boxes)
pub(crate) fn is_plain(audit: &Audit) -> bool {
    audit.backgrounds == 0 && audit.arranged_boxes == 0
}

/// Set a laid-out document in the reading font and open up tight lines;
/// returns whether anything changed (the document needs resolving)
pub(crate) fn set_for_reading(doc: &mut BaseDocument) -> bool {
    let mut refont: Vec<NodeId> = Vec::new();
    let mut loosen: Vec<NodeId> = Vec::new();
    let mut stack = vec![doc.root_node().id];
    while let Some(id) = stack.pop() {
        let Some(node) = doc.get_node(id) else { continue };
        if let Some(el) = node.element_data() {
            if matches!(&*el.name.local, "head" | "pre" | "code" | "kbd" | "samp" | "tt" | "svg") {
                continue;
            }
        }
        stack.extend(node.children.iter().copied());
        if node.element_data().is_none() {
            continue;
        }
        let Some(style) = node.primary_styles() else { continue };
        let families = &style.get_font().font_family.families;
        if needs_own_font(families) {
            continue;
        }
        if !is_reading_font(families) {
            refont.push(id);
        }
        if has_tight_lines(doc, node) {
            loosen.push(id);
        }
    }
    for id in &refont {
        doc.set_style_property(*id, "font-family", READING_FONT);
    }
    for id in &loosen {
        doc.set_style_property(*id, "line-height", &MIN_LINE_HEIGHT.to_string());
    }
    !refont.is_empty() || !loosen.is_empty()
}

/// Whether text means something else in another font: code and tables typed
/// with spaces in a monospaced one, pictures in a symbol one
fn needs_own_font(families: &FontFamilyList) -> bool {
    const MONOSPACED: &[&str] =
        &["courier", "courier new", "menlo", "monaco", "consolas", "sf mono", "sfmono-regular", "lucida console", "andale mono", "cascadia code", "cascadia mono"];
    const SYMBOLS: &[&str] = &["symbol", "wingdings", "wingdings 2", "wingdings 3", "webdings", "zapf dingbats"];
    let monospace = |f: &SingleFontFamily| matches!(f, SingleFontFamily::Generic(GenericFontFamily::Monospace));
    if families.iter().any(monospace) {
        return true;
    }
    first_name(families).is_some_and(|name| MONOSPACED.contains(&&*name) || SYMBOLS.contains(&&*name))
}

fn is_reading_font(families: &FontFamilyList) -> bool {
    first_name(families).is_some_and(|name| name == "helvetica neue")
}

/// The first family of a list when it is a named one, in lower case
fn first_name(families: &FontFamilyList) -> Option<String> {
    match families.iter().next()? {
        SingleFontFamily::FamilyName(family) => Some(family.name.to_ascii_lowercase().to_string()),
        SingleFontFamily::Generic(_) => None,
    }
}

fn has_tight_lines(doc: &BaseDocument, node: &Node) -> bool {
    let Some(style) = node.primary_styles() else { return false };
    let display = style.clone_display();
    // Sized by `boxes::promote_inline_boxes`, or by the writer as a box
    if display == Display::InlineBlock {
        return false;
    }
    let font_size = style.slow_clone_font_size().computed_size().px();
    if font_size <= 0.0 {
        return false;
    }
    let line_height = match style.clone_line_height() {
        LineHeight::Normal => NORMAL_LINE_HEIGHT,
        LineHeight::Number(n) => n.0,
        LineHeight::Length(l) => l.0.px() / font_size,
    };
    // Below 1 it isn't for reading: a superscript kept from pushing its line
    // apart, or an empty block used as a thin gap
    if line_height < 1.0 && (display == Display::Inline || !has_text(doc, node)) {
        return false;
    }
    line_height < MIN_LINE_HEIGHT
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Appearance, MailDocument, RenderOptions, APP_STYLESHEET, BODY_TEXT, QUOTE_TEXT};
    use style::color::ColorSpace;

    /// How a piece of text is set
    #[derive(Debug, PartialEq)]
    struct Setting {
        /// First named family, or none for a generic one
        font: Option<String>,
        size: f32,
        /// As a multiple of the font size; none for `normal`
        line_height: Option<f32>,
        weight: f32,
        color: [u8; 3],
    }

    fn mail(html: &str) -> MailDocument {
        let opts = RenderOptions { width: 600.0, scale: 1.0, fetch: None, parts: None, appearance: Appearance::Adaptive };
        MailDocument::new(html, &opts).unwrap()
    }

    fn setting(mail: &MailDocument, text: &str) -> Setting {
        let doc: &BaseDocument = &mail.doc;
        let mut stack = vec![doc.root_node().id];
        while let Some(id) = stack.pop() {
            let node = doc.get_node(id).unwrap();
            if node.text_data().is_some_and(|t| t.content.contains(text)) {
                let style = doc.get_node(node.parent.unwrap()).unwrap().primary_styles().unwrap();
                let size = style.slow_clone_font_size().computed_size().px();
                let [r, g, b] = *style.clone_color().to_color_space(ColorSpace::Srgb).raw_components().first_chunk::<3>().unwrap();
                return Setting {
                    font: first_name(&style.get_font().font_family.families),
                    size,
                    line_height: match style.clone_line_height() {
                        LineHeight::Normal => None,
                        LineHeight::Number(n) => Some(n.0),
                        LineHeight::Length(l) => Some(l.0.px() / size),
                    },
                    weight: style.get_font().font_weight.value(),
                    color: [r, g, b].map(|v| (v * 255.0).round() as u8),
                };
            }
            stack.extend(node.children.iter().rev().copied());
        }
        panic!("no text {text:?}");
    }

    fn assert_reads_like_the_app(html: &str, text: &str) {
        let mail = mail(html);
        assert!(!mail.paper(), "{html}");
        let s = setting(&mail, text);
        assert_eq!(s.font.as_deref(), Some("helvetica neue"), "{html}");
        assert!(s.line_height.is_some_and(|l| l >= MIN_LINE_HEIGHT), "{s:?} {html}");
        assert_eq!(s.color, BODY_TEXT, "{html}");
    }

    #[test]
    fn the_reading_font_is_the_app_stylesheets() {
        assert!(APP_STYLESHEET.contains(&format!("font-family: {READING_FONT};")));
    }

    #[test]
    fn a_letter_reads_like_the_app_whatever_program_wrote_it() {
        // A Mac's rich text
        assert_reads_like_the_app(
            "<style>p.p1 {margin: 0.0px 0.0px 0.0px 0.0px; font: 16.0px Times; color: #000000}</style>\
             <p class=p1>The garden club met.</p><p class=p1>The seed order goes out.</p>",
            "seed order",
        );
        // Copied out of WebKit: a family no font list resolves
        assert_reads_like_the_app(
            "<div style='color: rgb(0, 0, 0); font-family: -webkit-standard; font-size: medium; line-height: normal'>\
             <div>The garden club met.</div></div>",
            "garden",
        );
        // An iPhone
        assert_reads_like_the_app(
            "<p style='margin: 0px; font-size: 17px; line-height: normal; color: rgb(0, 0, 0)'>\
             <span style='font-family: UICTFontTextStyleBody; font-size: 17px'>The garden club met.</span></p>",
            "garden",
        );
        // Word and Outlook
        assert_reads_like_the_app(
            "<style>p.MsoNormal {margin: 0cm; font-size: 12.0pt; line-height: 107%; font-family: \"Times New Roman\", serif}</style>\
             <div class=WordSection1><p class=MsoNormal>The garden club met.<o:p></o:p></p></div>",
            "garden",
        );
        // Old webmail
        assert_reads_like_the_app("<font face='Verdana' color='black' size='2'>The garden club met.</font>", "garden");
    }

    #[test]
    fn what_the_writer_chose_stays() {
        let mail = mail(
            "<div style='font: 16px Georgia, serif; color: #111'><h2 style='font-size: 24px'>Heading</h2>\
             <p>Text with <b>bold</b>, <code>inline code</code>, <span style='font-family: Courier New'>typed code</span>,\
             <span style='font-family: Wingdings'>J</span> <span style='line-height: 1.8'>airy</span> m<sup style='line-height: 0'>2</sup></p>\
             <pre style='line-height: 1.1'>drawn | box</pre></div>",
        );
        assert!(!mail.paper(), "the ground the app gives a code block isn't the mail's design");
        let body = setting(&mail, "Text with");
        assert_eq!(body.font.as_deref(), Some("helvetica neue"));
        assert_eq!((body.size, body.weight), (16.0, 400.0));
        let heading = setting(&mail, "Heading");
        assert_eq!(heading.font, body.font);
        assert!(heading.size == 24.0 && heading.weight >= 600.0, "{heading:?}");
        assert!(setting(&mail, "bold").weight >= 600.0);
        assert_eq!(setting(&mail, "inline code").font.as_deref(), Some("menlo"));
        assert_eq!(setting(&mail, "drawn | box").font.as_deref(), Some("menlo"));
        assert_eq!(setting(&mail, "drawn | box").line_height, Some(1.1));
        assert_eq!(setting(&mail, "typed code").font.as_deref(), Some("courier new"));
        assert_eq!(setting(&mail, "J").font.as_deref(), Some("wingdings"));
        assert_eq!(setting(&mail, "airy").line_height, Some(1.8));
        assert_eq!(setting(&mail, "2").line_height, Some(0.0), "a superscript doesn't push its line apart");
    }

    #[test]
    fn gaps_are_the_writers() {
        // Zeroed: consecutive lines, none added
        let line = "<p style='margin: 0; font: 16px Times'>One line.</p>";
        let height = |html: String| mail(&html).height();
        assert_eq!(height(line.repeat(4)), 4.0 * 16.0 * MIN_LINE_HEIGHT);
        // Left alone: the paragraph's own margin
        let spaced = "<p style='font: 16px Times'>One line.</p>";
        assert_eq!(height(spaced.repeat(4)) - height(line.repeat(4)), 4.0 * 10.0);
        // A thin empty block used as a gap isn't a line of text
        let gap = "<div style='line-height: 6px'>&nbsp;</div>";
        assert_eq!(height(format!("{line}{gap}{line}")), 2.0 * 16.0 * MIN_LINE_HEIGHT + 6.0);
    }

    #[test]
    fn designed_mail_keeps_its_type() {
        for design in [
            "<table><tr><td>News</td></tr></table>",
            "<div style='display: flex'><div>News</div></div>",
            "<div style='float: left'>News</div>",
            "<div style='background: #203040; color: #fff'>News</div>",
        ] {
            let mail = mail(&format!("<div style='font: 16px Georgia, serif'><p>An editorial.</p>{design}</div>"));
            let s = setting(&mail, "editorial");
            assert_eq!((s.font.as_deref(), s.line_height), (Some("georgia"), None), "{design}");
        }
    }

    #[test]
    fn mail_on_paper_keeps_its_type() {
        let mail = mail("<body style='background: #fff; font: 16px Georgia'><p>An editorial on its own white page.</p></body>");
        assert!(mail.paper());
        assert_eq!(setting(&mail, "editorial").font.as_deref(), Some("georgia"));
    }

    #[test]
    fn dark_text_takes_the_color_of_where_it_stands() {
        let mail = mail(
            "<div style='color: #000'>Black<div style='color: #222'>Near black</div><div style='color: #666'>Grey</div>\
             <div style='color: #777'>Fainter</div><div style='color: #000080'>Navy</div>\
             <blockquote><div style='color: #000'>Quoted</div></blockquote></div>",
        );
        let color = |text| setting(&mail, text).color;
        assert_eq!(color("Black"), BODY_TEXT);
        assert_eq!(color("Near black"), BODY_TEXT);
        assert_eq!(color("Quoted"), QUOTE_TEXT);
        let (grey, fainter, navy) = (color("Grey")[0], color("Fainter")[0], color("Navy"));
        assert!(BODY_TEXT[0] > grey && grey > fainter && fainter > QUOTE_TEXT[0], "{grey} {fainter}");
        assert!(navy[2] > navy[0] && navy[2] > navy[1], "{navy:?}");
    }
}
