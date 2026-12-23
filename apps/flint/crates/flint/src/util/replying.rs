//! What a reply or a forward is made of, worked out from the message it
//! answers: which message that is, who it goes to, its subject and threading
//! headers, and the original quoted under it in both the text and the HTML
//! part. No UI and no storage here; `views/recipients.rs` edits the
//! recipients and `app.rs` puts the message together.
//!
//! A draft keeps its quote inside its own body, as every other client does.
//! [`taken_apart`] parts the two again when it is reopened, so a draft
//! started here can be finished in Gmail and the other way round.

use crate::util::dates::long_date;
use crate::util::from_html::html_to_markdown;
use crate::util::identity::{address_key, format_address_list, format_mailbox, normalize_subject};
use crate::util::mailhtml::{escape_html, markdown_to_html, markdown_to_text};
use flint_core::storage::html_to_text::html_to_text;
use flint_core::{one_line, AccountId, Category, Folder, Mailbox, MessageState, MsgIdHeader, ThreadKey, WireMessage};
use regex::Regex;
use std::collections::HashSet;
use std::sync::LazyLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplyKind {
    Reply,
    ReplyAll,
    Forward,
}

/// Everyone a message goes to
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Recipients {
    pub to: Vec<Mailbox>,
    pub cc: Vec<Mailbox>,
    pub bcc: Vec<Mailbox>,
}

impl Recipients {
    pub fn to(to: Vec<Mailbox>) -> Self {
        Recipients { to, ..Default::default() }
    }

    pub fn is_empty(&self) -> bool {
        self.iter().next().is_none()
    }

    pub fn iter(&self) -> impl Iterator<Item = &Mailbox> {
        self.to.iter().chain(&self.cc).chain(&self.bcc)
    }
}

/// Where a message sits among others: its threading headers, and the Gmail
/// conversation it belongs to on the account that holds it
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ThreadLink {
    pub in_reply_to: Option<MsgIdHeader>,
    pub references: Vec<MsgIdHeader>,
    pub thread: Option<(AccountId, ThreadKey)>,
    pub category: Category,
}

impl ThreadLink {
    /// A reply to `m`
    pub fn reply_to(m: &WireMessage) -> Self {
        let mut references = m.references.clone();
        if let Some(id) = m.message_id_hdr.clone().filter(|id| !references.contains(id)) {
            references.push(id);
        }
        ThreadLink {
            in_reply_to: m.message_id_hdr.clone(),
            references,
            thread: m.thread_id.clone().map(|t| (m.account_id.clone(), t)),
            category: m.category,
        }
    }

    /// A forward of `m`: in its conversation, but answering no one (so the
    /// original isn't marked as replied to)
    pub fn forward_of(m: &WireMessage) -> Self {
        ThreadLink { in_reply_to: None, ..Self::reply_to(m) }
    }

    /// With the conversation id of any message in `thread`, for an original
    /// too new to have been given its own
    pub fn within(mut self, thread: &[WireMessage]) -> Self {
        let id_of = |m: &WireMessage| m.thread_id.clone().map(|t| (m.account_id.clone(), t));
        self.thread = self.thread.or_else(|| thread.iter().rev().find_map(id_of));
        self
    }

    /// The link a stored draft has
    pub fn of_draft(d: &WireMessage) -> Self {
        ThreadLink {
            in_reply_to: d.in_reply_to.clone(),
            references: d.references.clone(),
            thread: d.thread_id.clone().map(|t| (d.account_id.clone(), t)),
            category: d.category,
        }
    }

    /// The conversation to send into from `account`: a thread id means
    /// nothing on another account
    pub fn thread_on(&self, account: &AccountId) -> Option<ThreadKey> {
        self.thread.as_ref().filter(|(a, _)| a == account).map(|(_, t)| t.clone())
    }
}

fn is_forward(subject: &str) -> bool {
    let s = subject.trim_start().to_ascii_lowercase();
    s.starts_with("fwd:") || s.starts_with("fw:")
}

