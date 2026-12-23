//! Search as a person types it: plain words and quoted phrases, `from:`,
//! `is:unread`, `before:2026/10/01` and the rest, each of which a leading `-`
//! turns round. One parse ([`SearchQuery`]) feeds all three places that
//! answer it, so an operator means the same thing in each:
//!
//! - [`sql`]: the local store, at once and offline
//! - [`gmail`]: Gmail's own `q` syntax
//! - [`imap`]: an IMAP `SEARCH` program
//!
//! The servers only *find* mail. Everything the store can check for itself
//! (who, when, which folder, read or not) it checks again on what they
//! return, so their translations may be looser than the query, never tighter
//! where that can be helped.
//!
//! There is no OR and there are no brackets: every part has to hold. Anything
//! that isn't a whole, known operator is text to look for, so nothing a
//! person can type is an error.

pub mod fold;
pub mod gmail;
pub mod imap;
pub mod sql;

use crate::types::Folder;
use chrono::{DateTime, Datelike, Days, Months, NaiveDate, TimeZone};

/// Parts past this many are left out: a pasted essay is not a search
const MAX_PARTS: usize = 100;

/// Words as typed, less any quotes around them and `*` after them
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Words {
    pub text: String,
    /// `inv*`: the last word is only the start of one
    pub prefix: bool,
    pub quoted: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Folder(Folder),
    /// `in:anywhere`: every folder is searched already
    Anywhere,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Test {
    /// In the subject, the text, or the names and addresses on the message
    Text(Words),
    From(Words),
    To(Words),
    Cc(Words),
    /// Only on mail the user sent: nobody else is told
    Bcc(Words),
    Subject(Words),
    /// An attached file's name
    Filename(Words),
    HasAttachment,
    Seen(bool),
    Starred,
    In(Place),
    /// Earlier than this moment (ms, UTC)
    Before(i64),
    /// At or later than it
    Since(i64),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    pub negated: bool,
    pub test: Test,
}

/// A parsed search: every part must hold
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SearchQuery {
    pub parts: Vec<Part>,
}

impl SearchQuery {
    /// Parse what was typed, dates being the user's own days
    pub fn parse(raw: &str, now_ms: i64) -> SearchQuery {
        let now = chrono::Local.timestamp_millis_opt(now_ms).single().unwrap_or_else(chrono::Local::now);
        Self::parse_at(raw, &now)
    }

    /// [`Self::parse`] in the time zone of `now`
    pub fn parse_at<Tz: TimeZone>(raw: &str, now: &DateTime<Tz>) -> SearchQuery {
        let mut parts: Vec<Part> = pieces(raw).iter().filter_map(|p| p.part(now)).collect();
        parts.truncate(MAX_PARTS);
        SearchQuery { parts }
    }

    /// Nothing to look for (the caller shows nothing rather than everything)
    pub fn is_empty(&self) -> bool {
        self.parts.is_empty()
    }
}

/// One run of the input: `-key:"value"*`, any part of which may be missing
#[derive(Debug, Default)]
struct Piece {
    negated: bool,
    /// What stands before the first colon, with `value` after it
    key: Option<String>,
    value: String,
    quoted: bool,
    prefix: bool,
}

fn is_space(c: char) -> bool {
    c.is_whitespace() || c == '\u{feff}'
}

fn pieces(raw: &str) -> Vec<Piece> {
    let chars: Vec<char> = raw.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if is_space(chars[i]) {
            i += 1;
            continue;
        }
        let mut p = Piece::default();
        // "-word" leaves it out; "--flag" and a lone "-" are just text
        if chars[i] == '-' && chars.get(i + 1).is_some_and(|c| !is_space(*c) && *c != '-') {
            p.negated = true;
            i += 1;
        }
        // Letters and underscores up to a colon may be an operator's name
        let name_end = chars[i..].iter().position(|c| !(c.is_ascii_alphabetic() || *c == '_')).map_or(chars.len(), |n| i + n);
        if name_end > i && chars.get(name_end) == Some(&':') {
            p.key = Some(chars[i..name_end].iter().collect());
            i = name_end + 1;
        }
        if chars.get(i) == Some(&'"') {
            // Up to the closing quote, or the end when it isn't typed yet
            let end = chars[i + 1..].iter().position(|c| *c == '"').map_or(chars.len(), |n| i + 1 + n);
            p.value = chars[i + 1..end].iter().collect();
            p.quoted = true;
            i = (end + 1).min(chars.len());
            if chars.get(i) == Some(&'*') {
                p.prefix = true;
                i += 1;
            }
        } else {
            let end = chars[i..].iter().position(|c| is_space(*c) || *c == '"').map_or(chars.len(), |n| i + n);
            let word: String = chars[i..end].iter().collect();
            let bare = word.trim_end_matches('*');
            p.prefix = bare.len() < word.len();
            p.value = bare.to_string();
            i = end;
        }
        out.push(p);
    }
    out
}

