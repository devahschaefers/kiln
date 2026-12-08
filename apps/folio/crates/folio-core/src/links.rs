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
    let bidi = |c: char| matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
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
        "mailto" => {
            let mut out = Url::parse("mailto:").expect("a mailto link");
            out.set_path(url.path());
            let kept: Vec<(String, String)> = url
                .query_pairs()
                .filter(|(k, _)| MAIL_FIELDS.iter().any(|f| k.eq_ignore_ascii_case(f)))
                .map(|(k, v)| (k.to_ascii_lowercase(), v.into_owned()))
                .collect();
            if !kept.is_empty() {
                out.query_pairs_mut().extend_pairs(kept);
            }
            Ok(out.to_string())
        }
        _ => Err("only web and mail links open"),
    }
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
        assert!(out.contains("subject=Hi+there") && out.contains("body=b"), "{out}");
    }
}