/// The message Reply, Reply all and Forward act on when none was chosen: the
/// newest one that went out or came in. A forward of the user's own went to
/// someone outside the conversation, so it is only answered when there is
/// nothing else.
pub fn default_target(thread: &[WireMessage], is_own: impl Fn(&str) -> bool) -> Option<&WireMessage> {
    let mut sent: Vec<&WireMessage> = thread
        .iter()
        .filter(|m| m.folder != Folder::Drafts && !matches!(m.state, MessageState::Draft | MessageState::Failed))
        .collect();
    sent.sort_by_key(|m| m.date_ms);
    let passed_on = |m: &WireMessage| is_own(&m.from.address) && is_forward(&m.subject);
    sent.iter().rev().find(|m| !passed_on(m)).or(sent.last()).copied()
}

/// Who a reply to `m` goes to. The user's own message is answered to the
/// people it was sent to; anyone else's to its Reply-To or sender. Reply all
/// adds the rest of To and Cc, less every address of the user's own. Nobody
/// is listed twice, and people blind-copied are never brought in.
pub fn reply_recipients(m: &WireMessage, all: bool, is_own: impl Fn(&str) -> bool) -> Recipients {
    let own_message = is_own(&m.from.address);
    let mut seen: HashSet<String> = HashSet::new();
    let mut take = |list: &[Mailbox], keep_own: bool| -> Vec<Mailbox> {
        list.iter()
            .filter(|r| !r.address.trim().is_empty() && (keep_own || !is_own(&r.address)))
            .filter(|r| seen.insert(r.address.trim().to_lowercase()))
            .cloned()
            .collect()
    };
    if own_message {
        let to = take(&m.to, false);
        let cc = if all { take(&m.cc, false) } else { Vec::new() };
        if to.is_empty() && cc.is_empty() {
            // Only the user's own addresses: a sent message goes back to where
            // it went, one that came in (from another account) to its sender
            let back = if m.folder == Folder::Sent { &m.to } else { std::slice::from_ref(&m.from) };
            return Recipients::to(take(back, true));
        }
        return Recipients { to, cc, bcc: Vec::new() };
    }
    let sender = m.reply_to.clone().unwrap_or_else(|| m.from.clone());
    // Whoever they ask to be answered at, even when that is the user
    let mut to = take(&[sender], true);
    if !all {
        return Recipients::to(to);
    }
    to.extend(take(&m.to, false));
    Recipients { to, cc: take(&m.cc, false), bcc: Vec::new() }
}

/// Whether Reply all would reach anyone Reply wouldn't
pub fn has_others(m: &WireMessage, is_own: impl Fn(&str) -> bool + Copy) -> bool {
    reply_recipients(m, true, is_own) != reply_recipients(m, false, is_own)
}

pub fn reply_subject(subject: &str) -> String {
    let subject = one_line(subject);
    if subject.trim_start().to_ascii_lowercase().starts_with("re:") {
        subject.to_string()
    } else {
        format!("Re: {subject}")
    }
}

pub fn forward_subject(subject: &str) -> String {
    format!("Fwd: {}", normalize_subject(&one_line(subject))).trim_end().to_string()
}

// ---------- the quoted original ----------

/// The original under a reply or a forward, ready to go into both parts
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Quote {
    /// Already sanitized
    pub html: String,
    pub text: String,
}

/// Spaced the way `sanitize_quoted` writes it, so a reopened draft's quote is the same quote
const BLOCKQUOTE: &str =
    r#"<blockquote class="gmail_quote" style="margin:0px 0px 0px 0.8ex;border-left:1px solid rgb(204, 204, 204);padding-left:1ex">"#;

/// "On Wed, Nov 4, 2026 at 9:12 AM, Priya Raghavan wrote:" and the original
/// under it. `name` is the sender as Flint shows them.
pub fn reply_quote(m: &WireMessage, name: &str) -> Quote {
    let line = format!("On {}, {} wrote:", long_date(m.date_ms), one_line(name));
    let html = without_cid_images(&original_html(m));
    Quote {
        html: format!(
            r#"<div class="gmail_quote"><div dir="ltr" class="gmail_attr">{}<br></div>{BLOCKQUOTE}{}</blockquote></div>"#,
            escape_html(&line),
            sanitize_quoted(&html)
        ),
        text: format!("{line}\n\n{}", quote_lines(&original_text(m))).trim_end().to_string(),
    }
}