impl Piece {
    fn words(&self) -> Option<Words> {
        // Nothing but punctuation can't be looked for
        (!fold::words(&self.value).is_empty()).then(|| Words {
            text: self.value.clone(),
            prefix: self.prefix,
            quoted: self.quoted,
        })
    }

    fn part<Tz: TimeZone>(&self, now: &DateTime<Tz>) -> Option<Part> {
        let test = match self.key.as_deref().and_then(|k| self.operator(k, now)) {
            Some(test) => test,
            None => match &self.key {
                // Not an operator after all: "re:invoice", "from:" half typed
                Some(k) => {
                    let text = format!("{k}:{}", self.value);
                    if fold::words(&text).is_empty() {
                        return None;
                    }
                    Test::Text(Words { text, prefix: self.prefix && self.words().is_some(), quoted: self.quoted })
                }
                None => Test::Text(self.words()?),
            },
        };
        Some(Part { negated: self.negated, test })
    }

    fn operator<Tz: TimeZone>(&self, key: &str, now: &DateTime<Tz>) -> Option<Test> {
        let value = self.value.trim().to_ascii_lowercase();
        let value = value.as_str();
        Some(match key.to_ascii_lowercase().as_str() {
            "from" => Test::From(self.words()?),
            "to" => Test::To(self.words()?),
            "cc" => Test::Cc(self.words()?),
            "bcc" => Test::Bcc(self.words()?),
            "subject" => Test::Subject(self.words()?),
            "filename" => Test::Filename(self.words()?),
            "has" if matches!(value, "attachment" | "attachments") => Test::HasAttachment,
            "is" => match value {
                "unread" => Test::Seen(false),
                "read" => Test::Seen(true),
                "starred" | "pinned" => Test::Starred,
                _ => return None,
            },
            "in" => Test::In(match value {
                "inbox" => Place::Folder(Folder::Inbox),
                "archive" | "archived" => Place::Folder(Folder::Archive),
                "sent" => Place::Folder(Folder::Sent),
                "draft" | "drafts" => Place::Folder(Folder::Drafts),
                "trash" | "bin" => Place::Folder(Folder::Trash),
                "spam" | "junk" => Place::Folder(Folder::Spam),
                "anywhere" | "all" => Place::Anywhere,
                _ => return None,
            }),
            "before" => Test::Before(midnight(day(value, now)?, now)?),
            "after" => Test::Since(midnight(day(value, now)?, now)?),
            "older_than" => Test::Before(ago(value, now)?),
            "newer_than" => Test::Since(ago(value, now)?),
            _ => return None,
        })
    }
}

/// `2026/10/01`, `2026-10-01`, `10/01/2026` (month first, as Gmail reads
/// it), `2026/10`, `2026`, `today`, `yesterday`
fn day<Tz: TimeZone>(s: &str, now: &DateTime<Tz>) -> Option<NaiveDate> {
    match s {
        "today" => return Some(now.date_naive()),
        "yesterday" => return now.date_naive().checked_sub_days(Days::new(1)),
        _ => {}
    }
    let fields: Vec<&str> = s.split(['/', '-', '.']).collect();
    if fields.iter().any(|f| f.is_empty() || f.len() > 4 || !f.bytes().all(|b| b.is_ascii_digit())) {
        return None;
    }
    let n: Vec<u32> = fields.iter().map(|f| f.parse().unwrap_or(0)).collect();
    let year = |i: usize| (fields[i].len() == 4).then_some(n[i] as i32).filter(|y| (1900..=9998).contains(y));
    match n.len() {
        1 => NaiveDate::from_ymd_opt(year(0)?, 1, 1),
        2 => NaiveDate::from_ymd_opt(year(0)?, n[1], 1),
        3 => match year(0) {
            Some(y) => NaiveDate::from_ymd_opt(y, n[1], n[2]),
            None => NaiveDate::from_ymd_opt(year(2)?, n[0], n[1]),
        },
        _ => None,
    }
}

/// When a day starts where the user is, in ms (a clock change at midnight
/// starts it at the first moment there is)
fn midnight<Tz: TimeZone>(d: NaiveDate, now: &DateTime<Tz>) -> Option<i64> {
    let zone = now.timezone();
    (0..=3).find_map(|h| zone.from_local_datetime(&d.and_hms_opt(h, 0, 0)?).earliest()).map(|t| t.timestamp_millis())
}

/// `3d`, `2w`, `6m`, `1y` before now
fn ago<Tz: TimeZone>(s: &str, now: &DateTime<Tz>) -> Option<i64> {
    let unit = s.chars().last()?;
    let n = &s[..s.len() - unit.len_utf8()];
    if n.is_empty() || n.len() > 5 || !n.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n: u32 = n.parse().ok()?;
    let then = match unit {
        'd' => now.clone().checked_sub_days(Days::new(n.into())),
        'w' => now.clone().checked_sub_days(Days::new(u64::from(n) * 7)),
        'm' => now.clone().checked_sub_months(Months::new(n)),
        'y' => now.clone().checked_sub_months(Months::new(n * 12)),
        _ => None,
    }?;
    (then.year() > 0).then(|| then.timestamp_millis())
}

#[cfg(test)]
mod tests;
