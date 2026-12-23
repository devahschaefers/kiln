//! A search over the local store, as a condition on `messages m`.
//!
//! Subject and text come from the full-text index; names, addresses and file
//! names aren't in it and are compared as they are read, by two SQL functions
//! that fold words the way the index does.

use super::fold::{self, has_run};
use super::{Part, Place, SearchQuery, Test, Words};
use crate::queries::Params;
use crate::storage::search::phrase;
use crate::types::{Mailbox, MessageId};
use anyhow::Result;
use rusqlite::functions::{Context, FunctionFlags};
use rusqlite::Connection;

/// Plain words past this many are looked for in the subject and text only:
/// each costs a pass over every name
const NAMED_WORDS_MAX: usize = 16;

/// Blind copies are in a table of their own; most messages have none
const BCC: &str = "(SELECT bcc_json FROM message_bcc b WHERE b.message_id = m.id)";

/// The functions [`filter`]'s conditions call
pub(crate) fn add_functions(c: &Connection) -> Result<()> {
    let flags = FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC;
    // flint_has(needle, text...): one of the texts holds the words
    c.create_scalar_function("flint_has", -1, flags, |ctx| any_arg(ctx, has_run))?;
    // flint_mailboxes_have(needle, json...): one of the mailboxes in them does
    c.create_scalar_function("flint_mailboxes_have", -1, flags, |ctx| {
        any_arg(ctx, |json, words, prefix| {
            // Most lists don't: don't parse them to find out
            if json.len() < 3 || !fold::fold(json).contains(words[0]) {
                return false;
            }
            let list: Vec<Mailbox> = serde_json::from_str(json).unwrap_or_default();
            list.iter().any(|m| m.name.as_deref().is_some_and(|n| has_run(n, words, prefix)) || has_run(&m.address, words, prefix))
        })
    })?;
    Ok(())
}

/// Argument 0 is the needle ([`needle`]); does any other pass?
fn any_arg(ctx: &Context<'_>, test: impl Fn(&str, &[&str], bool) -> bool) -> rusqlite::Result<bool> {
    let needle = ctx.get_raw(0).as_str().unwrap_or_default();
    let (needle, prefix) = match needle.strip_suffix('*') {
        Some(n) => (n, true),
        None => (needle, false),
    };
    let words: Vec<&str> = needle.split(' ').filter(|w| !w.is_empty()).collect();
    if words.is_empty() {
        return Ok(false);
    }
    // NULL (no name on the message) holds nothing
    Ok((1..ctx.len()).any(|i| ctx.get_raw(i).as_str().is_ok_and(|text| test(text, &words, prefix))))
}

/// Folded words, a space between them and `*` after them when the last is a prefix
fn needle(text: &str, prefix: bool) -> String {
    let mut s = fold::words(text).join(" ");
    if prefix {
        s.push('*');
    }
    s
}

/// People and files are found by the start of a word, so results come while
/// the name is being typed. Not when quoted, nor when leaving mail out:
/// `-from:ann` must not lose Anna's.
fn named(w: &Words, negated: bool) -> String {
    needle(&w.text, w.prefix || !(w.quoted || negated))
}

fn match_in_index(p: &mut Params, i: usize, expr: String) -> String {
    p.set(&format!("m{i}"), expr);
    format!("m.id IN (SELECT rowid FROM messages_fts WHERE messages_fts MATCH @m{i})")
}