/// The forwarded message with the header block every client puts above it.
/// Blind copies are left out: they are nobody else's business.
pub fn forward_quote(m: &WireMessage) -> Quote {
    let person = |p: &Mailbox| {
        let address = escape_html(&p.address).replace('"', "&quot;");
        let link = format!(r#"<a href="mailto:{address}">{address}</a>"#);
        match p.name.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
            Some(name) => format!("{} &lt;{link}&gt;", escape_html(name)),
            None => link,
        }
    };
    let people = |list: &[Mailbox]| list.iter().map(person).collect::<Vec<_>>().join(", ");
    let mut rows = vec![
        ("From", people(std::slice::from_ref(&m.from)), format_mailbox(&m.from)),
        ("Date", escape_html(&long_date(m.date_ms)), long_date(m.date_ms)),
        ("Subject", escape_html(&m.subject), m.subject.clone()),
        ("To", people(&m.to), format_address_list(&m.to)),
    ];
    if !m.cc.is_empty() {
        rows.push(("Cc", people(&m.cc), format_address_list(&m.cc)));
    }
    let title = "---------- Forwarded message ---------";
    let head_html: String = rows.iter().map(|(k, v, _)| format!("{k}: {v}<br>")).collect();
    let head_text: String = rows.iter().map(|(k, _, v)| format!("{k}: {}\n", one_line(v))).collect();
    Quote {
        html: format!(
            r#"<div class="gmail_quote"><div dir="ltr" class="gmail_attr">{title}<br>{head_html}</div><br>{}</div>"#,
            sanitize_quoted(&original_html(m))
        ),
        text: format!("{title}\n{head_text}\n{}", original_text(m)).trim_end().to_string(),
    }
}

fn original_text(m: &WireMessage) -> String {
    let text = match (&m.body_html, m.body_text.trim().is_empty()) {
        (Some(html), true) => html_to_text(html),
        _ => m.body_text.clone(),
    };
    text.replace("\r\n", "\n").trim().to_string()
}

fn original_html(m: &WireMessage) -> String {
    match &m.body_html {
        Some(html) => html.to_string(),
        None => format!("<div>{}</div>", escape_html(&original_text(m)).replace('\n', "<br>\n")),
    }
}

