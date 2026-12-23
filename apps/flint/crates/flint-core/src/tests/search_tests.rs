//! Searching: what each operator finds in the store, paging, and mail the
//! servers find that the store doesn't hold (against the fake Gmail)

use super::*;
use crate::search::SearchQuery;
use crate::sync::SyncEngine;
use std::collections::HashSet;

const A: &str = "acct";
const B: &str = "acct-b";
const DAY: i64 = 86_400_000;

fn file(name: &str, inline: bool) -> Attachment {
    Attachment {
        idx: 0,
        part_id: "2".into(),
        filename: name.into(),
        mime_type: "application/octet-stream".into(),
        size: 10,
        content_id: None,
        disposition: None,
        inline,
        fetch_id: None,
        encoding: None,
    }
}

/// Each message its own conversation, named after it, a day apart back from T0
fn mailbox() -> TestDb {
    let t = fresh();
    create_account(t.db(), A, "me@example.com");
    create_account(t.db(), B, "me@other.com");
    let m = |id: &str, days: i64| ParsedMessage { thread_id: id.into(), date_ms: T0 - days * DAY, body_text: "nothing much".into(), ..rec(id) };
    let from = |name: &str, addr: &str, p: ParsedMessage| ParsedMessage { from_name: Some(name.into()), from_addr: addr.into(), ..p };
    t.db()
        .upsert_messages(
            &A.into(),
            &[
                from("Ann Lee", "ann.lee@acme.com", ParsedMessage { subject: "Invoice for October".into(), attachments: Some(vec![file("Invoice_Oct.pdf", false)]), ..m("ann1", 1) }),
                from("Ann Lee", "ann.lee@acme.com", ParsedMessage { subject: "Lunch".into(), body_text: "the invoice was wrong".into(), seen: true, flagged: true, ..m("ann2", 2) }),
                from("Joanna", "joanna@acme.com", ParsedMessage { subject: "Café menu".into(), attachments: Some(vec![file("logo.png", true)]), ..m("jo", 3) }),
                from("Élodie Dürr", "elodie@paris.fr", ParsedMessage { cc: vec![mbox(Some("Bob Ray"), "bob@x.com")], folder: Folder::Archive, seen: true, ..m("elo", 40) }),
                from("Me", "me@example.com", ParsedMessage { to: vec![mbox(Some("Bob \"B\" Ray"), "bob@x.com")], bcc: vec![mbox(Some("Hidden Hal"), "hal@x.com")], folder: Folder::Sent, seen: true, ..m("sent", 5) }),
                from("Spammer", "win@spam.biz", ParsedMessage { subject: "Invoice overdue".into(), folder: Folder::Trash, ..m("bin", 400) }),
            ],
        )
        .unwrap();
    t.db().upsert_messages(&B.into(), &[from("Ann Lee", "ann@home.net", ParsedMessage { subject: "Holiday".into(), ..m("home", 6) })]).unwrap();
    t
}

fn view(query: &str, hits: Vec<MessageId>) -> ThreadListView {
    ThreadListView::Search(Arc::new(SearchView { query: query.into(), server_hits: hits }))
}

fn page(t: &TestDb, v: ThreadListView, account: Option<&str>, cursor: Option<ThreadCursor>, limit: usize) -> ThreadPage {
    t.store.list_threads(&ThreadQuery { account_id: account.map(AccountId::from), view: v, cursor, limit }).unwrap()
}

fn found(t: &TestDb, query: &str) -> Vec<String> {
    page(t, view(query, vec![]), None, None, 50).threads.iter().map(|t| t.thread_key.to_string()).collect()
}

