//! RFC 822 → [`ParsedMessage`], the same record the Gmail path produces.
//!
//! - Message keys: a message's id in Flint (`gmail_id`) is a hash of its
//!   Message-ID, so it survives moves between mailboxes (UIDs don't). Mail
//!   without a Message-ID hashes its Date, From and Subject instead, which
//!   moves don't change either.
//! - Threads: the root of the References chain (else In-Reply-To, else the
//!   message itself), hashed, so a conversation groups the way Gmail's does.
//! - Bodies: the first text/plain and text/html parts that aren't
//!   attachments, charset-decoded; HTML-only mail gets derived text exactly as
//!   for Gmail ([`best_plain_text`]). Inline `cid:` parts are skipped like
//!   Gmail's attachments are.
//! - Category: there are no Gmail categories, so it comes from headers:
//!   a calendar part → invites; List-Unsubscribe / List-Id / Precedence
//!   bulk|list|junk / Auto-Submitted → notifications; else people. With no
//!   IMPORTANT label either, mail from people counts as important (the smart
//!   inbox's main list), everything else waits in its bundle.

use crate::address::{one_line, parse_address_list};
use crate::db::{BodyState, ParsedMessage};
use crate::storage::html_to_text::best_plain_text;
use crate::types::{Category, Mailbox, MsgIdHeader};
use mail_parser::{Message, MessageParser, MessagePart, PartKind};
use regex::Regex;
use sha2::{Digest, Sha256};
use std::sync::LazyLock;

/// Hash a value into a short id: 20 hex digits (80 bits) after a one-letter kind
fn short_hash(kind: char, value: &str) -> String {
    let digest = Sha256::digest(value.as_bytes());
    let hex: String = digest.iter().take(10).map(|b| format!("{b:02x}")).collect();
    format!("{kind}{hex}")
}

/// `<id>` exactly once
pub fn bracket(id: &str) -> String {
    let id = one_line(id);
    let t = id.trim().trim_start_matches('<').trim_end_matches('>');
    format!("<{t}>")
}

/// The stable key of a message with this Message-ID (brackets optional)
pub fn key_for_message_id(message_id: &str) -> String {
    short_hash('m', &bracket(message_id))
}

/// Thread id for a conversation rooted at this Message-ID
pub fn thread_for_root(root: &str) -> String {
    short_hash('t', &bracket(root))
}

/// Fields of a header block that identify and thread a message
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HeaderInfo {
    pub message_id: Option<String>,
    pub in_reply_to: Option<String>,
    pub references: Vec<String>,
    pub from: Option<Mailbox>,
    pub to: Vec<Mailbox>,
    pub cc: Vec<Mailbox>,
    pub bcc: Vec<Mailbox>,
    pub reply_to: Option<Mailbox>,
    pub subject: String,
    pub date_ms: Option<i64>,
    /// Mailing list / bulk / automated mail
    pub bulk: bool,
    /// The top-level Content-Type is a calendar
    pub calendar: bool,
}

impl HeaderInfo {
    /// The message's stable key (see module docs)
    pub fn key(&self) -> String {
        match &self.message_id {
            Some(id) => key_for_message_id(id),
            None => {
                let from = self.from.as_ref().map(|m| m.address.as_str()).unwrap_or("");
                short_hash('h', &format!("{}\n{from}\n{}", self.date_ms.unwrap_or(0), self.subject))
            }
        }
    }

    /// Root of the reply chain, if the message names one
    pub fn thread_root(&self) -> Option<&str> {
        self.references.first().map(String::as_str).or(self.in_reply_to.as_deref())
    }

    /// Thread id from the headers alone (callers may prefer a known parent's)
    pub fn thread_id(&self) -> String {
        match self.thread_root().or(self.message_id.as_deref()) {
            Some(root) => thread_for_root(root),
            None => format!("t{}", &self.key()[1..]),
        }
    }
}