/// `> ` before every line; a line that is itself quoted gets just another `>`
fn quote_lines(text: &str) -> String {
    text.lines()
        .map(|l| match l {
            "" => ">".to_string(),
            l if l.starts_with('>') => format!(">{l}"),
            l => format!("> {l}"),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// A reply doesn't carry the original's in-body images; say where they were
fn without_cid_images(html: &str) -> String {
    static IMG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?i)<img\b(?:[^>"']|"[^"]*"|'[^']*')*>"#).unwrap());
    static CID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?i)\bsrc\s*=\s*["']?\s*cid:"#).unwrap());
    static ALT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?i)\balt\s*=\s*(?:"([^"]*)"|'([^']*)')"#).unwrap());
    IMG.replace_all(html, |c: &regex::Captures| {
        let tag = &c[0];
        if !CID.is_match(tag) {
            return tag.to_string();
        }
        let alt = ALT.captures(tag).and_then(|a| a.get(1).or(a.get(2)).map(|m| m.as_str().trim().to_string()));
        match alt.filter(|a| !a.is_empty()) {
            // Still inside HTML, so what it held is escaped already
            Some(alt) => format!("[image: {}]", alt.replace('<', "&lt;").replace('>', "&gt;")),
            None => "[image]".to_string(),
        }
    })
    .into_owned()
}

/// The original as it may go out again under the user's name: its layout and
/// inline styles kept, scripts, forms, stylesheets and event handlers gone
fn sanitize_quoted(html: &str) -> String {
    static STYLES: &[&str] = &[
        "background", "background-color", "border", "border-bottom", "border-collapse", "border-color", "border-left",
        "border-radius", "border-right", "border-spacing", "border-style", "border-top", "border-width", "color",
        "direction", "display", "font", "font-family", "font-size", "font-style", "font-weight", "height",
        "letter-spacing", "line-height", "list-style", "list-style-type", "margin", "margin-bottom", "margin-left",
        "margin-right", "margin-top", "max-width", "min-width", "mso-line-height-rule", "overflow-wrap", "padding",
        "padding-bottom", "padding-left", "padding-right", "padding-top", "table-layout", "text-align",
        "text-decoration", "text-indent", "text-transform", "vertical-align", "white-space", "width", "word-break",
        "word-wrap",
    ];
    ammonia::Builder::default()
        .add_tags(["font", "center", "u", "big", "tt"])
        .clean_content_tags(["style", "script", "title", "head"].into_iter().collect())
        .add_generic_attributes([
            "style", "align", "valign", "bgcolor", "width", "height", "dir", "class", "color", "face", "size", "border",
            "cellpadding", "cellspacing", "colspan", "rowspan", "type", "start",
        ])
        .filter_style_properties(STYLES.iter().copied().collect())
        .url_schemes(["http", "https", "mailto", "tel", "data", "cid"].into_iter().collect())
        .link_rel(None)
        .attribute_filter(|element, attribute, value| match attribute {
            // The sender's class names mean nothing here; Gmail's mark quotes
            "class" => {
                let kept: Vec<&str> = value.split_whitespace().filter(|c| c.starts_with("gmail_")).collect();
                (!kept.is_empty()).then(|| kept.join(" ").into())
            }
            "href" if element == "a" && value.trim_start().to_ascii_lowercase().starts_with("data:") => None,
            _ => Some(value.into()),
        })
        .clean(html)
        .to_string()
}

/// The user's text and the quote under it as one part each
pub fn with_quote_text(own: &str, quote: Option<&Quote>) -> String {
    match quote {
        None => own.to_string(),
        Some(q) if own.trim().is_empty() => q.text.clone(),
        Some(q) => format!("{}\n\n{}", own.trim_end(), q.text),
    }
}

/// `own` HTML with the quote under it; None when there is neither
pub fn with_quote_html(own: Option<String>, quote: Option<&Quote>) -> Option<String> {
    match (own, quote) {
        (own, None) => own,
        (None, Some(q)) => Some(q.html.clone()),
        (Some(own), Some(q)) => Some(format!("{own}{}", q.html)),
    }
}

/// A stored draft's own HTML and the quote under it, if it has one. The
/// quote starts at the first element marked as one; what follows stays with
/// it, so nothing written between or under quoted lines elsewhere is lost.
/// `text` is the draft's plain part, `markdown` turns its own HTML editable.
pub fn split_quote(html: &str, text: &str, markdown: impl Fn(&str) -> String) -> (String, Option<Quote>) {
    let Some(at) = quote_start(html) else {
        return (markdown(html), None);
    };
    let own = markdown(&html[..at]);
    let quoted = sanitize_quoted(&html[at..]);
    let text = quote_text(&own, text).unwrap_or_else(|| html_to_text(&quoted));
    (own, Some(Quote { html: quoted, text }))
}

/// Where the first element marked as a quote starts
fn quote_start(html: &str) -> Option<usize> {
    static GMAIL: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"(?i)<div\b[^>]*\bclass\s*=\s*["'][^"']*\bgmail_quote\b[^>]*>"#).unwrap());
    static CITE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"(?i)<blockquote\b[^>]*\btype\s*=\s*["']?cite\b[^>]*>"#).unwrap());
    GMAIL.find(html).or_else(|| CITE.find(html)).map(|m| m.start())
}

/// What goes under the user's text when a message is sent
#[derive(Clone, Copy)]
pub struct Signature<'a> {
    pub html: &'a str,
    pub text: &'a str,
}

