//! Plain-text message bodies as they're shown.

/// The body's paragraphs (blank lines separate them), each with the line
/// breaks its sender put in: lists, addresses and signatures depend on them.
/// Line ends may be `\r\n`, as Gmail stores many messages. Spaces at a
/// line's end are dropped, those at its start (indentation) stay.
pub fn paragraphs(text: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    for line in text.lines().map(str::trim_end) {
        match out.last_mut() {
            Some(p) if !line.is_empty() => {
                if !p.is_empty() {
                    p.push('\n');
                }
                p.push_str(line);
            }
            Some(p) if !p.is_empty() => out.push(String::new()),
            _ => {}
        }
    }
    out.retain(|p| !p.is_empty());
    out
}

/// The first paragraph on one line, for a folded message (reads no further:
/// this runs on every render)
pub fn first_paragraph(text: &str) -> String {
    let lines = text.lines().map(str::trim).skip_while(|l| l.is_empty()).take_while(|l| !l.is_empty());
    lines.collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_line_breaks_stay() {
        let text = "Projects, including:\n- One.\n- Two.\n\nBest,\nAlex Rivera\nNorthwind";
        assert_eq!(paragraphs(text), ["Projects, including:\n- One.\n- Two.", "Best,\nAlex Rivera\nNorthwind"]);
    }

    #[test]
    fn crlf_mail_reads_the_same() {
        let text = "Hi,\r\n\r\nI'm away.\r\n\r\nBest,\r\nDana\r\n\r\n-- \r\n\r\nDana | CFO\r\nPhone: 555\r\n";
        assert_eq!(paragraphs(text), ["Hi,", "I'm away.", "Best,\nDana", "--", "Dana | CFO\nPhone: 555"]);
    }

    #[test]
    fn blank_lines_only_separate() {
        assert_eq!(paragraphs("\n\n  a\n    b  \n \t \n\n\u{a0}\nc\n\n"), ["  a\n    b", "c"]);
        assert!(paragraphs(" \r\n\r\n").is_empty());
        assert!(paragraphs("").is_empty());
    }

    #[test]
    fn a_folded_message_gets_one_line() {
        assert_eq!(first_paragraph("\r\nHi Alex,\r\n  see below\r\n\r\nMore"), "Hi Alex, see below");
        assert_eq!(first_paragraph(""), "");
    }
}