/// The people in the header `name`. Encoded words (`=?utf-8?Q?Doe,_Jane?=`)
/// are a name's text whatever is in them, so they are set aside while the
/// list is read and decoded after.
fn mailboxes(msg: &Message<'_>, name: &str) -> Vec<Mailbox> {
    static ENCODED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"=\?[^?\s]+\?[bBqQ]\?[^?\r\n]*\?=").unwrap());
    /// The first of 65,534 characters no text uses
    const ASIDE: u32 = 0xF0000;
    let Some(header) = msg.headers().get(name) else { return Vec::new() };
    let raw = String::from_utf8_lossy(header.raw_value());
    let mut words: Vec<String> = Vec::new();
    let list = ENCODED.replace_all(&raw, |c: &regex::Captures| match char::from_u32(ASIDE + words.len() as u32) {
        Some(stand_in) if words.len() < 0xFFFE => {
            words.push(c[0].to_string());
            stand_in.to_string()
        }
        _ => String::new(),
    });
    let mut people = parse_address_list(Some(&list));
    if words.is_empty() {
        return people;
    }
    let restore = |s: &str| -> String {
        s.chars().fold(String::with_capacity(s.len()), |mut out, c| {
            match (c as u32).checked_sub(ASIDE).and_then(|i| words.get(i as usize)) {
                Some(word) => out.push_str(word),
                None => out.push(c),
            }
            out
        })
    };
    for m in &mut people {
        m.address = restore(&m.address);
        m.name = m.name.as_deref().map(|n| decoded(&restore(n))).filter(|n| !n.is_empty());
    }
    people
}

/// Header text with its encoded words read, on one line
fn decoded(text: &str) -> String {
    let field = format!("Subject: {text}\r\n\r\n");
    let msg = MessageParser::new().parse_headers(field.as_bytes());
    let subject = msg.as_ref().and_then(|m| m.subject()).unwrap_or(text);
    one_line(subject).trim().to_string()
}

pub fn header_info(msg: &Message<'_>) -> HeaderInfo {
    let headers = msg.headers();
    let text = |name: &str| headers.value(name).and_then(|v| v.as_text()).map(|s| s.trim().to_lowercase());
    let precedence = text("precedence");
    let auto = text("auto-submitted");
    let bulk = headers.contains("List-Unsubscribe")
        || headers.contains("List-Id")
        || matches!(precedence.as_deref(), Some("bulk" | "list" | "junk"))
        || auto.as_deref().is_some_and(|a| !a.is_empty() && a != "no");
    HeaderInfo {
        message_id: msg.message_id().filter(|s| !s.trim().is_empty()).map(bracket),
        in_reply_to: msg.in_reply_to().and_then(|l| l.first()).filter(|s| !s.is_empty()).map(bracket),
        references: msg
            .references()
            .map(|l| l.iter().filter(|s| !s.is_empty()).map(bracket).collect())
            .unwrap_or_default(),
        from: mailboxes(msg, "From").into_iter().next(),
        to: mailboxes(msg, "To"),
        cc: mailboxes(msg, "Cc"),
        bcc: mailboxes(msg, "Bcc"),
        reply_to: mailboxes(msg, "Reply-To").into_iter().next(),
        subject: one_line(msg.subject().unwrap_or("")).trim().to_string(),
        date_ms: msg.date().map(|d| d.to_timestamp() * 1000),
        bulk,
        calendar: msg.is_content_type("text", "calendar"),
    }
}