/// The condition a message has to meet. `server_hits` are messages a server
/// said match: their text (and files) can't be told from here, so for those
/// parts its word is taken; everything else is checked all the same.
pub(crate) fn filter(q: &SearchQuery, server_hits: &[MessageId], p: &mut Params) -> String {
    let hit = if server_hits.is_empty() {
        "0"
    } else {
        let ids: Vec<i64> = server_hits.iter().map(|id| id.get()).collect();
        p.set("hits", serde_json::to_string(&ids).expect("numbers are JSON"));
        "m.id IN (SELECT value FROM json_each(@hits))"
    };
    let mut conditions = Vec::new();
    let mut named_words = 0;
    for (i, Part { negated, test }) in q.parts.iter().enumerate() {
        // The parts that bind a needle do it under this name
        let n = format!("n{i}");
        let condition = match test {
            Test::Text(w) => {
                let Some(expr) = phrase(&w.text, w.prefix) else { continue };
                let index = match_in_index(p, i, expr);
                named_words += 1;
                let people = if named_words <= NAMED_WORDS_MAX {
                    p.set(&n, needle(&w.text, w.prefix));
                    format!("OR flint_has(@{n}, m.from_name, m.from_addr) OR flint_mailboxes_have(@{n}, m.to_json, m.cc_json, {BCC})")
                } else {
                    String::new()
                };
                format!("{index} {people} {}", if *negated { "".into() } else { format!("OR {hit}") })
            }
            Test::Subject(w) => match phrase(&w.text, w.prefix) {
                Some(expr) => match_in_index(p, i, format!("{{subject}} : {expr}")),
                None => continue,
            },
            Test::From(w) => {
                p.set(&n, named(w, *negated));
                format!("flint_has(@{n}, m.from_name, m.from_addr)")
            }
            Test::To(w) => {
                p.set(&n, named(w, *negated));
                format!("flint_mailboxes_have(@{n}, m.to_json)")
            }
            Test::Cc(w) => {
                p.set(&n, named(w, *negated));
                format!("flint_mailboxes_have(@{n}, m.cc_json)")
            }
            Test::Bcc(w) => {
                p.set(&n, named(w, *negated));
                format!("flint_mailboxes_have(@{n}, {BCC})")
            }
            Test::Filename(w) => {
                p.set(&n, named(w, *negated));
                format!(
                    "m.id IN (SELECT message_id FROM attachments WHERE inline = 0 AND flint_has(@{n}, filename)
                              UNION SELECT message_id FROM outgoing_files WHERE flint_has(@{n}, filename))
                     {}",
                    if *negated { "".into() } else { format!("OR (m.att_count IS NULL AND {hit})") }
                )
            }
            Test::HasAttachment if *negated => "m.att_count > 0".into(),
            Test::HasAttachment => format!("m.att_count > 0 OR (m.att_count IS NULL AND {hit})"),
            Test::Seen(seen) => format!("m.seen = {}", *seen as u8),
            Test::Starred => "m.flagged = 1".into(),
            Test::In(Place::Folder(f)) => format!("m.folder = '{}'", f.as_str()),
            Test::In(Place::Anywhere) => "1".into(),
            Test::Before(ms) => format!("m.date < {ms}"),
            Test::Since(ms) => format!("m.date >= {ms}"),
        };
        // An unknown (no name, files not known) is a no, either way round
        conditions.push(format!("COALESCE({condition}, 0) = {}", if *negated { 0 } else { 1 }));
    }
    if conditions.is_empty() {
        return "0".into();
    }
    format!("({})", conditions.join(" AND "))
}

/// Is the sender someone the plain words name? (what ranks first)
pub(crate) fn sender_named(q: &SearchQuery, p: &mut Params) -> String {
    let mut any = Vec::new();
    for w in q.parts.iter().filter(|p| !p.negated).filter_map(|p| match &p.test {
        Test::Text(w) => Some(w),
        _ => None,
    }) {
        if any.len() == NAMED_WORDS_MAX {
            break;
        }
        let n = format!("s{}", any.len());
        p.set(&n, needle(&w.text, w.prefix));
        any.push(format!("flint_has(@{n}, m.from_name, m.from_addr)"));
    }
    if any.is_empty() {
        "0".into()
    } else {
        format!("({})", any.join(" OR "))
    }
}

/// The plain words and `subject:` as one FTS5 expression, to rank by; None
/// when there are none
pub(crate) fn text_match(q: &SearchQuery) -> Option<String> {
    let all: Vec<String> = q
        .parts
        .iter()
        .filter(|p| !p.negated)
        .filter_map(|p| match &p.test {
            Test::Text(w) => phrase(&w.text, w.prefix),
            Test::Subject(w) => Some(format!("{{subject}} : {}", phrase(&w.text, w.prefix)?)),
            _ => None,
        })
        .collect();
    (!all.is_empty()).then(|| all.join(" AND "))
}
