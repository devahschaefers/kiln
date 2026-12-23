//! Plain-text message bodies as they're shown.
//!
//! The sender's line breaks stay: lists, addresses and signatures depend on
//! them. The exception is prose their mail program broke into lines of some
//! 70 characters ([`wrap_width`]), which is put back together so it fills
//! the window. When in doubt a break stays.
//!
//! `tests/plain_mail/` holds made-up messages with what should be shown.

/// The body to show: line ends made `\n` (Gmail hands many messages over
/// with `\r\n`), one blank line between paragraphs, wrapped prose rejoined.
/// Spaces at a line's end go; indentation stays.
pub fn body(text: &str) -> String {
    let raw: Vec<&str> = text.lines().collect();
    let lines: Vec<&str> = raw.iter().map(|l| l.trim_end()).collect();
    let signature = lines.iter().position(|l| *l == "--").unwrap_or(lines.len());
    let width = wrap_width(&lines[..signature]);
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for paragraph in lines.split(|l| l.is_empty()) {
        if !paragraph.is_empty() {
            if !out.is_empty() {
                out.push_str("\n\n");
            }
            push_paragraph(&mut out, paragraph, &raw[at..], width.filter(|_| at < signature));
        }
        at += paragraph.len() + 1;
    }
    out
}

/// The first paragraph on one line, for a folded message (reads no further:
/// this runs on every render)
pub fn first_paragraph(text: &str) -> String {
    let lines = text.lines().map(str::trim).skip_while(|l| l.is_empty()).take_while(|l| !l.is_empty());
    lines.collect::<Vec<_>>().join(" ")
}

/// Where mail programs wrap: at most 80 characters, seldom under 60
const WRAP_MAX: usize = 80;
const WRAP_MIN: usize = 60;

/// The width the sender's program wrapped lines at (its longest line), if
/// it wrapped them at all: one line that goes past [`WRAP_MAX`] and could
/// have been broken says it didn't. Quoted lines are someone else's.
fn wrap_width(lines: &[&str]) -> Option<usize> {
    let mut width = 0;
    for line in lines.iter().filter(|l| !l.starts_with('>')) {
        let n = line.chars().count();
        if n <= WRAP_MAX {
            width = width.max(n);
        } else if line.trim_start().rsplit_once(' ').is_some_and(|(before, _)| before.chars().count() > WRAP_MAX) {
            return None;
        }
    }
    (width >= WRAP_MIN).then_some(width)
}

/// Add a paragraph's lines, with a space for each break wrapping made. The
/// lengths alone could fit two full lines of a list, so a paragraph needs
/// at least one break that's surely a wrap: in the middle of a sentence, or
/// after a space (in `raw`), which is how `format=flowed` mail marks them.
fn push_paragraph(out: &mut String, lines: &[&str], raw: &[&str], width: Option<usize>) {
    let wraps: Vec<bool> = lines.windows(2).map(|w| width.is_some_and(|width| may_wrap(w[0], w[1], width))).collect();
    let prose = wraps.iter().zip(raw).zip(&lines[1..]).any(|((wrap, line), next)| *wrap && (line.ends_with(' ') || mid_sentence(next)));
    out.push_str(lines[0]);
    for (wrap, next) in wraps.iter().zip(&lines[1..]) {
        if *wrap && prose {
            out.push(' ');
            out.push_str(next.trim_start());
        } else {
            out.push('\n');
            out.push_str(next);
        }
    }
}

/// Whether wrapping at `width` would break here: `next`'s first word didn't
/// fit on `line`, and neither line's looks say the break is meant
fn may_wrap(line: &str, next: &str, width: usize) -> bool {
    let first = next.split_whitespace().next().unwrap_or("");
    let len = line.chars().count();
    len * 2 >= width
        && len + 1 + first.chars().count() > width
        && !line.ends_with(':')
        && !first.ends_with(':')
        && !line.starts_with('>')
        && !starts_item(next)
        && !columns(line)
        && !columns(next)
        // Under the line, or under a list item's text
        && (indent(next) == indent(line) || indent(next) == indent(line) + marker(line.trim_start()))
}

/// The line goes on with a sentence: its first word is a plain lowercase one
fn mid_sentence(line: &str) -> bool {
    let word = line.split_whitespace().next().unwrap_or("");
    let word = word.trim_end_matches(|c: char| c.is_ascii_punctuation());
    word.starts_with(char::is_lowercase) && word.chars().all(|c| c.is_alphabetic() || matches!(c, '\'' | '’' | '-'))
}

fn indent(line: &str) -> usize {
    line.chars().take_while(|c| c.is_whitespace()).count()
}

/// Text lined up in columns
fn columns(line: &str) -> bool {
    line.trim_start().contains("   ") || line.contains('\t')
}