/// Header fields of a raw header block (or whole message)
pub fn parse_header_block(raw: &[u8]) -> HeaderInfo {
    match MessageParser::new().parse_headers(raw) {
        Some(m) => header_info(&m),
        None => HeaderInfo::default(),
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Bodies {
    pub text: String,
    pub html: Option<String>,
    pub has_calendar: bool,
}

pub fn is_calendar(ctype: &str, subtype: &str, filename: Option<&str>) -> bool {
    let full = format!("{}/{}", ctype.to_lowercase(), subtype.to_lowercase());
    full == "text/calendar" || full == "application/ics" || filename.is_some_and(|f| f.to_lowercase().ends_with(".ics"))
}

/// A part that is a file rather than a body: marked as an attachment, or
/// named without being marked inline (as Gmail treats them)
fn part_is_attachment(p: &MessagePart<'_>) -> bool {
    let disposition = p.content_disposition().map(|d| d.ctype().to_lowercase());
    is_file_part(disposition.as_deref(), p.attachment_name())
}

/// The rule [`part_is_attachment`] applies, from a part's disposition type and name
pub fn is_file_part(disposition: Option<&str>, filename: Option<&str>) -> bool {
    let named = filename.is_some_and(|f| !f.trim().is_empty());
    disposition == Some("attachment") || (named && disposition != Some("inline"))
}

/// First non-attachment text/plain and text/html parts of the top-level message
pub fn extract_bodies(msg: &Message<'_>) -> Bodies {
    let mut text: Option<String> = None;
    let mut html: Option<String> = None;
    let mut has_calendar = false;
    for p in msg.root().parts() {
        let (ctype, subtype) = match p.content_type() {
            Some(ct) => (ct.ctype().to_string(), ct.subtype().unwrap_or("").to_string()),
            None => ("text".to_string(), "plain".to_string()),
        };
        if is_calendar(&ctype, &subtype, p.attachment_name()) {
            has_calendar = true;
        }
        if part_is_attachment(&p) {
            continue;
        }
        match p.kind() {
            PartKind::Text if text.is_none() && ctype.eq_ignore_ascii_case("text") && subtype.eq_ignore_ascii_case("plain") => {
                text = p.text().map(|t| t.into_owned());
            }
            PartKind::Html if html.is_none() => html = p.text().map(|t| t.into_owned()),
            _ => {}
        }
    }
    let text = text.unwrap_or_default();
    Bodies { text: best_plain_text(&text, html.as_deref()), html, has_calendar }
}

/// Decode one MIME part fetched on its own (large messages fetch only their
/// text parts): its type, charset and transfer encoding come from BODYSTRUCTURE
pub fn decode_part(ctype: &str, charset: Option<&str>, encoding: &str, body: &[u8]) -> Option<String> {
    let mut raw = format!("Content-Type: {ctype}");
    if let Some(cs) = charset {
        raw.push_str(&format!("; charset=\"{}\"", cs.replace('"', "")));
    }
    raw.push_str(&format!("\r\nContent-Transfer-Encoding: {encoding}\r\n\r\n"));
    let mut bytes = raw.into_bytes();
    bytes.extend_from_slice(body);
    let msg = MessageParser::new().parse(&bytes)?;
    let part = msg.root().parts().next()?;
    part.text().map(|t| t.into_owned())
}

/// Undo a part's Content-Transfer-Encoding (base64, quoted-printable; other
/// encodings are the bytes as they are)
pub fn decode_transfer(encoding: &str, body: &[u8]) -> Vec<u8> {
    let enc = encoding.trim().to_lowercase();
    if enc != "base64" && enc != "quoted-printable" {
        return body.to_vec();
    }
    let mut bytes = format!("Content-Type: application/octet-stream\r\nContent-Transfer-Encoding: {enc}\r\n\r\n").into_bytes();
    bytes.extend_from_slice(body);
    match MessageParser::new().parse(&bytes) {
        Some(msg) => msg.root().parts().next().map(|p| p.decoded().into_owned()).unwrap_or_default(),
        None => body.to_vec(),
    }
}

/// A file name from Content-Type and Content-Disposition parameters as
/// BODYSTRUCTURE reports them (still RFC 2231 / RFC 2047 encoded)
pub fn decode_filename(ctype: &str, ctype_params: &[(&str, &str)], disposition: Option<(&str, &[(&str, &str)])>) -> String {
    let fmt = |params: &[(&str, &str)]| -> String {
        params
            .iter()
            .map(|(k, v)| {
                // Extended (RFC 2231) values are tokens; the rest are quoted
                if k.ends_with('*') {
                    format!(";\r\n {k}={v}")
                } else {
                    format!(";\r\n {k}=\"{}\"", v.replace('\\', "\\\\").replace('"', "\\\""))
                }
            })
            .collect()
    };
    let mut raw = format!("Content-Type: {ctype}{}\r\n", fmt(ctype_params));
    if let Some((ty, params)) = disposition {
        raw.push_str(&format!("Content-Disposition: {ty}{}\r\n", fmt(params)));
    }
    raw.push_str("\r\n");
    MessageParser::new()
        .parse(raw.as_bytes())
        .and_then(|m| m.root().parts().next().and_then(|p| p.attachment_name().map(|n| one_line(n).trim().to_string())))
        .unwrap_or_default()
}

/// Gmail-length preview of a body: whitespace collapsed, ~200 characters
pub fn snippet_of(text: &str) -> String {
    let mut out = String::new();
    for word in text.split_whitespace() {
        // Quoted reply headers and quote markers make poor previews
        if word.chars().all(|c| c == '>') {
            continue;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
        if out.chars().count() >= 200 {
            break;
        }
    }
    out.chars().take(200).collect()
}

pub fn category(info: &HeaderInfo, has_calendar: bool) -> Category {
    if has_calendar || info.calendar {
        Category::Invites
    } else if info.bulk {
        Category::Notifications
    } else {
        Category::People
    }
}

/// What the IMAP side knows about a message besides its bytes
#[derive(Debug, Clone)]
pub struct Envelope {
    pub key: String,
    pub thread_id: String,
    pub labels: Vec<String>,
    /// INTERNALDATE (arrival), ms
    pub internal_date: Option<i64>,
}

/// Build the stored record from header fields, bodies (None: metadata only)
/// and the message's labels
pub fn to_parsed(info: &HeaderInfo, bodies: Option<Bodies>, env: &Envelope) -> ParsedMessage {
    let state = crate::google::gmail::labels_to_state(&env.labels);
    let from = info.from.clone().unwrap_or_default();
    let (body_state, text, html, cal) = match bodies {
        Some(b) => (BodyState::Full, b.text, b.html, b.has_calendar),
        None => (BodyState::Missing, String::new(), None, false),
    };
    ParsedMessage {
        gmail_id: env.key.as_str().into(),
        thread_id: env.thread_id.as_str().into(),
        message_id_hdr: info.message_id.as_deref().map(MsgIdHeader::from),
        in_reply_to: info.in_reply_to.as_deref().map(MsgIdHeader::from),
        references: info.references.iter().map(MsgIdHeader::from).collect(),
        from_name: from.name,
        from_addr: from.address,
        to: info.to.clone(),
        cc: info.cc.clone(),
        bcc: info.bcc.clone(),
        reply_to: info.reply_to.clone(),
        subject: info.subject.clone(),
        date_ms: env.internal_date.or(info.date_ms).unwrap_or(0),
        snippet: snippet_of(&text),
        body_text: text,
        body_html: html,
        body_state,
        folder: state.folder,
        seen: state.seen,
        flagged: state.flagged,
        category: category(info, cal),
        // No priority classifier to read: mail from people (not lists, not
        // invites) is what the smart inbox's main list should show
        important: category(info, cal) == Category::People,
        attachments: None,
    }
}

/// Full parse of a whole RFC 822 message
pub fn parse_full(raw: &[u8], env: &Envelope) -> ParsedMessage {
    match MessageParser::new().parse(raw) {
        Some(m) => to_parsed(&header_info(&m), Some(extract_bodies(&m)), env),
        None => to_parsed(&HeaderInfo::default(), Some(Bodies::default()), env),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::Folder;

    fn env(key: &str) -> Envelope {
        Envelope { key: key.into(), thread_id: "t1".into(), labels: vec!["INBOX".into(), "UNREAD".into()], internal_date: Some(1_700_000_000_000) }
    }

    const PLAIN: &str = "From: =?UTF-8?B?SsO8cmdlbg==?= <Juergen@Example.COM>\r\n\
To: me@icloud.com, \"Doe, Jane\" <jane@x.org>\r\n\
Subject: =?ISO-8859-1?Q?Gr=FC=DFe?=\r\n\
Date: Tue, 14 Nov 2023 22:13:20 +0000\r\n\
Message-ID: <abc@example.com>\r\n\
Content-Type: text/plain; charset=iso-8859-1\r\n\
Content-Transfer-Encoding: quoted-printable\r\n\
\r\n\
Sch=F6ne Gr=FC=DFe aus   Berlin.\r\n";

    #[test]
    fn parses_headers_charsets_and_a_plain_body() {
        let p = parse_full(PLAIN.as_bytes(), &env("k1"));
        assert_eq!(p.from_name.as_deref(), Some("Jürgen"));
        assert_eq!(p.from_addr, "juergen@example.com");
        assert_eq!(p.subject, "Grüße");
        assert_eq!(p.to.len(), 2);
        assert_eq!(p.to[1].name.as_deref(), Some("Doe, Jane"));
        assert_eq!(p.message_id_hdr.as_deref(), Some("<abc@example.com>"));
        assert_eq!(p.body_text.trim(), "Schöne Grüße aus   Berlin.");
        assert_eq!(p.snippet, "Schöne Grüße aus Berlin.");
        assert_eq!(p.body_html, None);
        assert_eq!(p.body_state, BodyState::Full);
        assert_eq!(p.date_ms, 1_700_000_000_000);
        assert_eq!(p.folder, Folder::Inbox);
        assert!(!p.seen);
        assert_eq!(p.category, Category::People);
        assert!(p.important);
    }

    /// IMAP mail comes through another parser: the same people either way
    #[test]
    fn reads_the_same_address_lists() {
        let mut differ = Vec::new();
        // In a raw message, a line that doesn't start with a space is another header
        for (header, want) in crate::address::tests::LISTS.iter().filter(|(h, _)| !h.contains("\r\nBcc")) {
            let p = parse_full(format!("From: a@x.com\r\nTo: {header}\r\nSubject: s\r\n\r\nhi").as_bytes(), &env("k1"));
            let got: Vec<(&str, &str)> = p.to.iter().map(|m| (m.name.as_deref().unwrap_or_default(), m.address.as_str())).collect();
            if got != *want {
                differ.push(format!("{header:?}\n   {got:?}"));
            }
        }
        assert!(differ.is_empty(), "{}", differ.join("\n"));

        // Names in encoded words, which may hold anything
        let to = concat!(
            "=?utf-8?Q?Doe,_Jane_=3Cx@y.com=3E?= <jane@x.com>, \"=?UTF-8?B?SsO8cmdlbg==?=\" <j@x.com>,\r\n",
            " =?utf-8?Q?Ann?=\r\n =?utf-8?Q?a_Lee?= (=?utf-8?Q?caf=C3=A9?=) <ann@x.com>, =?utf-8?Q??= <n@x.com>"
        );
        let p = parse_full(format!("From: a@x.com\r\nTo: {to}\r\n\r\nhi").as_bytes(), &env("k1"));
        let got: Vec<(&str, &str)> = p.to.iter().map(|m| (m.name.as_deref().unwrap_or_default(), m.address.as_str())).collect();
        assert_eq!(got, [("Doe, Jane <x@y.com>", "jane@x.com"), ("Jürgen", "j@x.com"), ("Anna Lee (café)", "ann@x.com"), ("", "n@x.com")]);
    }

    /// An encoded word can hide a line break; none of it gets past the parser
    #[test]
    fn line_breaks_hidden_in_headers_do_not_get_in() {
        let info = parse_header_block(
            b"Subject: =?utf-8?Q?Trip=0D=0ATo:_evil@x.com?=\r\nFrom: =?utf-8?Q?Al=0ABcc:_evil@x.com?= <al@x.com>\r\nMessage-ID: <1@x>\r\n\r\n",
        );
        assert_eq!(info.subject, "Trip To: evil@x.com");
        let from = info.from.unwrap();
        assert_eq!((from.name.as_deref(), from.address.as_str()), (Some("Al Bcc: evil@x.com"), "al@x.com"));
        let name = "=?utf-8?Q?a=0D=0AX-Evil:_1=0D=0A.pdf?=";
        let file = decode_filename("application/pdf", &[("name", name)], Some(("attachment", &[("filename", name)])));
        assert_eq!(file, "a X-Evil: 1 .pdf");
    }

    #[test]
    fn multipart_alternative_with_inline_image_and_attachment() {
        let raw = "From: a@x.com\r\nMessage-ID: <m2@x>\r\nList-Unsubscribe: <mailto:u@x.com>\r\n\
Content-Type: multipart/mixed; boundary=OUT\r\n\r\n\
--OUT\r\nContent-Type: multipart/related; boundary=REL\r\n\r\n\
--REL\r\nContent-Type: multipart/alternative; boundary=ALT\r\n\r\n\
--ALT\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nThe plain version of this newsletter.\r\n\
--ALT\r\nContent-Type: text/html; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n\r\nPHA+PGltZyBzcmM9ImNpZDpsb2dvIj5IaTwvcD4=\r\n\
--ALT--\r\n\
--REL\r\nContent-Type: image/png\r\nContent-ID: <logo>\r\nContent-Transfer-Encoding: base64\r\n\r\niVBORw0KGgo=\r\n\
--REL--\r\n\
--OUT\r\nContent-Type: text/plain; name=notes.txt\r\nContent-Disposition: attachment; filename=notes.txt\r\n\r\nattached text\r\n\
--OUT--\r\n";
        let p = parse_full(raw.as_bytes(), &env("k2"));
        assert_eq!(p.body_text.trim(), "The plain version of this newsletter.");
        assert_eq!(p.body_html.as_deref(), Some("<p><img src=\"cid:logo\">Hi</p>"));
        assert_eq!(p.category, Category::Notifications);
        assert!(!p.important);
    }

    #[test]
    fn calendar_invites_and_html_only_mail() {
        let raw = "From: cal@x.com\r\nSubject: Invite\r\nContent-Type: multipart/mixed; boundary=B\r\n\r\n\
--B\r\nContent-Type: text/html\r\n\r\n<h1>Standup</h1><p>Daily at ten</p>\r\n\
--B\r\nContent-Type: text/calendar; method=REQUEST\r\n\r\nBEGIN:VCALENDAR\r\nEND:VCALENDAR\r\n\
--B--\r\n";
        let p = parse_full(raw.as_bytes(), &env("k3"));
        assert_eq!(p.category, Category::Invites);
        assert_eq!(p.body_text, "Standup\nDaily at ten");
        assert_eq!(p.message_id_hdr, None);
    }

    #[test]
    fn keys_survive_and_threads_follow_the_reference_root() {
        let root = parse_header_block(b"Message-ID: <root@x>\r\nSubject: Plan\r\n\r\n");
        let reply = parse_header_block(b"Message-ID: <r1@y>\r\nIn-Reply-To: <root@x>\r\nReferences: <root@x>\r\n\r\n");
        let reply2 = parse_header_block(b"Message-ID: <r2@x>\r\nIn-Reply-To: <r1@y>\r\nReferences: <root@x> <r1@y>\r\n\r\n");
        let irt_only = parse_header_block(b"Message-ID: <r3@z>\r\nIn-Reply-To: <root@x>\r\n\r\n");
        assert_eq!(root.thread_id(), reply.thread_id());
        assert_eq!(root.thread_id(), reply2.thread_id());
        assert_eq!(root.thread_id(), irt_only.thread_id());
        assert_eq!(root.key(), key_for_message_id("root@x"));
        assert_eq!(root.key(), key_for_message_id("<root@x>"));
        assert_ne!(root.key(), reply.key());
        assert_eq!(reply2.references, vec!["<root@x>", "<r1@y>"]);
        assert_eq!(reply2.in_reply_to.as_deref(), Some("<r1@y>"));
    }

    #[test]
    fn mail_without_message_id_gets_a_content_key() {
        let a = parse_header_block(b"From: a@x.com\r\nDate: Tue, 14 Nov 2023 22:13:20 +0000\r\nSubject: Hi\r\n\r\n");
        let b = parse_header_block(b"Subject: Hi\r\nFrom: A <A@X.com>\r\nDate: Tue, 14 Nov 2023 23:13:20 +0100\r\n\r\n");
        let c = parse_header_block(b"From: a@x.com\r\nDate: Tue, 14 Nov 2023 22:13:21 +0000\r\nSubject: Hi\r\n\r\n");
        assert!(a.key().starts_with('h'));
        assert_eq!(a.key(), b.key());
        assert_ne!(a.key(), c.key());
        assert!(a.thread_id().starts_with('t'));
    }

    #[test]
    fn bulk_and_automated_headers() {
        assert!(parse_header_block(b"List-Id: <news.x.com>\r\n\r\n").bulk);
        assert!(parse_header_block(b"Precedence: Bulk\r\n\r\n").bulk);
        assert!(parse_header_block(b"Auto-Submitted: auto-generated\r\n\r\n").bulk);
        assert!(!parse_header_block(b"Auto-Submitted: no\r\nSubject: x\r\n\r\n").bulk);
        assert!(!parse_header_block(b"Subject: x\r\n\r\n").bulk);
    }

    #[test]
    fn decodes_a_part_fetched_alone() {
        assert_eq!(decode_part("text/html", Some("utf-8"), "base64", b"PGI+aGk8L2I+").as_deref(), Some("<b>hi</b>"));
        assert_eq!(decode_part("text/plain", Some("iso-8859-1"), "quoted-printable", b"Gr=FC=DFe").as_deref(), Some("Grüße"));
        assert_eq!(decode_part("text/plain", Some("windows-1252"), "8bit", &[0x93, b'q', 0x94]).as_deref(), Some("\u{201c}q\u{201d}"));
    }

    #[test]
    fn snippets_collapse_whitespace_and_cap_length() {
        assert_eq!(snippet_of("  a\r\n\r\n b  \t c "), "a b c");
        assert_eq!(snippet_of(&"word ".repeat(100)).chars().count(), 200);
        assert_eq!(snippet_of("> quoted\n>> more"), "quoted more");
    }
}