#[test]
fn every_operator_finds_its_mail_newest_first() {
    let t = mailbox();
    let all = ["ann1", "ann2", "jo", "sent", "home", "elo", "bin"];
    for (query, want) in [
        ("invoice", &["ann1", "ann2", "bin"][..]),
        ("from:ann", &["ann1", "ann2", "home"]),
        ("from:\"Ann Lee\"", &["ann1", "ann2", "home"]),
        ("from:ann.lee@acme.com", &["ann1", "ann2"]),
        ("from:acme.com", &["ann1", "ann2", "jo"]),
        ("from:@acme.com", &["ann1", "ann2", "jo"]),
        // By the start of a word as it is typed, never the middle
        ("from:jo", &["jo"]),
        ("from:\"jo\"", &[]),
        // Accents and case don't matter, either way round
        ("from:elodie", &["elo"]),
        ("from:DÜRR", &["elo"]),
        ("cafe", &["jo"]),
        ("to:bob", &["sent"]),
        ("cc:bob", &["elo"]),
        ("bcc:hal", &["sent"]),
        ("hidden", &["sent"]),
        ("to:hal", &[]),
        ("in:sent -bcc:hal", &[]),
        ("to:\"bob b ray\"", &["sent"]),
        ("subject:invoice", &["ann1", "bin"]),
        ("subject:inv*", &["ann1", "bin"]),
        ("subject:\"for october\"", &["ann1"]),
        ("subject:\"october for\"", &[]),
        ("is:unread", &["ann1", "jo", "home", "bin"]),
        ("is:read", &["ann2", "sent", "elo"]),
        ("is:starred", &["ann2"]),
        ("-is:pinned from:ann", &["ann1", "home"]),
        // An image shown in the text is not a file
        ("has:attachment", &["ann1"]),
        ("-has:attachment invoice", &["ann2", "bin"]),
        ("filename:pdf", &["ann1"]),
        ("filename:invoice_oct.pdf", &["ann1"]),
        ("filename:logo", &[]),
        ("-filename:pdf invoice", &["ann2", "bin"]),
        ("in:sent", &["sent"]),
        ("in:trash invoice", &["bin"]),
        ("in:archive", &["elo"]),
        ("invoice -in:trash", &["ann1", "ann2"]),
        ("in:anywhere", &all),
        ("newer_than:4d", &["ann1", "ann2", "jo"]),
        ("older_than:1m", &["elo", "bin"]),
        ("older_than:4d newer_than:1y", &["sent", "home", "elo"]),
        ("-older_than:4d", &["ann1", "ann2", "jo"]),
        ("before:2026/09/07 after:2026-09-05", &["ann2", "jo"]),
        // Plain words are also names, on their own or with others
        ("ann", &["ann1", "ann2", "home"]),
        ("ann invoice", &["ann1", "ann2"]),
        ("bob", &["sent", "elo"]),
        ("invoice -ann", &["bin"]),
        ("invoice -from:ann -in:trash", &[]),
        ("-invoice from:ann", &["home"]),
        // Leaving out Ann doesn't leave out Joanna
        ("from:acme.com -from:ann", &["jo"]),
        // Words of the stored list itself aren't names
        ("address", &[]),
        ("is:funny", &[]),
        ("from:", &[]),
        ("", &[]),
    ] {
        assert_eq!(found(&t, query), want, "{query:?}");
    }
}

#[test]
fn a_part_must_hold_for_one_message_not_the_conversation() {
    let t = mailbox();
    let reply = ParsedMessage { thread_id: "ann1".into(), from_addr: "zoe@x.com".into(), from_name: Some("Zoe".into()), date_ms: T0, subject: "Re: hello".into(), ..rec("reply") };
    t.db().upsert_messages(&A.into(), &[reply]).unwrap();
    assert!(found(&t, "from:zoe filename:pdf").is_empty());
    // A match brings the whole conversation, in its own place by date
    let p = page(&t, view("filename:pdf", vec![]), None, None, 50);
    assert_eq!((p.threads[0].count, p.threads[0].latest_date_ms), (2, T0));
}

#[test]
fn drafts_are_found_by_the_files_flint_attached() {
    let t = mailbox();
    let path = t.dir.path().join("Budget.xlsx");
    std::fs::write(&path, b"abc").unwrap();
    let f = OutgoingFile { path, filename: "Budget.xlsx".into(), mime_type: "x/y".into(), size: 3, content_id: None };
    let engine = crate::Engine::build_with_attachment_dir(t.store.clone(), t.dir.path().join("attachments"));
    engine.save_draft(LocalMessageInput { files: vec![f], ..input(A) }).unwrap();
    assert_eq!(found(&t, "filename:budget in:drafts has:attachment").len(), 1);
    assert_eq!(found(&t, "filename:budget -in:drafts").len(), 0);
}