/// A list item, a quote, a rule, a table row: starts its own line
fn starts_item(line: &str) -> bool {
    let line = line.trim_start();
    marker(line) > 0 || line.starts_with(['>', '|', '#', '=', '_', '~', '*', '•', '·', '▪', '◦', '●']) || line.starts_with("--")
}

/// How many characters a list marker (`- `, `* `, `3. `, `b) `) and the
/// space after it take, 0 without one
fn marker(line: &str) -> usize {
    let Some((first, _)) = line.split_once(' ') else { return 0 };
    let number = first.strip_suffix(['.', ')']).is_some_and(|n| {
        (1..=3).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit()) || n.len() == 1 && first.ends_with(')') && n.is_ascii()
    });
    let bullet = matches!(first, "-" | "*" | "+" | "•" | "–" | "·" | "▪" | "◦" | "●");
    if number || bullet { first.chars().count() + 1 } else { 0 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flint_core::google::gmail::parse_gmail_message;
    use flint_core::imap::parse::{parse_full, Envelope};
    use flint_core::db::BodyState;

    #[test]
    fn single_line_breaks_stay() {
        let text = "Projects, including:\n- One.\n- Two.\n\nBest,\nAlex Rivera\nNorthwind";
        assert_eq!(body(text), text);
    }

    #[test]
    fn crlf_mail_reads_the_same() {
        let text = "Hi,\r\n\r\nI'm away.\r\n\r\nBest,\r\nDana\r\n\r\n-- \r\n\r\nDana | CFO\r\nPhone: 555\r\n";
        assert_eq!(body(text), "Hi,\n\nI'm away.\n\nBest,\nDana\n\n--\n\nDana | CFO\nPhone: 555");
    }

    #[test]
    fn blank_lines_only_separate() {
        assert_eq!(body("\n\n  a\n    b  \n \t \n\n\u{a0}\nc\n\n"), "  a\n    b\n\nc");
        assert_eq!(body(" \r\n\r\n"), "");
        assert_eq!(body(""), "");
    }

    #[test]
    fn a_folded_message_gets_one_line() {
        assert_eq!(first_paragraph("\r\nHi Alex,\r\n  see below\r\n\r\nMore"), "Hi Alex, see below");
        assert_eq!(first_paragraph(""), "");
    }

    #[test]
    fn two_full_lines_that_could_be_a_list_stay_apart() {
        let text = "Thursday we have dinner at the Italian place downtown, at seven.\nFriday we take the early train to the coast and stay for two days.";
        assert_eq!(body(text), text);
    }

    #[test]
    fn a_message_with_unwrapped_lines_is_not_unwrapped() {
        let long = "a line the sender's program left alone, however long it got, and so nothing in this mail was wrapped";
        let text = format!("This line is close to seventy characters and ends mid sentence, so\nit could be a wrap.\n\n{long}");
        assert_eq!(body(&text), text);
    }

    /// Every message in `tests/plain_mail/` (made up) as its bytes arrive:
    /// parsed as an IMAP server and as Gmail hand it over, with either line
    /// end, then shown. `<name>.txt` is what should be shown, by hand.
    #[test]
    fn plain_mail_reads_as_sent() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/plain_mail");
        let read = |p: &std::path::Path| std::fs::read_to_string(p).unwrap().replace("\r\n", "\n");
        let mut wrong = Vec::new();
        let mut seen = 0;
        for eml in std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|x| x == "eml")) {
            seen += 1;
            let name = eml.file_stem().unwrap().to_string_lossy().into_owned();
            let raw = read(&eml);
            let want = read(&eml.with_extension("txt"));
            for (ends, raw) in [("\\n", raw.clone()), ("\\r\\n", raw.replace('\n', "\r\n"))] {
                let env = Envelope { key: "k".into(), thread_id: "t".into(), labels: vec![], internal_date: None };
                let imap = parse_full(raw.as_bytes(), &env);
                let (_, sent) = raw.split_once(if ends == "\\n" { "\n\n" } else { "\r\n\r\n" }).unwrap();
                let gmail = serde_json::json!({ "id": "g", "payload": {
                    "mimeType": "text/plain", "body": { "data": base64::Engine::encode(&base64::prelude::BASE64_URL_SAFE, sent) }
                }});
                let gmail = parse_gmail_message(&serde_json::from_value(gmail).unwrap(), BodyState::Full);
                for (from, m) in [("IMAP", imap), ("Gmail", gmail)] {
                    assert_eq!(m.body_html, None, "{name}: shown from its text");
                    let got = body(&m.body_text);
                    if got != want.trim_end() {
                        wrong.push(format!("{name} from {from} with {ends}:\n{got}\n---- should be ----\n{}", want.trim_end()));
                    }
                }
            }
        }
        assert!(seen >= 10, "only {seen} messages in {}", dir.display());
        assert!(wrong.is_empty(), "{} shown wrong\n\n{}", wrong.len(), wrong.join("\n\n========\n\n"));
    }
}
