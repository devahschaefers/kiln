//! A search in Gmail's `q` syntax.
//!
//! What was typed is never passed on as syntax: words go inside quotes with
//! anything Gmail could read as an operator taken out, so `OR`, braces,
//! colons and quotes in them are only text.

use super::{Place, SearchQuery, Test, Words};
use crate::types::Folder;

/// Past this Gmail (and the URL) may refuse; such a search stays local
const MAX_LEN: usize = 1500;

/// Quoted, with only what words, names, addresses and file names need
fn quoted(w: &Words) -> String {
    let kept: String = w
        .text
        .chars()
        .map(|c| match c {
            '@' | '.' | '_' | '-' | '+' | '\'' => c,
            '“' | '”' | '„' | '‟' | '«' | '»' | '＂' => ' ',
            _ if c.is_ascii_alphanumeric() || !(c.is_ascii() || c.is_control()) => c,
            _ => ' ',
        })
        .collect();
    format!("\"{}\"", kept.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// The search as Gmail puts it; None when it is too long to ask
///
/// Dates go as seconds, since Gmail reads a date in its own time zone. `*`
/// isn't Gmail's, so `inv*` asks for the word "inv".
pub fn query(q: &SearchQuery) -> Option<String> {
    let mut out: Vec<String> = Vec::new();
    for part in &q.parts {
        let term = match &part.test {
            Test::Text(w) => quoted(w),
            // Leaving out by a name Gmail may match more loosely than the
            // store does would lose mail; the store leaves it out itself
            Test::From(_) | Test::To(_) | Test::Cc(_) | Test::Bcc(_) | Test::Subject(_) | Test::Filename(_) if part.negated => continue,
            Test::From(w) => format!("from:{}", quoted(w)),
            Test::To(w) => format!("to:{}", quoted(w)),
            Test::Cc(w) => format!("cc:{}", quoted(w)),
            Test::Bcc(w) => format!("bcc:{}", quoted(w)),
            Test::Subject(w) => format!("subject:{}", quoted(w)),
            Test::Filename(w) => format!("filename:{}", quoted(w)),
            Test::HasAttachment => "has:attachment".into(),
            Test::Seen(false) => "is:unread".into(),
            Test::Seen(true) => "is:read".into(),
            Test::Starred => "is:starred".into(),
            Test::In(Place::Anywhere) => "in:anywhere".into(),
            // Archived is what has no other folder: ask for what isn't in the
            // inbox and let the store sort out the rest
            Test::In(Place::Folder(Folder::Archive)) if part.negated => continue,
            Test::In(Place::Folder(Folder::Archive)) => "-in:inbox".into(),
            Test::In(Place::Folder(f)) => format!(
                "in:{}",
                match f {
                    Folder::Sent => "sent",
                    Folder::Drafts => "drafts",
                    Folder::Trash => "trash",
                    Folder::Spam => "spam",
                    Folder::Inbox | Folder::Archive => "inbox",
                }
            ),
            // A second to spare on each side
            Test::Before(ms) if part.negated => format!("before:{}", ms.div_euclid(1000)),
            Test::Before(ms) => format!("before:{}", ms.div_euclid(1000) + 1),
            Test::Since(ms) if part.negated => format!("after:{}", ms.div_euclid(1000) + 1),
            Test::Since(ms) => format!("after:{}", ms.div_euclid(1000) - 1),
        };
        out.push(if part.negated { format!("-{term}") } else { term });
    }
    if out.is_empty() {
        out.push("in:anywhere".into());
    }
    let q = out.join(" ");
    (q.len() <= MAX_LEN).then_some(q)
}
