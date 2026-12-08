//! Which links leave Folio, and as what (VERIFY-M2 L-4). A PDF's URI is untrusted text: only
//! web and mail links open, parsed and written back out (so what the browser or mail client
//! gets is normalised and percent-encoded), never with control characters, never with a user
//! name or password in front of the host (`https://bank.com@evil.example`), and a mail link
//! keeps only its addresses, subject and body (no `attach=`).

use url::Url;

/// Longer than any real link; past it, refused
const MAX_LEN: usize = 8192;
/// What a mailto link may carry besides its addresses
const MAIL_FIELDS: &[&str] = &["to", "cc", "bcc", "subject", "body"];

/// The link to hand to the OS, or why it isn't opened
pub fn check(raw: &str) -> Result<String, &'static str> {
    let s = raw.trim_matches(|c: char| c.is_ascii_whitespace());
    if s.len() > MAX_LEN {
        return Err("too long");
    }
    // Bidi controls too: they can make the address shown read differently from the real one
    if s.chars().any(|c| c.is_control() || bidi(c)) {
        return Err("control characters");
    }
    let url = Url::parse(s).map_err(|_| "not a link")?;
    match url.scheme() {
        "http" | "https" => {
            if url.host_str().is_none_or(str::is_empty) {
                return Err("no host");
            }
            if !url.username().is_empty() || url.password().is_some() {
                return Err("a name before the host");
            }
            Ok(url.to_string())
        }
        "mailto" => mailto(&url),
        _ => Err("only web and mail links open"),
    }
}

/// A mail link written out again as RFC 6068 has it: addresses, then only to, cc, bcc, subject
/// and body, each percent-encoded (a space is %20: mail clients show a `+` as it is). A header
/// that decodes to a line break or other control character is refused (it could add headers);
/// a body may have line breaks.
fn mailto(url: &Url) -> Result<String, &'static str> {
    let bad = |s: &str, body: bool| s.chars().any(|c| (c.is_control() && !(body && (c == '\n' || c == '\r'))) || bidi(c));
    let to = decode(url.path());
    if bad(&to, false) {
        return Err("control characters");
    }
    let mut out = format!("mailto:{}", encode(&to, b"@,+"));
    let mut first = true;
    for (k, v) in url.query().map(split_query).unwrap_or_default() {
        let k = k.to_ascii_lowercase();
        if !MAIL_FIELDS.contains(&k.as_str()) {
            continue;
        }
        if bad(&v, k == "body") {
            return Err("control characters");
        }
        out.push(if first { '?' } else { '&' });
        first = false;
        out.push_str(&k);
        out.push('=');
        out.push_str(&encode(&v, if matches!(k.as_str(), "to" | "cc" | "bcc") { b"@,+" } else { b"" }));
    }
    Ok(out)
}

fn bidi(c: char) -> bool {
    matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// A query's fields, decoded (`+` stays a plus, as RFC 6068 has it)
fn split_query(q: &str) -> Vec<(String, String)> {
    q.split('&')
        .filter(|f| !f.is_empty())
        .map(|f| {
            let (k, v) = f.split_once('=').unwrap_or((f, ""));
            (decode(k), decode(v))
        })
        .collect()
}

/// Percent-decoding (invalid escapes are kept as they are; bytes that aren't UTF-8 become U+FFFD)
fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
        if b[i] == b'%' && i + 2 < b.len() {
            if let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2])) {
                out.push(h * 16 + l);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Percent-encoding of everything but letters, digits, `-._~` and `keep`
fn encode(s: &str, keep: &[u8]) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) || keep.contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::check;

    #[test]
    fn web_links_open_normalised() {
        assert_eq!(check("https://example.com/a b`c").unwrap(), "https://example.com/a%20b%60c");
        assert_eq!(check("  HTTP://Example.COM/x  ").unwrap(), "http://example.com/x");
        assert_eq!(check("https://example.com/?q=1#top").unwrap(), "https://example.com/?q=1#top");
    }

    #[test]
    fn other_schemes_and_odd_text_are_refused() {
        for bad in [
            "javascript:alert(1)",
            "file:///etc/passwd",
            "-oProxyCommand=x",
            "ftp://example.com",
            "https://example.com/\nX-Evil: 1",
            "https://exa\u{7}mple.com",
            "https://example.com/\u{202e}",
            "https://bank.com@evil.example/",
            "https://",
            "",
        ] {
            assert!(check(bad).is_err(), "{bad:?} was let through: {:?}", check(bad));
        }
        assert!(check(&format!("https://example.com/{}", "a".repeat(9000))).is_err());
    }

    #[test]
    fn mail_links_keep_only_addresses_subject_and_body() {
        assert_eq!(check("mailto:a@example.com").unwrap(), "mailto:a@example.com");
        let out = check("mailto:?attach=/etc/passwd&subject=Hi%20there&Attachment=x&body=b").unwrap();
        assert!(!out.to_ascii_lowercase().contains("attach"), "{out}");
        assert_eq!(out, "mailto:?subject=Hi%20there&body=b", "a space is %20, not +");
        assert_eq!(check("mailto:a@example.com?subject=1+1%3D2").unwrap(), "mailto:a@example.com?subject=1%2B1%3D2");
        // A body may have line breaks
        assert_eq!(check("mailto:a@example.com?body=one%0D%0Atwo").unwrap(), "mailto:a@example.com?body=one%0D%0Atwo");
    }

    #[test]
    fn encoded_line_breaks_in_addresses_and_headers_are_refused() {
        for bad in [
            "mailto:a@example.com%0Abcc:evil@x.com",
            "mailto:a@example.com%0D%0ABcc:%20evil@x.com",
            "mailto:a@example.com?subject=hi%0ABcc:%20evil@x.com",
            "mailto:a@example.com?cc=b@x.com%0D",
            "mailto:a@example.com?subject=%E2%80%AEevil",
        ] {
            assert!(check(bad).is_err(), "{bad:?} was let through: {:?}", check(bad));
        }
    }
}