/// [`split_quote`] for a stored draft (or a message that failed to go), with
/// what the user typed in it if it was written here. That is what comes back,
/// as long as it still makes the HTML that is stored: a draft changed in
/// another program is read from its HTML. A signature under it is left out,
/// since sending adds it again.
pub fn taken_apart(html: &str, text: &str, source: Option<&str>, signature: Signature) -> (String, Option<Quote>) {
    let plain = |s: &str| s.replace("\r\n", "\n").trim_end().to_string();
    let made = source.map(|s| (s, markdown_to_html(s)));
    let is_made = |own: &str, under: &str| made.as_ref().is_some_and(|(_, m)| plain(own) == plain(&format!("{m}{under}")));
    let own_html = &html[..quote_start(html).unwrap_or(html.len())];
    let signed = !signature.html.is_empty() && !is_made(own_html, "") && is_made(own_html, signature.html);
    let mut text = plain(text);
    if let (true, Some(s)) = (signed, source) {
        // The quote's text is what follows the user's own: take the signature from between them
        let own = markdown_to_text(s);
        if let Some(rest) = text.strip_prefix(&own).and_then(|r| r.trim_start().strip_prefix(signature.text.trim())) {
            text = format!("{own}{rest}");
        }
    }
    split_quote(html, &text, |own| match source {
        Some(s) if signed || is_made(own, "") => s.to_string(),
        _ => html_to_markdown(own),
    })
}

/// The quote's half of a draft's plain part: what follows the user's own
/// text, or else from the line that introduces it
fn quote_text(own: &str, text: &str) -> Option<String> {
    static START: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?m)^(?:-{5,} ?Forwarded message ?-{5,}\s*$|On [^\n]+(?:\n[^\n>][^\n]*){0,2}\bwrote:\s*\n\s*>)").unwrap()
    });
    let text = text.replace("\r\n", "\n");
    let own = markdown_to_text(own);
    let rest = text.trim_start().strip_prefix(own.trim()).map(str::trim).filter(|r| !own.trim().is_empty() && !r.is_empty());
    let rest = rest.map(str::to_string).or_else(|| START.find(&text).map(|m| text[m.start()..].trim_end().to_string()));
    rest.filter(|r| !r.is_empty())
}

