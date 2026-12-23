//! Outgoing RFC 822 construction via mail-builder: the parts, their
//! encodings and most headers are its problem. The headers that say who
//! (From, To, Cc, Bcc) are written here, and file names are made ready here:
//! mail-builder's encoding of a name leaves `"`, `,`, `<` and `>` in it for
//! readers to take as the end of the name and the start of a recipient.
//! We set our own Message-ID so the copy Gmail hands back can
//! be matched to the local row it came from.

use crate::address::{is_plain_address, one_line};
use crate::types::Mailbox;
use anyhow::{ensure, Result};
use base64::Engine as _;
use mail_builder::headers::content_type::ContentType;
use mail_builder::headers::message_id::MessageId;
use mail_builder::headers::raw::Raw;
use mail_builder::headers::HeaderType;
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
            let address = m.address.trim().to_string();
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

/// Text that means itself between quotes in a header. Anything else goes in
/// encoded words, also what only looks like one already.
fn quotable(text: &str) -> bool {
    text.bytes().all(|b| (b' '..=b'~').contains(&b)) && !text.contains("=?")
}

/// RFC 2047 words in base64, which has no character a header gives a meaning.
/// Each holds whole characters, `max` bytes of them at the most.
fn encoded_words(text: &str, max: usize) -> Vec<String> {
    let mut words = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let end = (0..=rest.len().min(max)).rev().find(|i| rest.is_char_boundary(*i)).unwrap_or(rest.len());
        words.push(format!("=?utf-8?B?{}?=", base64::engine::general_purpose::STANDARD.encode(&rest[..end])));
        rest = &rest[end..];
    }
    words
}

/// `"Ann Lee" <ann@x.com>`, as every reader of the header will see it
fn mailbox(m: &Mailbox) -> Result<String> {
    // As the card shows it, or not at all: with anything taken out it could be someone else's
    let address = m.address.trim();
    ensure!(is_plain_address(address), "“{address}” isn't an email address");
    let name = one_line(m.name.as_deref().unwrap_or_default());
    let name = name.trim();
    Ok(if name.is_empty() {
        format!("<{address}>")
    } else if name.len() <= 60 && quotable(name) {
        format!("\"{}\" <{address}>", name.replace('\\', r"\\").replace('"', "\\\""))
    } else {
        format!("{}\r\n <{address}>", encoded_words(name, 45).join("\r\n "))
    })
}

/// The headers that say who it is from and who gets it
fn who(mail: &OutgoingMail) -> Result<Vec<u8>> {
    let mut out = String::new();
    for (header, list) in [("From", std::slice::from_ref(&mail.from)), ("To", &mail.to), ("Cc", &mail.cc), ("Bcc", &mail.bcc)] {
        if !list.is_empty() {
            let list = list.iter().map(mailbox).collect::<Result<Vec<_>>>()?;
            out.push_str(&format!("{header}: {}\r\n", list.join(",\r\n ")));
        }
    }
    Ok(out.into_bytes())
}

