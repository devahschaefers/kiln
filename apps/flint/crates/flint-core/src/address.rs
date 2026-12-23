//! Address lists as mail headers write them (RFC 5322 and what real mail
//! does instead), and text made safe to write in a header.

use crate::types::Mailbox;
use std::borrow::Cow;

/// Characters that end a line somewhere, or show as nothing
fn breaks_line(c: char) -> bool {
    (c.is_control() && c != '\t') || matches!(c, '\u{2028}' | '\u{2029}')
}

/// `s` as one line: each run of line breaks and other control characters is
/// one space (tabs stay). A header value decoded from someone's mail can hold
/// them (`=?utf-8?Q?a=0D=0ATo:_x?=`), and written into a header they would
/// start a new one.
pub fn one_line(s: &str) -> Cow<'_, str> {
    if !s.contains(breaks_line) {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len());
    let mut in_run = false;
    for c in s.chars() {
        let bad = breaks_line(c);
        if !bad {
            out.push(c);
        } else if !in_run && !out.ends_with([' ', '\t']) {
            out.push(' ');
        }
        in_run = bad;
    }
    Cow::Owned(out)
}

/// For each `"` and `(` of `s`, the index just past what closes it (comments
/// nest); 0 where nothing does. Found in one pass, so that a header full of
/// them takes no longer to read than any other.
fn closings(s: &[char]) -> Vec<usize> {
    let mut ends = vec![0; s.len()];
    let mut comments = Vec::new();
    let mut quote: Option<usize> = None;
    let mut i = 0;
    while i < s.len() {
        match s[i] {
            '\\' => i += 1,
            '"' => {
                if let Some(open) = quote.replace(i) {
                    ends[open] = i + 1;
                }
            }
            '(' => comments.push(i),
            ')' => {
                if let Some(open) = comments.pop() {
                    ends[open] = i + 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
    ends
}

/// A `\` before a character that would open or close something
fn escapes(s: &[char], at: usize) -> bool {
    s[at] == '\\' && matches!(s.get(at + 1), Some('"' | '(' | ')' | '\\'))
}

/// The index just past the `>` closing the address that opens at `at`; none
/// if another `<` opens first, so this one was only a character in a name
fn angle_end(s: &[char], ends: &[usize], at: usize) -> Option<usize> {
    let mut i = at + 1;
    while i < s.len() {
        match s[i] {
            '"' | '(' if ends[i] > 0 => {
                i = ends[i];
                continue;
            }
            '>' => return Some(i + 1),
            '<' => return None,
            _ if escapes(s, i) => i += 1,
            _ => {}
        }
        i += 1;
    }
    None
}

/// What a quoted string or comment says: without its delimiters and escapes
fn unescaped(inner: &[char]) -> String {
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.iter();
    while let Some(&c) = chars.next() {
        match c {
            '\\' => out.extend(chars.next()),
            c => out.push(c),
        }
    }
    out
}

fn collapsed(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// What was between a `<` and its `>`: as written, and as an address
struct Angle {
    written: String,
    address: String,
}

/// One entry of the list, as far as it has been read
#[derive(Default)]
struct Entry {
    /// Its words with quotes and escapes taken off: the name
    name: String,
    /// The same as written, comments left out: a bare address is in here
    bare: String,
    /// There is an `@` in it
    has_at: bool,
    comment: String,
    /// The last `<address>`, and the text after it
    angle: Option<Angle>,
    after: String,
}

impl Entry {
    /// More of its text: what it says, and as written
    fn text(&mut self, says: &str, written: &str) {
        if self.angle.is_some() {
            self.after.push_str(says);
            return;
        }
        self.has_at |= written.contains('@');
        self.name.push_str(says);
        self.bare.push_str(written);
    }

    fn push(&mut self, c: char) {
        let mut bytes = [0; 4];
        let c = c.encode_utf8(&mut bytes);
        self.text(c, c);
    }

    /// An `<address>`. One before it only looked like the address, and was part of the name.
    fn address(&mut self, angle: Angle) {
        if let Some(a) = self.angle.take() {
            let text = format!("<{}>{}", a.written, std::mem::take(&mut self.after));
            self.text(&text, &text);
        }
        self.angle = Some(angle);
    }

    fn finish(self, out: &mut Vec<Mailbox>) {
        let comment = Some(collapsed(&self.comment)).filter(|c| !c.is_empty());
        let Some(Angle { address, .. }) = self.angle else {
            return bare_addresses(&self.bare, comment, out);
        };
        // An obsolete route comes first: `<@relay,@other:user@host>`
        let address = match address.rsplit_once(':') {
            Some((route, address)) if route.starts_with('@') => address.to_string(),
            _ => address,
        };
        if address.contains('"') || !address.contains([',', ';']) {
            // `Ann <ann@x.com> Lee`: still only the one address
            let after = Some(self.after.as_str()).filter(|a| !a.contains('@')).unwrap_or_default();
            let name = Some(collapsed(&format!("{} {after}", self.name))).filter(|n| !n.is_empty()).or(comment);
            out.extend(mailbox(name, &address));
        } else {
            bare_addresses(&address.replace([',', ';'], " "), None, out);
        }
    }
}

/// `s[from..to]`, an address, without its comments and the space around its parts
fn without_comments(s: &[char], ends: &[usize], from: usize, to: usize) -> String {
    let mut out = String::new();
    let mut i = from;
    while i < to {
        match (s[i], ends[i]) {
            ('"', end) if end > 0 => {
                out.extend(&s[i..end]);
                i = end;
                continue;
            }
            ('(', end) if end > 0 => {
                i = end;
                continue;
            }
            (c, _) if !c.is_whitespace() => out.push(c),
            _ => {}
        }
        i += 1;
    }
    out
}

fn mailbox(name: Option<String>, address: &str) -> Option<Mailbox> {
    let address = address.strip_prefix("mailto:").unwrap_or(address);
    let (local, domain) = address.rsplit_once('@')?;
    (!local.is_empty() && !domain.is_empty()).then(|| Mailbox { name, address: address.to_lowercase() })
}

/// Addresses with no brackets around them: `a@x.com`, `Al a@x.com`,
/// `a@x.com b@y.com`, `a @ x.com`
fn bare_addresses(text: &str, comment: Option<String>, out: &mut Vec<Mailbox>) {
    if !text.contains('@') {
        return;
    }
    // A quoted local part may hold anything
    if let Some((local, domain)) = text.trim().rsplit_once('@').filter(|(l, _)| l.starts_with('"') && l.ends_with('"') && l.len() > 2) {
        return out.extend(mailbox(comment, &format!("{local}@{}", domain.trim())));
    }
    let mut joined = collapsed(text);
    while joined.contains(" @") || joined.contains("@ ") {
        joined = joined.replace(" @", "@").replace("@ ", "@");
    }
    let (addresses, words): (Vec<&str>, Vec<&str>) = joined.split(' ').partition(|w| w.contains('@'));
    let words = Some(words.join(" ")).filter(|w| !w.is_empty());
    let name = words.or(comment).filter(|_| addresses.len() == 1);
    out.extend(addresses.iter().filter_map(|a| mailbox(name.clone(), a.trim_matches(['<', '>', '"', '\'']))));
}

/// The mailboxes of a To, Cc, From… header, addresses lowercased. Reads
/// quoted names and their escapes, comments (a bare address's comment is its
/// name), groups (`Team: a@x, b@y;`), and lists separated by semicolons;
/// entries without an address are left out.
pub fn parse_address_list(input: Option<&str>) -> Vec<Mailbox> {
    let Some(input) = input.filter(|s| s.contains('@')) else { return Vec::new() };
    let s: Vec<char> = one_line(input).chars().collect();
    let ends = closings(&s);
    let last_semicolon = s.iter().rposition(|c| *c == ';').unwrap_or(0);
    let mut out = Vec::new();
    let mut entry = Entry::default();
    let mut i = 0;
    while i < s.len() {
        let c = s[i];
        match (c, ends[i]) {
            ('"', end) if end > 0 => {
                entry.text(&unescaped(&s[i + 1..end - 1]), &s[i..end].iter().collect::<String>());
                i = end;
                continue;
            }
            ('(', end) if end > 0 => {
                // After an address it is an aside; before one, part of the name
                let text = unescaped(&s[i + 1..end - 1]);
                if entry.angle.is_none() && !entry.has_at {
                    entry.name.push_str(&format!("({text})"));
                }
                entry.comment.push_str(&text);
                entry.comment.push(' ');
                i = end;
                continue;
            }
            ('<', _) => {
                if let Some(end) = angle_end(&s, &ends, i) {
                    entry.address(Angle { written: s[i + 1..end - 1].iter().collect(), address: without_comments(&s, &ends, i + 1, end - 1) });
                    i = end;
                    continue;
                }
                entry.push(c);
            }
            (',' | ';', _) => std::mem::take(&mut entry).finish(&mut out),
            // `Team:` opens a group (a `;` closes it), whose name is nobody's
            (':', _) if entry.angle.is_none() && !entry.has_at && last_semicolon > i => entry = Entry::default(),
            // An unclosed quote says nothing
            ('"', _) => {}
            _ if escapes(&s, i) => {
                i += 1;
                entry.push(s[i]);
            }
            _ => entry.push(c),
        }
        i += 1;
    }
    entry.finish(&mut out);
    out
}

/// An address that every reader of a header takes for exactly that one: no
/// character in it means anything else there, unless its local part is quoted,
/// and nothing (`=?`) that could start an encoded word, which some decode
pub fn is_plain_address(address: &str) -> bool {
    if address.contains("=?") {
        return false;
    }
    let word = |s: &str, also: &str| !s.is_empty() && s.chars().all(|c| c.is_alphanumeric() || also.contains(c) || (!c.is_ascii() && !c.is_whitespace() && !c.is_control() && !breaks_line(c)));
    let Some((local, domain)) = address.rsplit_once('@') else { return false };
    let quoted = || {
        let inner: Vec<char> = local.strip_prefix('"')?.strip_suffix('"')?.chars().collect();
        let mut escaped = false;
        for c in &inner {
            escaped = match c {
                _ if breaks_line(*c) => return None,
                _ if escaped => false,
                '"' => return None,
                c => *c == '\\',
            };
        }
        (!inner.is_empty() && !escaped).then_some(())
    };
    let literal = domain.strip_prefix('[').and_then(|d| d.strip_suffix(']'));
    (word(local, ".!#$%&'*+-/=?^_`{|}~") || quoted().is_some()) && literal.map_or_else(|| word(domain, ".-_"), |d| word(d, ".:-"))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn read(s: &str) -> Vec<(String, String)> {
        parse_address_list(Some(s)).into_iter().map(|m| (m.name.unwrap_or_default(), m.address)).collect()
    }

    fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter().map(|(n, a)| (n.to_string(), a.to_string())).collect()
    }

    /// (header value, the mailboxes in it)
    pub(crate) const LISTS: &[(&str, &[(&str, &str)])] = &[
        (r#""Doe, Jane" <Jane@X.com>, bob@y.com, <c@z.com>, Name Only, Al <al@q.io> "#, &[
            ("Doe, Jane", "jane@x.com"),
            ("", "bob@y.com"),
            ("", "c@z.com"),
            ("Al", "al@q.io"),
        ]),
        // Escapes in quoted names, a comma after one included
        (r#""Jane \"JD\" Doe, Esq." <jane@x.com>, bob@y.com"#, &[(r#"Jane "JD" Doe, Esq."#, "jane@x.com"), ("", "bob@y.com")]),
        (r#""back\\slash" <b@x.com>, c@x.com"#, &[(r"back\slash", "b@x.com"), ("", "c@x.com")]),
        // Groups
        ("Team: Ann <ann@x.com>, bob@x.com;, cy@x.com", &[("Ann", "ann@x.com"), ("", "bob@x.com"), ("", "cy@x.com")]),
        ("undisclosed-recipients:;", &[]),
        ("Empty:; , A: a@x.com; B: b@x.com;", &[("", "a@x.com"), ("", "b@x.com")]),
        // Comments
        ("jane@x.com (Jane Doe), bob@y.com (Bob, (the) builder)", &[("Jane Doe", "jane@x.com"), ("Bob, (the) builder", "bob@y.com")]),
        ("Pete (Sales, EMEA) <pete(his account)@silly.test(his host)>", &[("Pete (Sales, EMEA)", "pete@silly.test")]),
        ("Pete <pete@silly.test> (away, back Monday), al@x.com", &[("Pete", "pete@silly.test"), ("", "al@x.com")]),
        // Semicolons between addresses, as Outlook writes them
        ("a@x.com; Bea <b@x.com>; c@x.com", &[("", "a@x.com"), ("Bea", "b@x.com"), ("", "c@x.com")]),
        // Not quite right, and still clear
        ("Jane jane@x.com, a @ x.com", &[("Jane", "jane@x.com"), ("", "a@x.com")]),
        ("Bob <bob@x.com, Al <al@y.com>", &[("Bob", "bob@x.com"), ("Al", "al@y.com")]),
        ("I <3 mail <a@x.com>", &[("I <3 mail", "a@x.com")]),
        ("x@old.com <x@old.com> <x@new.com>", &[("x@old.com <x@old.com>", "x@new.com")]),
        (r#""Unclosed <u@x.com>, v@x.com"#, &[("Unclosed", "u@x.com"), ("", "v@x.com")]),
        ("<@relay.com,@b.com:user@x.com>", &[("", "user@x.com")]),
        ("mailto:a@x.com", &[("", "a@x.com")]),
        ("Jobs: Lisbon <a@x.com>, b@x.com", &[("Jobs: Lisbon", "a@x.com"), ("", "b@x.com")]),
        // Text after the address isn't in it
        ("Ann <a@x.com> Lee, b@x.com", &[("Ann Lee", "a@x.com"), ("", "b@x.com")]),
        (r#"Ann <a@x.com> "of x" (away)"#, &[("Ann of x", "a@x.com")]),
        ("Ann <a@x.com> evil@x.com", &[("Ann", "a@x.com")]),
        (r#"\"Ann\" <a@x.com>, b@x.com"#, &[(r#""Ann""#, "a@x.com"), ("", "b@x.com")]),
        (r#""odd, local"@x.com, <"a b"@y.com>"#, &[("", r#""odd, local"@x.com"#), ("", r#""a b"@y.com"#)]),
        ("Al\r\n\t<al@x.com>,\r\n bea@x.com", &[("Al", "al@x.com"), ("", "bea@x.com")]),
        ("Al\r\nBcc: e@evil.com\r\n <al@x.com>", &[("Al Bcc: e@evil.com", "al@x.com")]),
        ("<nobody>, @, <@>, , ;", &[]),
        ("", &[]),
    ];

    #[test]
    fn reads_the_lists_mail_has() {
        for (header, want) in LISTS {
            assert_eq!(read(header), pairs(want), "{header:?}");
        }
        assert_eq!(parse_address_list(None), vec![]);
    }

    /// Whatever the header says, reading it ends, and gives addresses that fit on a line
    #[test]
    fn broken_lists_are_read_without_harm() {
        let bits = ["\"", "\\", "(", ")", "<", ">", ",", ";", ":", "@", "a", " ", "\r\n", "é", "x@y.z"];
        let mut n = 7u64;
        for _ in 0..20_000 {
            let mut s = String::new();
            for _ in 0..12 {
                n = n.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                s.push_str(bits[(n >> 33) as usize % bits.len()]);
            }
            for m in parse_address_list(Some(&s)) {
                let all = format!("{}{}", m.name.clone().unwrap_or_default(), m.address);
                assert!(m.address.contains('@') && !all.contains(breaks_line), "{s:?} -> {m:?}");
            }
        }
    }

    /// One hostile header can't hold up a sync
    #[test]
    fn long_headers_take_no_time() {
        let start = std::time::Instant::now();
        for bit in ["(", "\"", "<", "<(", "(<", "\\\"", "a:", "(a)", "<a@x>", "@ ", ",", "a@x.com, ", "\"(\" ", "<\"", "=?utf-8?Q?a?= "] {
            let list = format!("{}a@x.com;", bit.repeat(200_000 / bit.len()));
            parse_address_list(Some(&list));
        }
        // Quadratic, one of these alone takes many seconds
        assert!(start.elapsed().as_secs() < 10, "{:?}", start.elapsed());
        let people = "Ann <ann@x.com>, ".repeat(5000);
        assert_eq!(parse_address_list(Some(&people)).len(), 5000, "no one on a long list is left out");
    }

    #[test]
    fn plain_addresses() {
        for good in ["ann@x.com", "a.b+c@x-y.co.uk", "o'neil@x.com", r#""a b,<c>"@x.com"#, r#""a\"b"@x.com"#, "a@[127.0.0.1]", "zoë@exämple.com", "a..b@docomo.ne.jp"] {
            assert!(is_plain_address(good), "{good}");
        }
        for bad in ["", "a", "@x.com", "a@", "a b@x.com", "a@x.com,b@y.com", "a,b@x.com", "a@x.com b@y.com", "a@b@x.com", "a(c)@x.com", r#""a"b"@x.com"#, r#""a\"@x.com"#, "a@x.com;", "a:b@x.com", "a@x\u{a0}.com", "a@x.com\r\n", "a>bob@x.com", "<a@x.com>", "a@x.com>",
            "=?utf-8?Q?a=2C_b?=victim@ok.com", r#""=?utf-8?Q?a?="@x.com"#, "a=?b@x.com", "a@=?x.com"] {
            assert!(!is_plain_address(bad), "{bad}");
        }
    }

    #[test]
    fn a_line_stays_one() {
        assert_eq!(one_line("Trip\tto\u{a0}Lisbon"), "Trip\tto\u{a0}Lisbon");
        assert_eq!(one_line("Hi\r\nTo: x"), "Hi To: x");
        assert_eq!(one_line("a \r\n b\0\u{85}c\u{2028}d\u{7f}"), "a  b c d ");
    }
}