/// Addresses compared the way accounts are: case and Gmail "+tag" ignored
pub fn own_among<'a>(accounts: impl Iterator<Item = &'a str>, address: &str) -> bool {
    let key = address_key(address.trim());
    let mut accounts = accounts;
    accounts.any(|a| address_key(a) == key)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn mb(name: &str, address: &str) -> Mailbox {
        Mailbox { name: (!name.is_empty()).then(|| name.into()), address: address.into() }
    }

    fn list(addresses: &[&str]) -> Vec<Mailbox> {
        addresses.iter().map(|a| mb("", a)).collect()
    }

    fn addrs(l: &[Mailbox]) -> Vec<&str> {
        l.iter().map(|m| m.address.as_str()).collect()
    }

    /// The user has two accounts
    fn own(a: &str) -> bool {
        own_among(["me@home.com", "Me@Work.com"].into_iter(), a)
    }

    pub(crate) fn msg(id: i64, from: &str, to: &[&str], cc: &[&str]) -> WireMessage {
        WireMessage {
            id: flint_core::MessageId::new(id),
            account_id: "a".into(),
            gmail_id: Some(format!("g{id}").into()),
            thread_id: Some("t".into()),
            thread_key: "t".into(),
            message_id_hdr: Some(format!("<{id}@x>").into()),
            in_reply_to: None,
            references: vec!["<0@x>".into()],
            from: mb("Priya Raghavan", from),
            to: list(to),
            cc: list(cc),
            bcc: vec![],
            reply_to: None,
            subject: "Trip".into(),
            date_ms: id * 1000,
            snippet: String::new(),
            body_text: "Hello\r\n\r\n> earlier\r\nBye".into(),
            body_html: None,
            folder: if own(from) { Folder::Sent } else { Folder::Inbox },
            seen: true,
            flagged: false,
            answered: false,
            category: Category::default(),
            important: false,
            state: MessageState::Synced,
            send_after_ms: None,
            send_error: None,
            attachments: vec![],
            downloaded: flint_core::Downloaded::ALL,
        }
    }

    #[test]
    fn a_reply_goes_to_the_sender_or_where_they_ask() {
        let mut m = msg(1, "p@x.com", &["me@home.com", "j@x.com"], &["s@x.com"]);
        assert_eq!(reply_recipients(&m, false, own), Recipients::to(vec![mb("Priya Raghavan", "p@x.com")]));
        m.reply_to = Some(mb("", "list@x.com"));
        assert_eq!(addrs(&reply_recipients(&m, false, own).to), ["list@x.com"]);
        assert_eq!(addrs(&reply_recipients(&m, true, own).to), ["list@x.com", "j@x.com"]);
    }

    #[test]
    fn reply_all_leaves_out_the_user_and_repeats() {
        let m = msg(
            1,
            "p@x.com",
            &["ME@home.com", "j@x.com", "P@X.com", "me+trips@work.com"],
            &["J@x.com", "s@x.com", "me@work.com", "S@X.COM"],
        );
        let r = reply_recipients(&m, true, own);
        assert_eq!(addrs(&r.to), ["p@x.com", "j@x.com"]);
        assert_eq!(addrs(&r.cc), ["s@x.com"]);
        assert!(r.bcc.is_empty() && has_others(&m, own));
        assert!(!has_others(&msg(1, "p@x.com", &["me@home.com"], &["me@work.com"]), own));
    }

    #[test]
    fn replying_to_ones_own_message_goes_to_its_recipients() {
        let mut m = msg(2, "me@home.com", &["p@x.com", "me@work.com"], &["s@x.com"]);
        m.bcc = list(&["hidden@x.com"]);
        assert_eq!(addrs(&reply_recipients(&m, false, own).to), ["p@x.com"]);
        let all = reply_recipients(&m, true, own);
        assert_eq!((addrs(&all.to), addrs(&all.cc)), (vec!["p@x.com"], vec!["s@x.com"]));
        assert!(all.iter().all(|r| r.address != "hidden@x.com"));
        // Between the user's own accounts: to the other end, from either side
        let sent = msg(3, "me@home.com", &["me@work.com"], &[]);
        assert_eq!(addrs(&reply_recipients(&sent, true, own).to), ["me@work.com"]);
        let received = WireMessage { folder: Folder::Inbox, ..sent };
        assert_eq!(addrs(&reply_recipients(&received, false, own).to), ["me@home.com"]);
    }

    #[test]
    fn answers_the_newest_message_that_really_went_out() {
        let theirs = msg(1, "p@x.com", &["me@home.com"], &[]);
        let mine = msg(2, "me@home.com", &["p@x.com"], &[]);
        let mut fwd = msg(3, "me@home.com", &["boss@x.com"], &[]);
        fwd.subject = "Fwd: Trip".into();
        let mut draft = msg(4, "me@home.com", &["p@x.com"], &[]);
        draft.folder = Folder::Drafts;
        let mut failed = msg(5, "me@home.com", &["p@x.com"], &[]);
        failed.state = MessageState::Failed;
        let thread = [failed, theirs, draft.clone(), fwd.clone(), mine];
        assert_eq!(default_target(&thread, own).unwrap().id, flint_core::MessageId::new(2));
        assert_eq!(default_target(&[fwd], own).unwrap().id, flint_core::MessageId::new(3));
        assert!(default_target(&[draft], own).is_none());
    }

    #[test]
    fn subjects_and_threading() {
        assert_eq!(reply_subject("Trip"), "Re: Trip");
        assert_eq!(reply_subject("RE: Trip"), "RE: Trip");
        assert_eq!(forward_subject("Re: Fwd: Trip"), "Fwd: Trip");
        assert_eq!(forward_subject(""), "Fwd:");
        let m = msg(1, "p@x.com", &["me@home.com"], &[]);
        let l = ThreadLink::reply_to(&m);
        assert_eq!(l.in_reply_to, Some("<1@x>".into()));
        assert_eq!(l.references.iter().map(|r| r.to_string()).collect::<Vec<_>>(), ["<0@x>", "<1@x>"]);
        let f = ThreadLink::forward_of(&m);
        assert_eq!((f.in_reply_to.clone(), f.references.clone()), (None, l.references));
        assert_eq!(f.thread_on(&"a".into()), Some("t".into()));
        assert_eq!(f.thread_on(&"other".into()), None);
        // Just sent, no conversation id yet: the one beside it knows
        let new = WireMessage { thread_id: None, ..m.clone() };
        assert_eq!(ThreadLink::reply_to(&new).thread, None);
        assert_eq!(ThreadLink::reply_to(&new).within(&[m, new.clone()]).thread_on(&"a".into()), Some("t".into()));
    }

    #[test]
    fn a_reply_quotes_the_original_in_both_parts() {
        let q = reply_quote(&msg(1, "p@x.com", &["me@home.com"], &[]), "Priya <R>");
        let line = format!("On {}, Priya <R> wrote:", long_date(1000));
        assert_eq!(q.text, format!("{line}\n\n> Hello\n>\n>> earlier\n> Bye"));
        assert!(q.html.starts_with(r#"<div class="gmail_quote"><div dir="ltr" class="gmail_attr">On "#), "{}", q.html);
        assert!(q.html.contains("Priya &lt;R&gt; wrote:<br></div><blockquote"), "{}", q.html);
        assert!(q.html.contains("&gt; earlier<br>"), "{}", q.html);
    }

    #[test]
    fn a_forward_names_everyone_but_the_blind_copies() {
        let mut m = msg(1, "p@x.com", &["me@home.com", "j@x.com"], &["s@x.com"]);
        m.bcc = list(&["hidden@x.com"]);
        m.subject = "A <b> & c".into();
        let q = forward_quote(&m);
        let date = long_date(1000);
        assert_eq!(
            q.text,
            format!(
                "---------- Forwarded message ---------\nFrom: Priya Raghavan <p@x.com>\nDate: {date}\nSubject: A <b> & c\nTo: me@home.com, j@x.com\nCc: s@x.com\n\nHello\n\n> earlier\nBye"
            )
        );
        assert!(q.html.contains(r#"From: Priya Raghavan &lt;<a href="mailto:p@x.com">p@x.com</a>&gt;<br>"#), "{}", q.html);
        assert!(q.html.contains("Subject: A &lt;b&gt; &amp; c<br>"), "{}", q.html);
        assert!(!q.html.contains("hidden") && !q.text.contains("hidden"));
    }

    #[test]
    fn quoted_html_keeps_its_layout_and_loses_what_could_act() {
        let mut m = msg(1, "p@x.com", &["me@home.com"], &[]);
        m.body_html = Some(
            r##"<html><head><style>p{color:red}</style></head><body><table class="wrap" bgcolor="#fff"><tr><td style="padding:8px;position:fixed" onclick="x()">Hi <a href="https://ok">ok</a><a href="javascript:x">j</a></td></tr></table><script>evil()</script><form><input name="p"></form><img alt="Sign-ups > 3" src="cid:c@x"><img src="https://h/a.png"></body></html>"##
                .into(),
        );
        let q = reply_quote(&m, "Priya");
        for gone in ["evil", "onclick", "javascript", "color:red", "fixed", "<form", "<input", "wrap", "cid:"] {
            assert!(!q.html.contains(gone), "{gone} in {}", q.html);
        }
        assert!(q.html.contains("<table") && q.html.contains("padding:8px") && q.html.contains(r#"href="https://ok""#), "{}", q.html);
        assert!(q.html.contains("[image: Sign-ups &gt; 3]") && q.html.contains("https://h/a.png"), "{}", q.html);
        // A forward sends the image itself along
        assert!(forward_quote(&m).html.contains("cid:c@x"));
    }

    /// What a draft's save and reopen do to its two halves
    fn reopened(own: &str, q: &Quote) -> (String, Option<Quote>) {
        let html = with_quote_html((!own.is_empty()).then(|| markdown_to_html(own)), Some(q)).unwrap();
        split_quote(&html, &with_quote_text(&markdown_to_text(own), Some(q)), html_to_markdown)
    }

    #[test]
    fn a_draft_comes_apart_as_it_was_put_together() {
        let mut m = msg(1, "p@x.com", &["me@home.com"], &[]);
        for body in [None, Some(r#"<div class="gmail_quote"><blockquote>older</blockquote></div><p>x &amp; y</p>"#)] {
            m.body_html = body.map(Into::into);
            for q in [reply_quote(&m, "Priya"), forward_quote(&m)] {
                for own in ["Sounds **good**\n\n- one\n- two", "", "On it.\n\nOn Monday I wrote:\n\n> a line"] {
                    let (back, quote) = reopened(own, &q);
                    assert_eq!(back, own);
                    assert_eq!(quote.as_ref(), Some(&q), "own {own:?}");
                }
            }
        }
        // Nothing quoted: all of it is the user's
        assert_eq!(split_quote("<p>Hi</p><blockquote><p>q</p></blockquote>", "Hi", html_to_markdown).1, None);
    }

    /// Written here: exactly what was typed, whatever HTML makes of it
    #[test]
    fn a_draft_written_here_comes_back_as_it_was_typed() {
        let q = reply_quote(&msg(1, "p@x.com", &["me@home.com"], &[]), "Priya");
        let signature = Signature { html: "<p>Ann<br />x</p>", text: "Ann\nx" };
        for typed in ["5. five\n5. six\n\n\n\n* a\n\n  b", "__x__ \\*y\\* ![pic](u) if a<b and c>d", "> - q\nlazy", "", "   \n"] {
            for quote in [None, Some(&q)] {
                for signed in [false, true] {
                    let (mut html, mut text) = ((!typed.trim().is_empty()).then(|| markdown_to_html(typed)), markdown_to_text(typed));
                    if signed {
                        html = Some(html.unwrap_or_default() + signature.html);
                        text = format!("{}\n\n{}", text.trim_end(), signature.text).trim_start().to_string();
                    }
                    let Some(html) = with_quote_html(html, quote) else { continue };
                    let text = with_quote_text(&text, quote);
                    let back = taken_apart(&html.replace('\n', "\r\n"), &text.replace('\n', "\r\n"), Some(typed), signature);
                    let quote = quote.map(|q| q.text.clone());
                    assert_eq!((back.0.as_str(), back.1.map(|q| q.text)), (typed, quote), "signed {signed}");
                }
            }
        }
        // Changed elsewhere since: what's there now
        let (own, _) = taken_apart("<p>new</p>", "new", Some("old"), signature);
        assert_eq!(own, "new");
        let (own, _) = taken_apart("<p>old</p><p>and more</p>", "old", Some("old"), signature);
        assert_eq!(own, "old\n\nand more");
        assert_eq!(taken_apart("<p>a</p>", "a", None, Signature { html: "", text: "" }).0, "a");
    }

    #[test]
    fn a_draft_from_gmail_on_the_web_comes_apart_too() {
        let html = r#"<div dir="ltr">Yes, <b>Friday</b><br></div><br><div class="gmail_quote gmail_quote_container"><div dir="ltr" class="gmail_attr">On Wed, Nov 4, 2026 at 9:12 AM Priya &lt;<a href="mailto:p@x.com">p@x.com</a>&gt; wrote:<br></div><blockquote class="gmail_quote" style="margin:0"><div>When?</div></blockquote></div>"#;
        let text = "Yes, *Friday*\r\n\r\nOn Wed, Nov 4, 2026 at 9:12 AM Priya\r\n<p@x.com> wrote:\r\n\r\n> When?\r\n";
        let (own, quote) = split_quote(html, text, html_to_markdown);
        assert_eq!(own, "Yes, **Friday**");
        let quote = quote.unwrap();
        assert_eq!(quote.text, "On Wed, Nov 4, 2026 at 9:12 AM Priya\n<p@x.com> wrote:\n\n> When?");
        assert!(quote.html.starts_with(r#"<div class="gmail_quote gmail_quote_container">"#), "{}", quote.html);
        // Apple Mail marks its quotes its own way, and the text part may be missing
        let (own, quote) = split_quote(r#"<div>Ok</div><blockquote type="cite"><div>When?</div></blockquote>"#, "", html_to_markdown);
        assert_eq!((own.as_str(), quote.unwrap().text.trim()), ("Ok", "When?"));
    }
}
