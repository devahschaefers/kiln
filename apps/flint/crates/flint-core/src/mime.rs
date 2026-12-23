//! Outgoing RFC 822 construction via
//! mail-builder: encodings, multipart/alternative, and header folding are
//! its problem. We set our own Message-ID so the copy Gmail hands back can
//! be matched to the local row it came from.

use crate::address::one_line;
use crate::types::Mailbox;
use anyhow::Result;
use mail_builder::headers::address::Address;
use mail_builder::headers::content_type::ContentType;
use mail_builder::headers::message_id::MessageId;
use mail_builder::mime::MimePart;
use mail_builder::MessageBuilder;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct OutgoingMail {
    pub from: Mailbox,
    pub to: Vec<Mailbox>,
    pub cc: Vec<Mailbox>,
    /// Written as a Bcc header: Gmail reads it as recipients and drops it from
    /// what they get; SMTP sends go through [`without_bcc`]
    pub bcc: Vec<Mailbox>,
    pub subject: String,
    pub text: String,
    pub html: Option<String>,
    /// Parent Message-ID header, for reply threading
    pub in_reply_to: Option<String>,
    pub references: Vec<String>,
    /// Our own Message-ID header (`<uuid@flint.local>`)
    pub message_id: Option<String>,
    /// Files attached: (name, MIME type, bytes)
    pub attachments: Vec<(String, String, Vec<u8>)>,
    /// Images the HTML shows in place
    pub inline: Vec<InlinePart>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct InlinePart {
    /// What the HTML's `cid:` URL names, without brackets
    pub content_id: String,
    pub filename: String,
    pub mime_type: String,
    pub bytes: Vec<u8>,
}

impl OutgoingMail {
    /// Everyone it goes to: To, Cc and Bcc, each address once
    pub fn recipients(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for m in self.to.iter().chain(&self.cc).chain(&self.bcc) {
            let address = bare_address(&m.address);
            if !out.iter().any(|a| a.eq_ignore_ascii_case(&address)) {
                out.push(address);
            }
        }
        out
    }
}

// mail-builder writes line breaks in header values as they are, and a value
// can come from someone's mail (its subject, names, ids and file names go
// into a reply or a forward). So every value passes through one of these.

/// An id as mail-builder wants it, `<id@host>` → `id@host`: the first, if
/// there are several, and nothing that could end it early
fn bare_id(id: &str) -> Option<String> {
    let id = id.split_once('<').map_or(id, |(_, rest)| rest);
    let id: String = id.trim_start_matches(|c: char| c == '<' || c.is_whitespace() || c.is_control())
        .chars()
        .take_while(|c| !matches!(c, '<' | '>') && !c.is_whitespace() && !c.is_control())
        .collect();
    (!id.is_empty()).then_some(id)
}

/// An address that stays between its brackets. One that isn't an address
/// without what is dropped here isn't one with it either: the server refuses it.
fn bare_address(address: &str) -> String {
    address.trim().chars().filter(|c| !c.is_control() && !matches!(c, '<' | '>' | '\u{2028}' | '\u{2029}')).collect()
}

fn address(m: &Mailbox) -> Address<'static> {
    let name = m.name.as_deref().map(|n| one_line(n).trim().to_string()).filter(|n| !n.is_empty());
    Address::new_address(name, bare_address(&m.address))
}

fn address_list(list: &[Mailbox]) -> Address<'static> {
    Address::new_list(list.iter().map(address).collect())
}

pub fn build_mime(mail: &OutgoingMail) -> Result<Vec<u8>> {
    let mut b = MessageBuilder::new().from(address(&mail.from)).subject(one_line(&mail.subject).into_owned());
    if !mail.to.is_empty() {
        b = b.to(address_list(&mail.to));
    }
    if !mail.cc.is_empty() {
        b = b.cc(address_list(&mail.cc));
    }
    if !mail.bcc.is_empty() {
        b = b.bcc(address_list(&mail.bcc));
    }
    if let Some(id) = mail.message_id.as_deref().and_then(bare_id) {
        b = b.message_id(MessageId::new(id));
    }
    if let Some(parent) = mail.in_reply_to.as_deref().and_then(bare_id) {
        b = b.in_reply_to(MessageId::new(parent));
    }
    let references: Vec<_> = mail.references.iter().filter_map(|r| bare_id(r)).collect();
    if !references.is_empty() {
        b = b.references(MessageId::new_list(references.into_iter()));
    }
    b = b.text_body(mail.text.clone());
    if let Some(html) = &mail.html {
        let page = MimePart::new("text/html", html.clone());
        b.html_body = Some(if mail.inline.is_empty() {
            page
        } else {
            let mut parts = vec![page];
            parts.extend(mail.inline.iter().map(inline_part));
            MimePart::new("multipart/related", parts)
        });
    }
    for (name, mime, bytes) in &mail.attachments {
        b = b.attachment(mime_or_bytes(mime), one_line(name).into_owned(), bytes.clone());
    }
    Ok(b.write_to_vec()?)
}