#[test]
fn pages_meet_without_gaps_or_repeats() {
    let t = fresh();
    create_account(t.db(), A, "me@example.com");
    // Several on the same date, so the key's tie-break is used
    let mail: Vec<ParsedMessage> = (0..137)
        .map(|i| ParsedMessage { thread_id: format!("t{i:03}").into(), date_ms: T0 - (i / 4) * 1000, subject: "Report".into(), ..rec(&format!("g{i}")) })
        .collect();
    t.db().upsert_messages(&A.into(), &mail).unwrap();
    let whole: Vec<ThreadKey> = page(&t, view("report", vec![]), None, None, 200).threads.iter().map(|t| t.thread_key.clone()).collect();
    assert_eq!(whole.len(), 137);
    let (mut paged, mut cursor) = (Vec::new(), None);
    loop {
        let p = page(&t, view("report", vec![]), Some(A), cursor, 25);
        assert!(p.threads.windows(2).all(|w| w[0].cursor().is_before(&w[1].cursor())));
        paged.extend(p.threads.iter().map(|t| t.thread_key.clone()));
        cursor = p.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(paged, whole);
    assert!(page(&t, view("report", vec![]), Some("other"), None, 25).threads.is_empty());
}

#[test]
fn the_popover_puts_mail_from_the_person_named_first() {
    let t = mailbox();
    let mention = ParsedMessage { thread_id: "talk".into(), subject: "About Ann".into(), body_text: "ann ann ann".into(), date_ms: T0, ..rec("talk") };
    t.db().upsert_messages(&A.into(), &[mention]).unwrap();
    let top = |q: &str| t.store.search_threads(q, None, 8).unwrap().iter().map(|r| r.thread.thread_key.to_string()).collect::<Vec<_>>();
    assert_eq!(top("ann"), strings(&["ann1", "ann2", "home", "talk"]));
    // Text ranks as before: a subject (the shorter first) above a passing mention
    assert_eq!(top("invoice"), strings(&["bin", "ann1", "ann2"]));
    assert_eq!(top("invoice -in:trash is:read"), strings(&["ann2"]));
    assert_eq!(top("is:starred"), strings(&["ann2"]));
    assert_eq!(t.store.search_threads("ann", None, 2).unwrap().len(), 2);
}

// ---------- the servers ----------

struct Remote {
    t: TestDb,
    api: Arc<FakeGmail>,
    sync: Arc<SyncEngine>,
}

/// The server has `ids`, `per` a page; none are held but those given
fn remote(ids: &[&str], per: usize, held: &[ParsedMessage]) -> Remote {
    let t = fresh();
    create_account(t.db(), A, "me@example.com");
    t.db().upsert_messages(&A.into(), held).unwrap();
    let api = FakeGmail::new();
    let ids = strings(ids);
    api.script(|s| {
        s.list_message_ids = Some(Box::new(move |token: Option<String>| {
            let from = token.map_or(0, |t| t.parse::<usize>().unwrap());
            let to = (from + per).min(ids.len());
            Ok(IdPage { ids: ids[from..to].to_vec(), next_page_token: (to < ids.len()).then(|| to.to_string()) })
        }));
        s.get_message_metadata = Some(Box::new(|id: String| {
            // Headers only: the text and files aren't here to search
            let days: i64 = id.trim_start_matches(|c: char| !c.is_ascii_digit()).parse().unwrap_or(0);
            Ok(Some(ParsedMessage {
                thread_id: id.as_str().into(),
                date_ms: T0 - days * DAY,
                body_text: String::new(),
                body_state: BodyState::Missing,
                attachments: None,
                ..rec(&id)
            }))
        }));
    });
    let notifier = Arc::new(crate::notify::Notifier::noop());
    let sync = Arc::new(SyncEngine::new(t.db().clone(), notifier, tokio::runtime::Handle::current(), reqwest::Client::new()));
    sync.apis.lock().unwrap().insert(A.into(), api.clone());
    Remote { t, api, sync }
}

impl Remote {
    async fn ask(&self, q: &str, token: Option<&str>) -> anyhow::Result<(Vec<MessageId>, Option<String>)> {
        self.sync.search_server(&A.into(), &SearchQuery::parse(q, T0), token.map(str::to_string)).await
    }

    fn shows(&self, q: &str, hits: Vec<MessageId>) -> Vec<String> {
        page(&self.t, view(q, hits), None, None, 200).threads.iter().map(|t| t.thread_key.to_string()).collect()
    }
}

#[tokio::test]
async fn mail_only_the_server_has_is_stored_and_shown_once() {
    let here = |id: &str, days: i64, text: &str| ParsedMessage { thread_id: id.into(), date_ms: T0 - days * DAY, body_text: text.into(), ..rec(id) };
    let r = remote(&["new1", "here2", "other4", "new9"], 100, &[here("here2", 2, "a zeppelin"), here("other4", 4, "airships")]);
    assert_eq!(r.shows("zeppelin", vec![]), ["here2"]);
    let (hits, next) = r.ask("zeppelin", None).await.unwrap();
    assert_eq!(next, None);
    // Asked in Gmail's words, and only for the headers of what wasn't held
    assert_eq!(r.api.args_of("listMessageIds"), vec![vec![json!(null), json!("\"zeppelin\"")]]);
    let fetched: HashSet<Value> = r.api.args_of("getMessageMetadata").into_iter().map(|a| a[0].clone()).collect();
    assert_eq!(fetched, HashSet::from([json!("new1"), json!("new9")]));
    // The server is believed about mail whose text isn't here, not about
    // mail the store can read for itself ("other4" says nothing of zeppelins)
    assert_eq!(r.shows("zeppelin", hits.clone()), ["new1", "here2", "new9"]);
    assert_eq!(r.shows("zeppelin", vec![]), ["here2"]);
    // What the store can tell it checks on every message
    assert_eq!(r.shows("zeppelin is:read", hits.clone()), Vec::<String>::new());
    assert_eq!(r.shows("zeppelin -from:sender", hits.clone()), Vec::<String>::new());
    assert_eq!(r.shows("zeppelin older_than:5d", hits.clone()), ["new9"]);
    assert_eq!(r.shows("has:attachment", hits.clone()), ["new1", "new9"]);
    // Asking again finds nothing to fetch
    r.ask("zeppelin", None).await.unwrap();
    assert_eq!(r.api.count("getMessageMetadata"), 2);
    assert_eq!(r.t.db().count_messages(&A.into()).unwrap(), 4);
}

#[tokio::test]
async fn a_round_reads_past_held_mail_and_stops_with_enough_new() {
    let ids: Vec<String> = (0..260).map(|i| format!("m{i}")).collect();
    let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
    let held: Vec<ParsedMessage> = ids[..45].iter().map(|id| rec(id)).collect();
    let r = remote(&ids, 20, &held);
    let (_, next) = r.ask("subject", None).await.unwrap();
    // Two pages held, a third half new, then two more new ones
    assert_eq!(next.as_deref(), Some("100"));
    assert_eq!(r.t.db().count_messages(&A.into()).unwrap(), 100);
    let (_, next) = r.ask("subject", next.as_deref()).await.unwrap();
    assert_eq!(next.as_deref(), Some("160"));
    assert_eq!(r.api.args_of("listMessageIds")[5], vec![json!("100"), json!("\"subject\"")]);
}

#[tokio::test]
async fn offline_the_store_still_answers() {
    let r = remote(&[], 1, &[rec("g1")]);
    r.api.script(|s| s.list_message_ids = reject(0, "offline"));
    assert!(r.ask("body", None).await.is_err());
    assert_eq!(r.shows("body", vec![]), ["th-g1"]);
}

#[test]
fn an_account_that_cannot_be_asked_is_counted() {
    let t = mailbox();
    // No credentials for either account: nothing goes out
    let engine = crate::Engine::build(t.store.clone(), || {});
    let r = engine.search_servers("invoice", None, None).unwrap();
    assert_eq!((r.failed, r.hits.len(), r.next.len()), (2, 0, 0));
    assert_eq!(engine.search_servers("invoice", Some(&A.into()), None).unwrap().failed, 1);
    assert_eq!(engine.search_servers("  ", None, None).unwrap().failed, 0);
}

/// How long searches take on a big store: seed one with `seed_demo.py --threads
/// 40000`, then `FLINT_SEARCH_TIMES=<path> cargo test -p flint-core times -- --nocapture`
#[test]
fn search_times() {
    let Some(path) = std::env::var_os("FLINT_SEARCH_TIMES") else { return };
    let store = open_at(std::path::Path::new(&path), ManualClock::new(chrono::Utc::now().timestamp_millis()));
    for query in ["e", "the", "invoice", "from:a", "from:priya", "-from:priya", "subject:re", "is:unread", "has:attachment", "filename:pdf", "older_than:1m", "in:anywhere", "zzzz", "-the to:me is:read"] {
        let mut cursor = None;
        let mut took = Vec::new();
        let mut rows = 0;
        for _ in 0..3 {
            let at = std::time::Instant::now();
            let p = store.list_threads(&ThreadQuery { account_id: None, view: view(query, vec![]), cursor, limit: 50 }).unwrap();
            took.push(at.elapsed().as_millis());
            rows += p.threads.len();
            cursor = p.next_cursor;
            if cursor.is_none() {
                break;
            }
        }
        let at = std::time::Instant::now();
        store.search_threads(query, None, 8).unwrap();
        println!("{query:<20} {rows:>4} rows, pages {took:?} ms, popover {} ms", at.elapsed().as_millis());
    }
}
