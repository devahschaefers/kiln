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

/// How sure it is that wrapping made a line break
#[derive(Clone, Copy, PartialEq)]
enum Break {
    /// The sender's own: it stays
    Meant,
    /// The lengths fit wrapping, but two full lines of a list would too
    Maybe,
    /// The line stops in the middle of a sentence, or ends in the one space
    /// `format=flowed` mail marks its wraps with
    Wrap,
}

/// Add a paragraph's lines (`raw`: as sent), with a space for each break
/// wrapping made. A [`Break::Maybe`] counts as one only between breaks that
/// are, so a list right after wrapped prose stays a list.
fn push_paragraph(out: &mut String, lines: &[&str], raw: &[&str], width: Option<usize>) {
    let mut breaks = Vec::with_capacity(lines.len());
    // The first line since a break that's surely meant
    let mut opener = lines[0];
    for (pair, raw) in lines.windows(2).zip(raw) {
        let kind = width.map_or(Break::Meant, |width| judge(opener, pair[0], raw, pair[1], width));
        if kind == Break::Meant {
            opener = pair[1];
        }
        breaks.push(kind);
    }
    out.push_str(lines[0]);
    let mut item = marker(lines[0]) > 0;
    for (i, next) in lines[1..].iter().enumerate() {
        let line = lines[i];
        let before = i.checked_sub(1).map(|i| breaks[i]);
        let after = breaks.get(i + 1).copied();
        let ends_sentence = line.ends_with(['.', '!', '?']);
        let join = match breaks[i] {
            Break::Meant => false,
            Break::Wrap => true,
            // A list item's next line has no marker of its own
            Break::Maybe if item => !ends_sentence,
            Break::Maybe => match (before, after) {
                (None, None) => false,
                (_, None) => before == Some(Break::Wrap) && !ends_sentence,
                (None, _) => after == Some(Break::Wrap),
                _ => before == Some(Break::Wrap) && after == Some(Break::Wrap),
            },
        };
        if join {
            // "well-" and "known" were one word
            if !line.ends_with('-') || line.ends_with(" -") {
                out.push(' ');
            }
            out.push_str(next.trim_start());
        } else {
            out.push('\n');
            out.push_str(next);
            item = marker(next) > 0;
        }
    }
}

