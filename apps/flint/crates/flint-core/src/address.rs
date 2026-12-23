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

/// The index just past the `"` closing the quoted string that opens at `at`
fn quoted_end(s: &[char], at: usize) -> Option<usize> {
    let mut i = at + 1;
    while i < s.len() {
        match s[i] {
            '\\' => i += 1,
            '"' => return Some(i + 1),
            _ => {}
        }
        i += 1;
    }
    None
}

/// The index just past the `)` closing the comment (they nest) that opens at `at`
fn comment_end(s: &[char], at: usize) -> Option<usize> {
    let mut depth = 0;
    let mut i = at;
    while i < s.len() {
        match s[i] {
            '\\' => i += 1,
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i + 1);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// The index just past the `>` closing the address that opens at `at`; none
/// if another `<` opens first, so this one was only a character in a name
fn angle_end(s: &[char], at: usize) -> Option<usize> {
    let mut i = at + 1;
    while i < s.len() {
        match s[i] {
            '"' => {
                if let Some(end) = quoted_end(s, i) {
                    i = end;
                    continue;
                }
            }
            '(' => {
                if let Some(end) = comment_end(s, i) {
                    i = end;
                    continue;
                }
            }
            '>' => return Some(i + 1),
            '<' => return None,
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

/// One entry of the list, as far as it has been read
#[derive(Default)]
struct Entry {
    /// Its words with quotes and escapes taken off: the name
    name: String,
    /// The same as written, comments left out: a bare address is in here
    bare: String,
    comment: String,
    /// What was between the last `<` and `>`
    angle: Option<Vec<char>>,
}

impl Entry {
    fn push(&mut self, c: char) {
        self.reopen();
        self.name.push(c);
        self.bare.push(c);
    }

    /// Text after an `<address>`: what looked like the address was part of the name
    fn reopen(&mut self) {
        if let Some(a) = self.angle.take() {
            let a = format!("<{}>", a.into_iter().collect::<String>());
            self.name.push_str(&a);
            self.bare.push_str(&a);
        }
    }

    fn finish(self, out: &mut Vec<Mailbox>) {
        let comment = Some(collapsed(&self.comment)).filter(|c| !c.is_empty());
        let Some(angle) = self.angle else {
            return bare_addresses(&self.bare, comment, out);
        };
        let written = without_comments(&angle);
        // An obsolete route comes first: `<@relay,@other:user@host>`
        let address = match written.rsplit_once(':') {
            Some((route, address)) if route.starts_with('@') => address.to_string(),
            _ => written,
        };
        if address.contains('"') || !address.contains([',', ';']) {
            let name = Some(collapsed(&self.name)).filter(|n| !n.is_empty()).or(comment);
            out.extend(mailbox(name, &address));
        } else {
            bare_addresses(&address.replace([',', ';'], " "), None, out);
        }
    }
}

/// An address without its comments and the space around its parts
fn without_comments(s: &[char]) -> String {
    let mut out = String::new();
    let mut i = 0;
    while i < s.len() {
        let end = match s[i] {
            '"' => quoted_end(s, i),
            '(' => comment_end(s, i),
            _ => None,
        };
        match (s[i], end) {
            ('"', Some(end)) => {
                out.extend(&s[i..end]);
                i = end;
                continue;
            }
            (_, Some(end)) => {
                i = end;
                continue;
            }
            (c, None) if !c.is_whitespace() => out.push(c),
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
    let mut out = Vec::new();
    let mut entry = Entry::default();
    let mut i = 0;
    while i < s.len() {
        let c = s[i];
        let end = match c {
            '"' => quoted_end(&s, i),
            '(' => comment_end(&s, i),
            '<' => angle_end(&s, i),
            _ => None,
        };
        if let Some(end) = end {
            let inner = &s[i + 1..end - 1];
            match c {
                '"' => {
                    entry.reopen();
                    entry.name.push_str(&unescaped(inner));
                    entry.bare.extend(&s[i..end]);
                }
                '(' => {
                    // After an address it is an aside; before one, part of the name
                    let text = unescaped(inner);
                    if entry.angle.is_none() && !entry.name.contains('@') {
                        entry.name.push_str(&format!("({text})"));
                    }
                    entry.comment.push_str(&text);
                    entry.comment.push(' ');
                }
                _ => {
                    entry.reopen();
                    entry.angle = Some(inner.to_vec());
                }
            }
            i = end;
            continue;
        }
        match c {
            ',' | ';' => std::mem::take(&mut entry).finish(&mut out),
            // `Team:` opens a group (a `;` closes it), whose name is nobody's
            ':' if entry.angle.is_none() && !entry.bare.contains('@') && s[i..].contains(&';') => entry = Entry::default(),
            // An unclosed quote says nothing
            '"' => {}
            c if c.is_whitespace() && entry.angle.is_some() => {}
            c => entry.push(c),
        }
        i += 1;
    }
    entry.finish(&mut out);
    out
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

    #[test]
    fn a_line_stays_one() {
        assert_eq!(one_line("Trip\tto\u{a0}Lisbon"), "Trip\tto\u{a0}Lisbon");
        assert_eq!(one_line("Hi\r\nTo: x"), "Hi To: x");
        assert_eq!(one_line("a \r\n b\0\u{85}c\u{2028}d\u{7f}"), "a  b c d ");
    }
}
