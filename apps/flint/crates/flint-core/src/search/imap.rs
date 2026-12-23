//! A search as an IMAP `SEARCH` program (RFC 3501 §6.4.4).
//!
//! What was typed only ever goes in as strings: quoted when it is plain
//! ASCII, else as UTF-8 literals ([`Piece::Literal`], which the connection
//! sends once the server asks for them). Line ends and other control
//! characters are dropped, so nothing typed can end the command.
//!
//! IMAP matches parts of words, takes dates by the day in the server's time
//! zone, and can't look for file names. Asked a little loosely it only finds
//! too much, which the store then drops. That goes for finding: a word or a
//! name that leaves mail *out* would lose some (`-art` everything about a
//! party), so those aren't sent and the store alone applies them.

use super::{Place, SearchQuery, Test, Words};
use crate::imap::mailboxes::Role;
use crate::types::Folder;
use chrono::DateTime;

const DAY_MS: i64 = 86_400_000;

/// A stretch of the command
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Piece {
    Text(String),
    /// Sent as `{n}`, a line end, and these bytes once the server is ready
    Literal(String),
}

/// What to search for, and where
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program {
    /// Everything after `UID SEARCH `
    pub pieces: Vec<Piece>,
    only: Option<Folder>,
    not: Vec<Folder>,
}

/// The folder mail in a mailbox of this role is in
fn folder_of(role: Role) -> Folder {
    match role {
        Role::Inbox => Folder::Inbox,
        Role::Sent => Folder::Sent,
        Role::Drafts => Folder::Drafts,
        Role::Trash => Folder::Trash,
        Role::Junk => Folder::Spam,
        Role::Archive | Role::Other => Folder::Archive,
    }
}

impl Program {
    /// Can mail in a mailbox of this role match?
    pub fn wants(&self, role: Role) -> bool {
        let f = folder_of(role);
        self.only.is_none_or(|only| only == f) && !self.not.contains(&f)
    }
}

struct Keys {
    pieces: Vec<Piece>,
    text: String,
}

impl Keys {
    fn key(&mut self, key: &str) {
        if !self.text.is_empty() || !self.pieces.is_empty() {
            self.text.push(' ');
        }
        self.text.push_str(key);
    }

    /// `key` and then a string
    fn with(&mut self, key: &str, w: &Words) {
        self.key(key);
        self.text.push(' ');
        let value: String = w.text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
        let value = value.trim();
        if value.is_ascii() {
            self.text.push_str(&format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\"")));
        } else {
            self.pieces.push(Piece::Text(std::mem::take(&mut self.text)));
            self.pieces.push(Piece::Literal(value.to_string()));
        }
    }
}

/// `1-Oct-2026`
fn date(ms: i64) -> Option<String> {
    Some(DateTime::from_timestamp_millis(ms)?.format("%-d-%b-%Y").to_string())
}

/// The search for an IMAP server; None when nothing there can match
pub fn program(q: &SearchQuery) -> Option<Program> {
    let mut k = Keys { pieces: Vec::new(), text: String::new() };
    let mut only = None;
    let mut not = Vec::new();
    for part in &q.parts {
        match (&part.test, part.negated) {
            (Test::Text(w), false) => k.with("TEXT", w),
            (Test::From(w), false) => k.with("FROM", w),
            (Test::To(w), false) => k.with("TO", w),
            (Test::Cc(w), false) => k.with("CC", w),
            (Test::Bcc(w), false) => k.with("BCC", w),
            (Test::Subject(w), false) => k.with("SUBJECT", w),
            // Mail with files says so in its Content-Type
            (Test::HasAttachment | Test::Filename(_), false) => k.key("HEADER Content-Type \"multipart\""),
            (Test::Seen(seen), negated) => k.key(if *seen != negated { "SEEN" } else { "UNSEEN" }),
            (Test::Starred, false) => k.key("FLAGGED"),
            (Test::Starred, true) => k.key("UNFLAGGED"),
            (Test::In(Place::Anywhere), false) => {}
            (Test::In(Place::Anywhere), true) => return None,
            (Test::In(Place::Folder(f)), false) => {
                if only.is_some_and(|o| o != *f) {
                    return None;
                }
                only = Some(*f);
            }
            (Test::In(Place::Folder(f)), true) => not.push(*f),
            (Test::Before(ms), false) | (Test::Since(ms), true) => {
                if let Some(d) = date(ms.saturating_add(2 * DAY_MS)) {
                    k.key(&format!("BEFORE {d}"));
                }
            }
            (Test::Since(ms), false) | (Test::Before(ms), true) => {
                if let Some(d) = date(ms.saturating_sub(DAY_MS)) {
                    k.key(&format!("SINCE {d}"));
                }
            }
            (
                Test::Text(_) | Test::From(_) | Test::To(_) | Test::Cc(_) | Test::Bcc(_) | Test::Subject(_) | Test::Filename(_) | Test::HasAttachment,
                true,
            ) => {}
        }
    }
    if k.text.is_empty() && k.pieces.is_empty() {
        k.text.push_str("ALL");
    }
    let literal = k.pieces.iter().any(|p| matches!(p, Piece::Literal(_)));
    let mut pieces = k.pieces;
    if !k.text.is_empty() {
        pieces.push(Piece::Text(k.text));
    }
    if literal {
        pieces.insert(0, Piece::Text("CHARSET UTF-8 ".into()));
    }
    Some(Program { pieces, only, not })
}