fn judge(opener: &str, line: &str, raw: &str, next: &str, width: usize) -> Break {
    if !may_wrap(line, next, width) || !prose(line) || !prose(next) {
        return Break::Meant;
    }
    match raw.len() - line.len() {
        1 if raw.ends_with(' ') => return Break::Wrap,
        // Markdown's hard line break
        n if n > 1 && raw.ends_with("  ") => return Break::Meant,
        _ => {}
    }
    // Lines that all start lowercase are a list, a poem or commands, unless
    // there are sentences in them (German goes on so after "Guten Tag,")
    let sentences = [opener, line].iter().any(|l| {
        l.match_indices(['.', '!', '?']).any(|(i, _)| l[i + 1..].strip_prefix(' ').is_some_and(|l| l.starts_with(char::is_uppercase)))
    });
    let capitals = sentences || marker(opener) > 0 || !opener.trim_start_matches(OPENING).starts_with(char::is_lowercase);
    if !mid_sentence(next) {
        Break::Maybe
    } else if capitals {
        Break::Wrap
    } else {
        Break::Meant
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
        // Rows of a table with commas
        && (commas(line) < 3 || commas(line) != commas(next))
        // Under the line, or under a list item's text
        && (indent(next) == indent(line) || indent(next) == indent(line) + marker(line))
}

/// Written for people: hardly anything but words and numbers, and nothing
/// only code and commands have
fn prose(line: &str) -> bool {
    if line.ends_with([';', '{', '}', '\\']) {
        return false;
    }
    let (mut all, mut odd, mut capitals) = (0, 0, 0);
    for word in line.split_whitespace().skip(usize::from(marker(line) > 0)) {
        let code = word.contains(['_', '=', '{', '}', '`', '\\']) || word.contains("()") || word.contains("::")
            || word.contains("&&") || word.contains("||") || word.starts_with("--") && word.len() > 2;
        // An underscore or `=` is common in links
        if code && !is_link(word) {
            return false;
        }
        let bare = word.trim_matches(|c: char| !c.is_alphanumeric());
        let plain = !bare.is_empty() && bare.chars().all(|c| c.is_alphanumeric() || matches!(c, '\'' | '’' | '-' | '.' | ',' | ':' | '/' | '@' | '–' | '—'));
        all += 1;
        odd += usize::from(!plain && !is_link(word));
        capitals += usize::from(bare.starts_with(char::is_uppercase));
    }
    // Names, titles and addresses, as in a signature
    if all >= 4 && capitals * 5 > all * 3 {
        return false;
    }
    // One is no evidence: a dash, an `&`
    odd <= 1 || odd * 5 <= all
}

fn is_link(word: &str) -> bool {
    word.contains("://") || word.trim_start_matches(OPENING).starts_with("www.")
}

/// What can stand before a sentence's first letter
const OPENING: [char; 7] = ['"', '\'', '“', '‘', '(', '[', '<'];

/// The line goes on with a sentence: its first word is a plain lowercase one
fn mid_sentence(line: &str) -> bool {
    let word = line.split_whitespace().next().unwrap_or("").trim_start_matches(OPENING);
    let word = word.trim_end_matches(|c: char| !c.is_alphanumeric());
    word.starts_with(char::is_lowercase) && word.chars().all(|c| c.is_alphabetic() || matches!(c, '\'' | '’' | '-'))
}

fn commas(line: &str) -> usize {
    line.matches([',', ';']).count()
}

fn indent(line: &str) -> usize {
    line.chars().take_while(|c| c.is_whitespace()).count()
}

/// Text lined up in columns
fn columns(line: &str) -> bool {
    line.trim_start().contains("   ") || line.contains('\t')
}

/// A list item, a quote, a rule, a table row, a link: starts its own line
fn starts_item(line: &str) -> bool {
    let first = line.split_whitespace().next().unwrap_or("");
    marker(line) > 0
        || first.starts_with(['>', '|', '#', '=', '_', '~', '*', '•', '·', '▪', '◦', '●'])
        || first.starts_with("--")
        || is_link(first)
}

/// How many characters a list marker (`- `, `* `, `3. `, `b) `, `(1) `) and
/// the space after it take, 0 without one
fn marker(line: &str) -> usize {
    let Some((first, _)) = line.trim_start().split_once(' ') else { return 0 };
    let label = first.strip_suffix(['.', ')']).map(|n| n.strip_prefix('(').unwrap_or(n));
    let label = label.is_some_and(|n| {
        (1..=3).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit()) || n.len() == 1 && n.bytes().all(|b| b.is_ascii_alphabetic())
    });
    let bullet = matches!(first, "-" | "*" | "+" | "•" | "–" | "·" | "▪" | "◦" | "●");
    if label || bullet { first.chars().count() + 1 } else { 0 }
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

    #[test]
    fn a_word_wrapped_at_its_hyphen_is_whole_again() {
        let text = "We bought the parts from Northwind, who are a small but well-\nknown shop.";
        assert_eq!(body(text), text.replace('\n', ""));
    }

    #[test]
    fn hard_line_breaks_and_sign_offs_stay() {
        for text in [
            "The first of these lines is as long as the mail program allows  \nand the second one follows it.",
            "We could not have opened the workshop on time without the two\nof you there, so thank you again for every bit of all your help.\nBest regards,\nDana",
        ] {
            let got = body(text);
            assert_eq!(got.lines().last(), text.lines().last());
            assert!(got.lines().any(|l| l == "Best regards," || l.starts_with("and the second")), "{got}");
        }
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
