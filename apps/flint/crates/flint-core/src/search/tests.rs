use super::imap::Piece;
use super::*;
use crate::imap::mailboxes::Role;
use chrono::FixedOffset;

/// 2026-11-04 10:30 where the user is (UTC-8)
fn now() -> DateTime<FixedOffset> {
    DateTime::parse_from_rfc3339("2026-11-04T10:30:00-08:00").unwrap()
}

fn parse(s: &str) -> SearchQuery {
    SearchQuery::parse_at(s, &now())
}

fn at(s: &str) -> i64 {
    DateTime::parse_from_rfc3339(s).unwrap().timestamp_millis()
}

fn w(text: &str) -> Words {
    Words { text: text.into(), prefix: false, quoted: false }
}

fn tests(s: &str) -> Vec<(bool, Test)> {
    parse(s).parts.into_iter().map(|p| (p.negated, p.test)).collect()
}

fn one(s: &str) -> Test {
    let mut t = tests(s);
    assert_eq!(t.len(), 1, "{s:?} → {t:?}");
    t.remove(0).1
}

#[test]
fn reads_every_operator_mixed_with_words() {
    assert_eq!(
        tests(r#"invoice from:ann to:bob@x.com cc:Eve subject:"Q3 plan" -is:read IS:Starred has:attachment filename:pdf in:sent "exact words" -draft inv*"#),
        vec![
            (false, Test::Text(w("invoice"))),
            (false, Test::From(w("ann"))),
            (false, Test::To(w("bob@x.com"))),
            (false, Test::Cc(w("Eve"))),
            (false, Test::Subject(Words { quoted: true, ..w("Q3 plan") })),
            (true, Test::Seen(true)),
            (false, Test::Starred),
            (false, Test::HasAttachment),
            (false, Test::Filename(w("pdf"))),
            (false, Test::In(Place::Folder(Folder::Sent))),
            (false, Test::Text(Words { quoted: true, ..w("exact words") })),
            (true, Test::Text(w("draft"))),
            (false, Test::Text(Words { prefix: true, ..w("inv") })),
        ]
    );
    assert_eq!(one("is:pinned"), Test::Starred);
    assert_eq!(one("in:anywhere"), Test::In(Place::Anywhere));
    assert_eq!(one("in:archive"), Test::In(Place::Folder(Folder::Archive)));
}

#[test]
fn dates_are_the_users_days() {
    assert_eq!(one("after:2026/10/01"), Test::Since(at("2026-10-01T00:00:00-08:00")));
    for same in ["before:2026/10/01", "before:2026-10-01", "before:2026/10/1", "before:10/01/2026", "before:2026/10", "before:\"2026/10/01\""] {
        assert_eq!(one(same), Test::Before(at("2026-10-01T00:00:00-08:00")), "{same}");
    }
    assert_eq!(one("before:2026"), Test::Before(at("2026-01-01T00:00:00-08:00")));
    assert_eq!(one("after:today"), Test::Since(at("2026-11-04T00:00:00-08:00")));
    assert_eq!(one("after:yesterday"), Test::Since(at("2026-11-03T00:00:00-08:00")));
    assert_eq!(one("newer_than:3d"), Test::Since(at("2026-11-01T10:30:00-08:00")));
    assert_eq!(one("older_than:2w"), Test::Before(at("2026-10-21T10:30:00-08:00")));
    assert_eq!(one("older_than:6m"), Test::Before(at("2026-05-04T10:30:00-08:00")));
    assert_eq!(one("older_than:1Y"), Test::Before(at("2025-11-04T10:30:00-08:00")));
}

#[test]
fn a_bad_or_unfinished_operator_is_text() {
    for s in [
        "from:", "is:", "is:unre", "is:funny", "in:", "in:nowhere", "has:", "has:pdf", "before:", "before:soon", "before:2026/13/01", "before:2026/02/30", "after:20261",
        "after:99999999999999", "older_than:", "older_than:3", "older_than:d", "older_than:3x", "older_than:99999999d", "newer_than:-3d", "subject:\"", "filename:*", "to:!!!",
        "re:invoice", "https://example.com/a", "from:\"\"", "newer_than:5é", "is:\"",
    ] {
        assert!(matches!(one(s), Test::Text(_)), "{s:?} → {:?}", one(s));
    }
    // The whole of it is what is looked for
    assert_eq!(one("is:funny"), Test::Text(w("is:funny")));
    // A space ends an operator before its value
    assert_eq!(tests("from: ann"), vec![(false, Test::Text(w("from:"))), (false, Test::Text(w("ann")))]);
}

#[test]
fn nothing_typed_is_an_error_and_nothing_to_find_is_nothing() {
    for s in ["", "   ", "-", "--", "- -", "\"", "\"\"", "*", "-*", "-\"\"", "!!!", ":", "::", "_:", "()", "-:", "\u{feff}", "😀"] {
        assert!(parse(s).is_empty(), "{s:?} → {:?}", parse(s));
    }
    // Every start of a long query parses
    let long = r#"-from:"Ann Lee"* éà -"b c" before:2026/10/01 older_than:3m 日本語 has:attachment --x a-b "open"#;
    for (i, _) in long.char_indices() {
        let q = parse(&long[..i]);
        gmail::query(&q);
        imap::program(&q);
    }
    assert_eq!(parse(&"word ".repeat(5000)).parts.len(), MAX_PARTS);
}

#[test]
fn a_dash_only_negates_at_the_start_of_a_part() {
    assert_eq!(tests("-ann a-b --force -"), vec![(true, Test::Text(w("ann"))), (false, Test::Text(w("a-b"))), (false, Test::Text(w("--force")))]);
    assert_eq!(tests(r#"-"no thanks" -from:"Ann Lee""#), vec![
        (true, Test::Text(Words { quoted: true, ..w("no thanks") })),
        (true, Test::From(Words { quoted: true, ..w("Ann Lee") })),
    ]);
}

// ---------- Gmail ----------

fn gmail_q(s: &str) -> String {
    gmail::query(&parse(s)).unwrap()
}

#[test]
fn gmail_gets_the_same_operators() {
    assert_eq!(
        gmail_q(r#"invoice from:ann@x.com to:bob cc:eve bcc:zed subject:"q3 plan" is:unread -is:unread is:read is:pinned has:attachment filename:report.pdf in:trash -lunch"#),
        r#""invoice" from:"ann@x.com" to:"bob" cc:"eve" bcc:"zed" subject:"q3 plan" is:unread -is:unread is:read is:starred has:attachment filename:"report.pdf" in:trash -"lunch""#
    );
    // Archived mail is all mail outside the inbox, sent and the rest; the store sorts it out
    assert_eq!(gmail_q("in:archive x"), r#"-in:inbox "x""#);
    // Leaving out by name or folder is the store's to check
    assert_eq!(gmail_q("x -from:ann -in:archive -subject:hi"), r#""x""#);
    assert_eq!(gmail_q("-from:ann"), "in:anywhere");
    let s = at("2026-10-01T00:00:00-08:00") / 1000;
    assert_eq!(gmail_q("after:2026/10/01"), format!("after:{}", s - 1));
    assert_eq!(gmail_q("before:2026/10/01"), format!("before:{}", s + 1));
}

#[test]
fn nothing_typed_reaches_gmail_as_syntax() {
    assert_eq!(gmail_q("a OR b"), r#""a" "OR" "b""#);
    assert_eq!(gmail_q("{x y} (z)"), r#""x" "y" "z""#);
    assert_eq!(gmail_q("label:secret rfc_msgid:1"), r#""label secret" "rfc_msgid 1""#);
    assert_eq!(gmail_q("from:a\"in:trash"), r#"from:"a" "in trash""#);
    assert_eq!(gmail_q("from:{a,b}@x.com"), r#"from:"a b @x.com""#);
    assert_eq!(gmail_q("“hello” wörld日本"), r#""hello" "wörld日本""#);
    assert!(gmail::query(&parse(&"abcdefghijklmnop ".repeat(100))).is_none());
}

// ---------- IMAP ----------

/// The command as one string, literals as `{n}⏎text`
fn imap_q(s: &str) -> String {
    imap::program(&parse(s))
        .unwrap()
        .pieces
        .iter()
        .map(|p| match p {
            Piece::Text(t) => t.clone(),
            Piece::Literal(l) => format!("{{{}}}⏎{l}", l.len()),
        })
        .collect()
}

#[test]
fn imap_gets_the_same_operators() {
    assert_eq!(
        imap_q(r#"invoice from:ann to:bob cc:eve bcc:zed subject:"q3 plan" is:unread is:read -is:unread is:starred -is:starred -lunch"#),
        r#"TEXT "invoice" FROM "ann" TO "bob" CC "eve" BCC "zed" SUBJECT "q3 plan" UNSEEN SEEN SEEN FLAGGED UNFLAGGED"#
    );
    assert_eq!(imap_q("has:attachment"), r#"HEADER Content-Type "multipart""#);
    // By the server's days, so a day to spare; the store has the exact time
    assert_eq!(imap_q("after:2026/10/01"), "SINCE 30-Sep-2026");
    assert_eq!(imap_q("before:2026/10/01"), "BEFORE 3-Oct-2026");
    // IMAP would find these inside longer words, and leave those out too
    assert_eq!(imap_q("-from:ann"), "ALL");
    assert_eq!(imap_q("plan -art"), r#"TEXT "plan""#);
    assert_eq!(imap_q("in:sent"), "ALL");
}

#[test]
fn imap_searches_only_mailboxes_that_can_match() {
    let wants = |s: &str| {
        let p = imap::program(&parse(s)).unwrap();
        [Role::Inbox, Role::Archive, Role::Sent, Role::Drafts, Role::Trash, Role::Junk, Role::Other].map(|r| p.wants(r))
    };
    assert_eq!(wants("x"), [true; 7]);
    assert_eq!(wants("in:archive"), [false, true, false, false, false, false, true]);
    assert_eq!(wants("-in:trash -in:spam"), [true, true, true, true, false, false, true]);
    assert_eq!(imap::program(&parse("in:inbox in:sent")), None);
    assert_eq!(imap::program(&parse("-in:anywhere")), None);
}

#[test]
fn nothing_typed_can_break_out_of_an_imap_string() {
    assert_eq!(imap_q(r#"from:a\b"#), r#"FROM "a\\b""#);
    assert_eq!(imap_q("subject:\"a\r\nA1 LOGOUT\""), r#"SUBJECT "a  A1 LOGOUT""#);
    assert_eq!(imap_q("from:x)(y"), r#"FROM "x)(y""#);
    // Anything beyond ASCII goes as a UTF-8 literal, its length in bytes
    assert_eq!(imap_q("résumé from:ann"), "CHARSET UTF-8 TEXT {8}⏎résumé FROM \"ann\"");
    assert_eq!(imap_q("from:ann -é"), r#"FROM "ann""#);
    assert_eq!(imap_q("\"é\r\nx\""), "CHARSET UTF-8 TEXT {5}⏎é  x");
}