/// A file's type, `type/subtype` and nothing more; bytes if it isn't one, or
/// says it is made of parts (these go out as one)
fn mime_or_bytes(mime: &str) -> String {
    let token = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$&-^_.+".contains(&b));
    let bare = mime.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    match bare.split_once('/') {
        Some((kind, sub)) if token(kind) && token(sub) && kind != "multipart" => bare,
        _ => "application/octet-stream".into(),
    }
}

fn inline_part(p: &InlinePart) -> MimePart<'static> {
    let shown = ContentType::new("inline").attribute("filename", one_line(&p.filename).into_owned());
    let part = MimePart::new(mime_or_bytes(&p.mime_type), p.bytes.clone()).header("Content-Disposition", shown);
    match bare_id(&p.content_id) {
        Some(id) => part.cid(id),
        None => part,
    }
}

/// The message as its recipients may see it: the same bytes without the Bcc
/// header (and its folded lines). SMTP hands recipients exactly what it is
/// given, so nothing goes out over it with the header still in.
pub fn without_bcc(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len());
    let mut rest = raw;
    let mut dropping = false;
    while !rest.is_empty() {
        let end = rest.iter().position(|b| *b == b'\n').map_or(rest.len(), |i| i + 1);
        let (line, after) = rest.split_at(end);
        // The blank line ends the headers; the body is left alone
        if matches!(line, b"\r\n" | b"\n") {
            break;
        }
        // A folded line belongs to the header above it
        if !matches!(line[0], b' ' | b'\t') {
            let name = line.split(|b| *b == b':').next().unwrap_or_default();
            dropping = name.trim_ascii().eq_ignore_ascii_case(b"bcc");
        }
        if !dropping {
            out.extend_from_slice(line);
        }
        rest = after;
    }
    out.extend_from_slice(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mail() -> OutgoingMail {
        OutgoingMail {
            from: Mailbox { name: Some("Me Myself".into()), address: "me@example.com".into() },
            to: vec![Mailbox { name: None, address: "you@example.com".into() }],
            cc: vec![],
            bcc: vec![],
            subject: "Grüße".into(),
            text: "hello there".into(),
            html: None,
            in_reply_to: Some("<p@x>".into()),
            references: vec!["<a@x>".into(), "<p@x>".into()],
            message_id: Some("<abc@flint.local>".into()),
            attachments: vec![],
            inline: vec![],
        }
    }

    #[test]
    fn builds_headers_and_a_plain_body() {
        let raw = String::from_utf8(build_mime(&mail()).unwrap()).unwrap();
        assert!(raw.contains("Message-ID: <abc@flint.local>"), "{raw}");
        assert!(raw.contains("In-Reply-To: <p@x>"), "{raw}");
        assert!(raw.contains("<a@x>") && raw.contains("References:"), "{raw}");
        assert!(raw.contains("you@example.com"));
        assert!(raw.contains("me@example.com"));
        assert!(raw.contains("hello there"));
        assert!(!raw.contains("Cc:"));
        assert!(!raw.contains("multipart/alternative"));
    }

    /// Every value a header is made of, each ending its line and starting others
    #[test]
    fn no_value_can_add_a_header() {
        for eol in ["\r\n", "\n", "\r", "\r\n\r\n", "\0\n", "\u{85}\r\n"] {
            // Plain, long enough to be folded, and in both of the encodings
            for own in ["Trip".to_string(), "a long one ".repeat(12), "Grüße".into(), "日本語の件名".into()] {
                let bad = format!("{own}{eol}To: evil@x.com{eol}Bcc: evil@x.com{eol}Content-Type: text/evil");
                let who = |a: &str| Mailbox { name: Some(bad.clone()), address: a.into() };
                let m = OutgoingMail {
                    from: who("me@example.com"),
                    to: vec![who("you@example.com")],
                    cc: vec![who("c@example.com")],
                    bcc: vec![who("b@example.com")],
                    subject: bad.clone(),
                    html: Some("<p>hello</p>".into()),
                    in_reply_to: Some(format!("<p@x{eol}Bcc: evil@x.com>")),
                    references: vec![format!("<a@x>{eol}Bcc: evil@x.com"), format!("{eol}Bcc: evil@x.com"), "<p@x>".into()],
                    message_id: Some(format!("<abc@flint.local>{eol}Bcc: evil@x.com")),
                    attachments: vec![
                        (bad.clone(), format!("application/pdf{eol}X-Evil: 1"), vec![1]),
                        ("b".into(), format!("text/plain; x={eol}X-Evil: 1"), vec![2]),
                    ],
                    inline: vec![InlinePart { content_id: format!("i@x{eol}X-Evil: 1"), filename: bad.clone(), mime_type: bad.clone(), bytes: vec![3] }],
                    ..mail()
                };
                let raw = build_mime(&m).unwrap();
                let text = String::from_utf8_lossy(&raw).replace("\r\n", "\n");
                for line in text.split(['\n', '\r']) {
                    let lower = line.to_lowercase();
                    let starts = ["to:", "bcc:", "x-evil", "content-type: text/evil"].iter().find(|h| lower.starts_with(**h));
                    let ours = lower.starts_with("to:") && text.matches("\nTo:").count() == 1 || lower.starts_with("bcc:") && text.matches("\nBcc:").count() == 1;
                    assert!(starts.is_none() || ours, "{line:?} in {text}");
                }
                let info = crate::imap::parse::parse_header_block(&raw);
                let addresses = |l: &[Mailbox]| l.iter().map(|m| m.address.clone()).collect::<Vec<_>>();
                assert_eq!(addresses(&info.to), ["you@example.com"], "{text}");
                assert_eq!(addresses(&info.cc), ["c@example.com"], "{text}");
                assert_eq!(addresses(&info.bcc), ["b@example.com"], "{text}");
                assert_eq!(info.message_id.as_deref(), Some("<abc@flint.local>"));
                assert_eq!(info.in_reply_to.as_deref(), Some("<p@x>"));
                assert_eq!(info.references[0], "<a@x>");
                let parsed = mail_parser::MessageParser::default().parse(&raw).unwrap();
                assert_eq!(parsed.attachments().count(), 3, "{text}");
            }
        }
        // An address can't end early either: what is left is refused, not split
        let m = OutgoingMail { to: vec![Mailbox { name: None, address: "a@x.com>\r\nBcc: <evil@x.com".into() }], ..mail() };
        assert_eq!(m.recipients(), ["a@x.comBcc: evil@x.com"]);
        assert!(m.recipients()[0].parse::<lettre::Address>().is_err());
        assert!(!String::from_utf8(build_mime(&m).unwrap()).unwrap().contains("\nBcc"));
    }

    #[test]
    fn ids_and_types_are_only_that() {
        let id = |s: &str| bare_id(s).unwrap_or_default();
        assert_eq!([id("<a@x>"), id(" a@x "), id("<a@x> <b@x>"), id("<<a@x>>"), id("junk <a@x> (note)"), id("<>"), id("")], ["a@x", "a@x", "a@x", "a@x", "a@x", "", ""]);
        assert_eq!(mime_or_bytes("Image/PNG; name=x"), "image/png");
        assert_eq!(mime_or_bytes("application/vnd.oasis.opendocument.text"), "application/vnd.oasis.opendocument.text");
        for odd in ["", "pdf", "text/", "a/b/c", "text/pl ain", "multipart/mixed"] {
            assert_eq!(mime_or_bytes(odd), "application/octet-stream", "{odd}");
        }
    }

    #[test]
    fn attachments_make_it_multipart_mixed_and_survive_a_parse() {
        let mut m = mail();
        m.html = Some("<p>hello</p>".into());
        let pdf = b"%PDF-1.4 not really".to_vec();
        m.attachments = vec![
            ("Résumé 2026.pdf".into(), "application/pdf".into(), pdf.clone()),
            ("data.bin".into(), String::new(), vec![0, 1, 2, 255]),
        ];
        let raw = build_mime(&m).unwrap();
        let text = String::from_utf8_lossy(&raw);
        assert!(text.contains("multipart/mixed"), "{text}");
        assert!(text.contains("multipart/alternative"), "{text}");
        let parsed = mail_parser::MessageParser::default().parse(&raw).unwrap();
        let atts: Vec<_> = parsed.attachments().collect();
        assert_eq!(atts.len(), 2);
        assert_eq!(atts[0].attachment_name(), Some("Résumé 2026.pdf"));
        assert_eq!(&*atts[0].decoded(), pdf.as_slice());
        assert_eq!(&*atts[1].decoded(), &[0u8, 1, 2, 255][..]);
        assert!(text.contains("application/octet-stream"));
        assert_eq!(parsed.body_text(0).as_deref(), Some("hello there"));
    }

    #[test]
    fn html_makes_it_multipart_alternative() {
        let mut m = mail();
        m.html = Some("<p>hello</p>".into());
        m.cc = vec![Mailbox { name: Some("C".into()), address: "c@example.com".into() }];
        let raw = String::from_utf8(build_mime(&m).unwrap()).unwrap();
        assert!(raw.contains("multipart/alternative"), "{raw}");
        assert!(raw.contains("text/html"));
        assert!(raw.contains("Cc:"));
    }

    /// Gmail gets the Bcc header (that is how it learns of them); what goes
    /// over SMTP has lost it, however long and folded, and nothing else
    #[test]
    fn bcc_is_written_for_gmail_and_taken_out_for_smtp() {
        let mut m = mail();
        m.cc = vec![Mailbox { name: Some("C".into()), address: "c@example.com".into() }];
        m.bcc = (0..8).map(|i| Mailbox { name: Some(format!("Hidden Person {i}")), address: format!("hidden{i}@secret.example") }).collect();
        m.text = "hello\r\n\r\nBcc: this line is part of the letter".into();
        let raw = build_mime(&m).unwrap();
        let info = crate::imap::parse::parse_header_block(&raw);
        assert_eq!(info.bcc.len(), 8);

        let sent = without_bcc(&raw);
        let text = String::from_utf8(sent.clone()).unwrap();
        assert!(!text.contains("secret.example") && !text.contains("Hidden Person"), "{text}");
        assert!(text.contains("this line is part of the letter"));
        let after = crate::imap::parse::parse_header_block(&sent);
        assert!(after.bcc.is_empty());
        assert_eq!((after.to, after.cc, after.subject, after.message_id), (info.to, info.cc, info.subject, info.message_id));
        // Without a Bcc header it is the same message, byte for byte
        m.bcc.clear();
        let plain = build_mime(&m).unwrap();
        assert_eq!(without_bcc(&plain), plain);
        assert!(!String::from_utf8_lossy(&plain[..200]).contains("Bcc"));
    }

    #[test]
    fn inline_images_travel_with_the_html_that_shows_them() {
        let mut m = mail();
        m.html = Some(r#"<p>chart</p><img src="cid:chart@x">"#.into());
        m.inline = vec![InlinePart { content_id: "chart@x".into(), filename: "chart.png".into(), mime_type: "image/png".into(), bytes: vec![1, 2, 3] }];
        m.attachments = vec![("a.pdf".into(), "application/pdf".into(), b"%PDF".to_vec())];
        let raw = build_mime(&m).unwrap();
        let text = String::from_utf8_lossy(&raw);
        let at = |s: &str| text.find(s).unwrap_or_else(|| panic!("no {s} in {text}"));
        assert!(at("multipart/mixed") < at("multipart/alternative") && at("multipart/alternative") < at("multipart/related"));
        assert!(text.contains("Content-ID: <chart@x>"), "{text}");
        let parsed = mail_parser::MessageParser::default().parse(&raw).unwrap();
        assert_eq!(parsed.body_text(0).as_deref(), Some("hello there"));
        assert!(parsed.body_html(0).unwrap().contains("cid:chart@x"));
        assert!(parsed.attachments().any(|a| a.attachment_name() == Some("a.pdf")));
        assert!(parsed.attachments().any(|a| a.attachment_name() == Some("chart.png") && *a.decoded() == [1, 2, 3]));
    }
}