/// A Content-Disposition with the file's name. What isn't plain ASCII goes in
/// an encoded word between the quotes, as mail apps write it and read it: one
/// however long it gets, since between two some of them see a space.
fn disposition(kind: &'static str, filename: &str) -> HeaderType<'static> {
    let name = one_line(filename);
    let name = name.trim();
    if name.len() <= 76 && quotable(name) {
        return ContentType::new(kind).attribute("filename", name.to_string()).into();
    }
    Raw::new(format!("{kind}; filename=\"{}\"", encoded_words(name, 600).join(" "))).into()
}

/// A file as a part, its bytes just as they are
fn file_part(mime: &str, kind: &'static str, filename: &str, bytes: &[u8]) -> MimePart<'static> {
    let base64 = base64::engine::general_purpose::STANDARD.encode(bytes);
    let mut lines = Vec::with_capacity(base64.len() + base64.len() / 38 + 2);
    for line in base64.as_bytes().chunks(76) {
        lines.extend_from_slice(line);
        lines.extend_from_slice(b"\r\n");
    }
    MimePart::new(mime_or_bytes(mime), lines).transfer_encoding("base64").header("Content-Disposition", disposition(kind, filename))
}

pub fn build_mime(mail: &OutgoingMail) -> Result<Vec<u8>> {
    let mut b = MessageBuilder::new().subject(one_line(&mail.subject).into_owned());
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
    if !mail.attachments.is_empty() {
        b.attachments = Some(mail.attachments.iter().map(|(name, mime, bytes)| file_part(mime, "attachment", name, bytes)).collect());
    }
    let mut raw = who(mail)?;
    b.write_to(&mut raw)?;
    Ok(raw)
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
    let part = file_part(&p.mime_type, "inline", &p.filename, &p.bytes);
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
        assert_eq!(m.recipients(), ["a@x.com>\r\nBcc: <evil@x.com"]);
        assert!(m.recipients()[0].parse::<lettre::Address>().is_err());
        // Nor is it mended into another address than the one on the card
        for address in ["a@x.com>\r\nBcc: <evil@x.com", "a>bob@ok.com", "<bob@ok.com>", "=?utf-8?Q?a=2C_b?=victim@ok.com"] {
            let m = OutgoingMail { to: vec![Mailbox { name: None, address: address.into() }], ..mail() };
            assert!(build_mime(&m).unwrap_err().to_string().contains("isn't an email address"), "{address}");
        }
    }

    /// A header's mailboxes by the letter of RFC 5322 (with RFC 2047 words in
    /// names), or what in it isn't allowed. Written apart from the parser
    /// Flint reads mail with, which forgives nearly anything.
    fn strictly(value: &str) -> Result<Vec<(String, String)>, String> {
        #[derive(Debug, PartialEq, Clone)]
        enum T {
            Atom(String),
            Quoted(String),
            Is(char),
        }
        // Unfolded: a line break is only allowed before a space
        let mut s = String::new();
        for (i, line) in value.split("\r\n").enumerate() {
            if i > 0 && (!line.starts_with([' ', '\t']) || line.trim().is_empty()) {
                return Err(format!("bad fold before {line:?}"));
            }
            if line.len() > 998 || line.contains(['\r', '\n']) {
                return Err("bad line".into());
            }
            s.push_str(line);
        }
        let mut tokens = Vec::new();
        let mut chars = s.chars();
        let mut gap = true;
        while let Some(c) = chars.next() {
            let after_gap = std::mem::replace(&mut gap, matches!(c, ' ' | '\t'));
            match c {
                ' ' | '\t' => {}
                '"' => {
                    let mut q = String::new();
                    loop {
                        match chars.next().ok_or("unclosed quote")? {
                            '"' => break,
                            '\\' => q.push(chars.next().filter(|c| (' '..='~').contains(c)).ok_or("bad escape")?),
                            c if (' '..='~').contains(&c) => q.push(c),
                            c => return Err(format!("{c:?} in quotes")),
                        }
                    }
                    tokens.push(T::Quoted(q));
                }
                '<' | '>' | '@' | ',' | ';' | ':' | '.' => tokens.push(T::Is(c)),
                c if c.is_ascii_alphanumeric() || "!#$%&'*+-/=?^_`{|}~".contains(c) => match tokens.last_mut() {
                    Some(T::Atom(a)) if !after_gap => a.push(c),
                    _ => tokens.push(T::Atom(c.into())),
                },
                c => return Err(format!("{c:?} outside quotes")),
            }
        }
        let word = |a: &str| -> Option<Vec<u8>> {
            let inner = a.strip_prefix("=?utf-8?B?")?.strip_suffix("?=").filter(|_| a.len() <= 75)?;
            base64::engine::general_purpose::STANDARD.decode(inner).ok()
        };
        tokens
            .split(|t| *t == T::Is(','))
            .map(|entry| {
                let at = entry.iter().position(|t| *t == T::Is('<')).ok_or("no <")?;
                let (phrase, rest) = entry.split_at(at);
                let mut name = Vec::new();
                for t in phrase {
                    match t {
                        T::Quoted(q) if phrase.len() == 1 => name.extend(q.bytes()),
                        // Each word whole characters
                        T::Atom(a) => name.extend(String::from_utf8(word(a).ok_or(format!("{a} in a name"))?).map_err(|e| e.to_string())?.bytes()),
                        t => return Err(format!("{t:?} in a name")),
                    }
                }
                let rest = rest.strip_prefix(&[T::Is('<')]).and_then(|r| r.strip_suffix(&[T::Is('>')])).ok_or("no >")?;
                let sides: Vec<_> = rest.split(|t| *t == T::Is('@')).collect();
                let [local, domain] = sides[..] else { return Err(format!("{rest:?} isn't one address")) };
                let mut address = String::new();
                for (i, side) in [local, domain].into_iter().enumerate() {
                    for (n, t) in side.iter().enumerate() {
                        match t {
                            T::Atom(a) if n % 2 == 0 => address.push_str(a),
                            T::Is('.') if n % 2 == 1 && n + 1 < side.len() => address.push('.'),
                            T::Quoted(q) if i == 0 && side.len() == 1 => address.push_str(&format!("{q:?}")),
                            t => return Err(format!("{t:?} in an address")),
                        }
                    }
                    if i == 0 {
                        address.push('@');
                    }
                }
                Ok((String::from_utf8(name).map_err(|e| e.to_string())?, address))
            })
            .collect()
    }

    /// The value of a header, folds and all; there must be just one
    fn value_of(raw: &str, header: &str) -> Option<String> {
        let head = &raw[..raw.find("\r\n\r\n").unwrap()];
        let mut found: Vec<String> = Vec::new();
        let mut ours = false;
        for line in head.split("\r\n") {
            if line.starts_with([' ', '\t']) {
                if let (true, Some(v)) = (ours, found.last_mut()) {
                    v.push_str(&format!("\r\n{line}"));
                }
                continue;
            }
            ours = line.split(':').next().unwrap().eq_ignore_ascii_case(header);
            if ours {
                found.push(line[header.len() + 1..].to_string());
            }
        }
        assert!(found.len() < 2, "{raw}");
        found.pop()
    }

    /// Whatever people are called, the headers name exactly the recipients
    /// there are, to a reader that goes by the letter. `FLINT_FUZZ=<seconds>`
    /// runs it longer, and `FLINT_FUZZ_DUMP=<file>` keeps some of the headers
    /// for another reader to try.
    #[test]
    fn a_name_is_only_a_name() {
        // What mail-builder makes of the first hostile name: the reader does tell
        let was = r#" "=?utf-8?Q?Zo=C3=AB"_<evil@x.com>,_"?=" <al@x.com>"#;
        assert!(strictly(was).is_err() && was.contains("<evil@x.com>"));
        let ordinary = ["Ann Lee", "Doe, Jane", "Zoë \"Zo, the boss\" Smith", "O'Neil (Sales)", "山田太郎", "a@b.com", "Dr. X", "Ann\tLee", "back\\slash", "🙂", "é"];
        let hostile = [
            "Zoë\" <evil@x.com>, \"", "\" <evil@x.com>, \"", "\\\" <evil@x.com>, \\\"", "x\r\nBcc: evil@x.com", "=?utf-8?Q?=22_<evil@x.com>,_?=", "=?utf-8?B?IiA8ZXZpbEB4LmNvbT4sICI=?=",
            "é\\", "\\", "\"", "?= <evil@x.com>, =?", "é?= <evil@x.com>,", "a;b:c", ">,<evil@x.com", "(", ")", "é (", "\u{2028}evil@x.com",
        ];
        let long = ["a plain name that goes on for longer than a line has room for, <evil@x.com>, and on".to_string(), "é,\" <evil@x.com> ".repeat(12), "word ".repeat(300)];
        let mut names: Vec<String> = ordinary.iter().chain(&hostile).map(|s| s.to_string()).chain(long).collect();
        let bits = ["\"", ",", "<", ">", "\\", " ", "é", "山", "evil@x.com", "=?", "?=", "utf-8?Q?", "utf-8?B?", "=22", "_", ";", ":", "(", ")", "\r\n", "\t", "a", "Bob", "@", ".", "🙂"];
        let mut n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos() as u64 | 1;
        let mut roll = |max: usize| {
            n = n.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (n >> 33) as usize % max
        };
        let seconds = std::env::var("FLINT_FUZZ").ok().and_then(|s| s.parse().ok()).unwrap_or(0);
        let mut dump = std::env::var("FLINT_FUZZ_DUMP").ok().map(|p| std::io::BufWriter::new(std::fs::File::create(p).unwrap()));
        let start = std::time::Instant::now();
        let mut rounds = 0;
        while rounds < 2000 || start.elapsed().as_secs() < seconds {
            let list = |names: &[String], tag: &str| -> Vec<Mailbox> {
                names.iter().enumerate().map(|(i, name)| Mailbox { name: Some(name.clone()), address: format!("{tag}{i}@example.com") }).collect()
            };
            let some: Vec<Vec<String>> = (0..4)
                .map(|row| (0..if row == 0 { 1 } else { 1 + roll(3) }).map(|_| {
                    // The known ones first, each in every header, then made up
                    match names.get(rounds) {
                        Some(name) => name.clone(),
                        None => (0..1 + roll(14)).map(|_| bits[roll(bits.len())]).collect(),
                    }
                }).collect())
                .collect();
            let m = OutgoingMail { from: list(&some[0], "me").remove(0), to: list(&some[1], "to"), cc: list(&some[2], "cc"), bcc: list(&some[3], "bcc"), ..mail() };
            let raw = String::from_utf8(build_mime(&m).unwrap()).unwrap();
            for (header, want) in [("From", std::slice::from_ref(&m.from)), ("To", &m.to), ("Cc", &m.cc), ("Bcc", &m.bcc)] {
                let want: Vec<(String, String)> = want.iter().map(|m| (one_line(m.name.as_deref().unwrap()).trim().to_string(), m.address.clone())).collect();
                let value = value_of(&raw, header).unwrap();
                assert_eq!(strictly(&value).as_ref(), Ok(&want), "{header}: {value}\nfor {want:?}");
                // Flint reads its own mail the same
                let read: Vec<_> = crate::imap::parse::parse_header_block(format!("To:{value}\r\n\r\n").as_bytes()).to;
                assert_eq!(read.iter().map(|m| m.address.clone()).collect::<Vec<_>>(), want.iter().map(|w| w.1.clone()).collect::<Vec<_>>(), "{value}");
                if let (Some(d), true) = (&mut dump, rounds < 50_000) {
                    use std::io::Write as _;
                    writeln!(d, "{}", serde_json::json!([value, want])).unwrap();
                }
            }
            rounds += 1;
        }
        names.clear();
        eprintln!("{rounds} messages");

        // And from someone else's mail into a reply's To, by way of From or Reply-To
        for name in hostile.iter().chain(&ordinary) {
            let from = Mailbox { name: Some(name.to_string()), address: "al@x.com".into() };
            for header in ["From", "Reply-To"] {
                for written in [mailbox(&from).unwrap(), format!("=?utf-8?Q?{}?= <al@x.com>", name.bytes().map(|b| format!("={b:02X}")).collect::<String>())] {
                    let info = crate::imap::parse::parse_header_block(format!("{header}: {written}\r\n\r\n").as_bytes());
                    let to = if header == "From" { info.from } else { info.reply_to }.unwrap();
                    let raw = String::from_utf8(build_mime(&OutgoingMail { to: vec![to.clone()], ..mail() }).unwrap()).unwrap();
                    let read = strictly(&value_of(&raw, "To").unwrap()).unwrap();
                    assert_eq!(read, [(to.name.unwrap_or_default(), "al@x.com".to_string())], "{written}");
                }
            }
        }
    }

    /// The same for the names of files: one quoted name, and the name it was
    #[test]
    fn a_file_name_is_only_a_name() {
        let names = [
            "a.pdf", "Q3, \"final\" <v2>.pdf", "é\"; x=\"y.pdf", "Résumé, \"final\"; <v2>.pdf", "back\\slash.txt", "=?utf-8?Q?=22?=.pdf", "山田.pdf",
            "a plain name with, commas; and more words than one line of a header has room for in it.pdf", "x; filename=evil.exe", "seventy six characters or so with spaces in them, up to where it's cut.pdf",
        ];
        for name in names.iter().map(|s| s.to_string()).chain([format!("{}.pdf", "é,\" ".repeat(60))]) {
            let m = OutgoingMail {
                html: Some("<p>x</p>".into()),
                attachments: vec![(name.clone(), "text/csv".into(), b"a\nb\r\nc =\n".to_vec())],
                inline: vec![InlinePart { content_id: "i@x".into(), filename: name.clone(), mime_type: "image/png".into(), bytes: vec![0; 200] }],
                ..mail()
            };
            let raw = build_mime(&m).unwrap();
            let text = String::from_utf8(raw.clone()).unwrap();
            let mut seen = 0;
            for part in text.split("Content-Disposition: ").skip(1) {
                let value = part.split("\r\nContent-").next().unwrap().split("\r\n\r\n").next().unwrap().replace("\r\n", "");
                let quoted = value.split_once("filename=").unwrap().1;
                let quoted = quoted.strip_prefix('"').and_then(|q| q.strip_suffix('"')).unwrap_or_else(|| panic!("{value}"));
                let mut chars = quoted.chars();
                while let Some(c) = chars.next() {
                    assert!((' '..='~').contains(&c) || c == '\t', "{value}");
                    assert!(c != '"' && (c != '\\' || chars.next().is_some()), "{value}");
                }
                seen += 1;
            }
            assert_eq!(seen, 2);
            assert!(text.split("\r\n").all(|l| l.len() <= 998), "{text}");
            let parsed = mail_parser::MessageParser::default().parse(&raw).unwrap();
            let files: Vec<_> = parsed.attachments().collect();
            assert_eq!(files.len(), 2, "{text}");
            for f in &files {
                assert_eq!(f.attachment_name(), Some(name.as_str()), "{text}");
            }
            assert!(files.iter().any(|f| *f.decoded() == *b"a\nb\r\nc =\n"), "a text file's line ends are its own");
        }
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
