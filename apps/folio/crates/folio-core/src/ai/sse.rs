//! Server-sent events (the WHATWG `text/event-stream` format), parsed as bytes arrive: lines
//! end in LF, CR or CRLF (a CR at the end of one chunk may meet its LF in the next), `data`
//! lines join with LF, a blank line ends an event, `:` lines are comments, and an event cut off
//! by the end of the stream is dropped.

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Event {
    /// The `event:` field, or "message" when there was none
    pub event: String,
    pub data: String,
}

#[derive(Default)]
pub struct Parser {
    buf: Vec<u8>,
    event: String,
    data: Vec<String>,
    started: bool,
}

/// A line longer than this without an end is garbage, not an event: it is dropped
const MAX_LINE: usize = 16 << 20;

impl Parser {
    pub fn new() -> Parser {
        Parser::default()
    }

    /// Feed bytes; the events they complete
    pub fn push(&mut self, bytes: &[u8]) -> Vec<Event> {
        self.buf.extend_from_slice(bytes);
        let mut out = Vec::new();
        let mut from = 0;
        while let Some(i) = self.buf[from..].iter().position(|&b| b == b'\n' || b == b'\r').map(|i| i + from) {
            if self.buf[i] == b'\r' && i + 1 == self.buf.len() {
                break; // its LF may be in the next chunk
            }
            let line = String::from_utf8_lossy(&self.buf[from..i]).into_owned();
            from = i + if self.buf[i] == b'\r' && self.buf.get(i + 1) == Some(&b'\n') { 2 } else { 1 };
            self.line(&line, &mut out);
        }
        self.buf.drain(..from);
        if self.buf.len() > MAX_LINE {
            self.buf.clear();
        }
        out
    }

    fn line(&mut self, line: &str, out: &mut Vec<Event>) {
        let line = if !self.started {
            self.started = true;
            line.strip_prefix('\u{feff}').unwrap_or(line)
        } else {
            line
        };
        if line.is_empty() {
            if !self.data.is_empty() {
                let event = if self.event.is_empty() { "message".to_string() } else { std::mem::take(&mut self.event) };
                out.push(Event { event, data: self.data.join("\n") });
            }
            self.event.clear();
            self.data.clear();
            return;
        }
        if line.starts_with(':') {
            return;
        }
        let (field, value) = match line.find(':') {
            Some(c) => (&line[..c], line[c + 1..].strip_prefix(' ').unwrap_or(&line[c + 1..])),
            None => (line, ""),
        };
        match field {
            "event" => self.event = value.to_string(),
            "data" => self.data.push(value.to_string()),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(chunks: &[&[u8]]) -> Vec<Event> {
        let mut p = Parser::new();
        chunks.iter().flat_map(|c| p.push(c)).collect()
    }

    fn ev(event: &str, data: &str) -> Event {
        Event { event: event.into(), data: data.into() }
    }

    #[test]
    fn events_end_at_a_blank_line_and_name_themselves() {
        let e = all(&[b"event: response.output_text.delta\ndata: {\"delta\":\"Hi\"}\n\ndata: plain\n\n"]);
        assert_eq!(e, vec![ev("response.output_text.delta", "{\"delta\":\"Hi\"}"), ev("message", "plain")]);
    }

    #[test]
    fn any_line_ending_and_chunks_split_anywhere() {
        let whole = b"event: a\r\ndata: one\r\ndata: two\r\n\r\nevent: b\rdata: x\r\r: comment\ndata:y\n\n";
        let want = vec![ev("a", "one\ntwo"), ev("b", "x"), ev("message", "y")];
        assert_eq!(all(&[whole]), want);
        // Byte by byte, including a CR at a chunk's end with its LF in the next
        let bytes: Vec<&[u8]> = whole.chunks(1).collect();
        assert_eq!(all(&bytes), want);
        for cut in 1..whole.len() {
            assert_eq!(all(&[&whole[..cut], &whole[cut..]]), want, "cut at {cut}");
        }
    }

    #[test]
    fn utf8_split_across_chunks_is_whole() {
        let s = "data: χ² — é\n\n".as_bytes();
        for cut in 1..s.len() {
            assert_eq!(all(&[&s[..cut], &s[cut..]]), vec![ev("message", "χ² — é")], "cut at {cut}");
        }
    }

    #[test]
    fn comments_unknown_fields_and_an_unfinished_event_are_ignored() {
        assert_eq!(all(&[b": keep-alive\n\nid: 3\nretry: 10\n\nevent: x\ndata: cut off"]), vec![]);
        // A field with no colon is a field with an empty value
        assert_eq!(all(&[b"data\n\n"]), vec![ev("message", "")]);
        // Only one space after the colon is dropped
        assert_eq!(all(&[b"data:  two\n\n"]), vec![ev("message", " two")]);
        // A byte-order mark at the very start
        assert_eq!(all(&["\u{feff}data: a\n\n".as_bytes()]), vec![ev("message", "a")]);
    }
}
