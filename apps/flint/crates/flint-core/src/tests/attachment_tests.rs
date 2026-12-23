//! Attachment metadata in the store (rows, inline settling, lists, the v5
//! migration), the background fill, the on-open fill, and downloads with
//! the stale-id retry, against the fake Gmail.

use super::*;
use crate::notify::Notifier;
use crate::sync::SyncEngine;
use crate::Engine;
use rusqlite::Connection;
use std::time::{Duration, Instant};

const A: &str = "acct";

fn att(name: &str, mime: &str) -> Attachment {
    Attachment {
        part_id: "1".into(),
        filename: name.into(),
        mime_type: mime.into(),
        size: 1000,
        fetch_id: Some(format!("id-{name}")),
        ..Default::default()
    }
}

fn image(cid: &str, inline_guess: bool) -> Attachment {
    Attachment { part_id: "2".into(), content_id: Some(cid.into()), inline: inline_guess, ..att("", "image/png") }
}

fn in_thread(id: &str, thread: &str, date_ms: i64) -> ParsedMessage {
    ParsedMessage { thread_id: thread.into(), date_ms, ..rec(id) }
}

fn unknown(id: &str, date_ms: i64) -> ParsedMessage {
    ParsedMessage { attachments: None, date_ms, ..rec(id) }
}

fn thread(t: &TestDb, key: &str) -> Vec<WireMessage> {
    t.db().query_thread(&A.into(), &key.into()).unwrap()
}

fn setup() -> TestDb {
    let t = fresh();
    create_account(t.db(), A, "me@example.com");
    t
}

// ---------- store ----------

#[test]
fn attachments_are_stored_with_the_message_and_read_back_with_the_thread() {
    let t = setup();
    let html = r#"<p>See the chart <img src="cid:chart@x"></p>"#;
    t.db()
        .upsert_messages(
            &A.into(),
            &[
                ParsedMessage {
                    body_html: Some(html.into()),
                    attachments: Some(vec![att("Q3 plan.pdf", "application/pdf"), image("chart@x", true)]),
                    ..in_thread("g1", "T1", 2)
                },
                in_thread("g2", "T1", 1),
                in_thread("g3", "T2", 3),
            ],
        )
        .unwrap();
    let ms = thread(&t, "T1");
    let g1 = ms.iter().find(|m| m.gmail_id.as_deref() == Some("g1")).unwrap();
    assert!(g1.attachments_known());
    assert_eq!(g1.attachments.len(), 2);
    assert_eq!(g1.attachments[0].filename, "Q3 plan.pdf");
    assert_eq!(g1.attachments[0].fetch_id.as_deref(), Some("id-Q3 plan.pdf"));
    assert_eq!((g1.attachments[1].idx, g1.attachments[1].inline), (1, true));
    assert_eq!(g1.file_attachments().map(|a| a.filename.as_str()).collect::<Vec<_>>(), vec!["Q3 plan.pdf"]);
    let page = t
        .db()
        .list_threads(&ThreadQuery {
            account_id: None,
            view: ThreadListView::Inbox { include_archived: true, category: None, important_only: false },
            cursor: None,
            limit: 10,
        })
        .unwrap();
    let clip: Vec<(ThreadKey, bool)> = page.threads.iter().map(|t| (t.thread_key.clone(), t.has_attachments)).collect();
    assert_eq!(clip, vec![("T2".into(), false), ("T1".into(), true)]);
}

#[test]
fn an_inline_image_alone_puts_no_paperclip_on_the_list() {
    let t = setup();
    t.db()
        .upsert_messages(
            &A.into(),
            &[ParsedMessage {
                body_html: Some(r#"<img src="cid:logo">"#.into()),
                attachments: Some(vec![image("logo", true)]),
                ..in_thread("g1", "T1", 1)
            }],
        )
        .unwrap();
    let inbox = t
        .db()
        .list_threads(&ThreadQuery {
            account_id: Some(A.into()),
            view: ThreadListView::Inbox { include_archived: false, category: None, important_only: false },
            cursor: None,
            limit: 10,
        })
        .unwrap();
    assert!(!inbox.threads[0].has_attachments);
}

#[test]
fn inline_is_settled_against_the_stored_html() {
    let t = setup();
    t.db()
        .upsert_messages(&A.into(), &[ParsedMessage { body_html: Some(r#"<img src="cid:Shown%40x">"#.into()), ..in_thread("g1", "T1", 1) }])
        .unwrap();
    // The fill only has the structure: one guess is wrong each way
    let ok = t.db().set_attachments(&A.into(), &"g1".into(), &[image("<shown@x>", false), image("unshown@x", true)]).unwrap();
    assert!(ok);
    let atts = t.db().message_attachments(&A.into(), &"g1".into()).unwrap();
    assert_eq!(atts.iter().map(|a| a.inline).collect::<Vec<_>>(), vec![true, false]);
    assert!(!t.db().set_attachments(&A.into(), &"nope".into(), &[]).unwrap());
}

#[test]
fn guesses_stand_until_the_body_arrives_then_the_full_fetch_decides() {
    let t = setup();
    let metadata = ParsedMessage {
        body_state: BodyState::Missing,
        body_text: String::new(),
        attachments: Some(vec![image("a", true)]),
        ..in_thread("g1", "T1", 1)
    };
    t.db().upsert_messages(&A.into(), &[metadata]).unwrap();
    assert!(t.db().message_attachments(&A.into(), &"g1".into()).unwrap()[0].inline);
    // The body never references it: it is a file after all
    let full = ParsedMessage { body_html: Some("<p>no images</p>".into()), attachments: Some(vec![image("a", false)]), ..in_thread("g1", "T1", 1) };
    t.db().upsert_messages(&A.into(), &[full]).unwrap();
    assert!(!t.db().message_attachments(&A.into(), &"g1".into()).unwrap()[0].inline);
}

#[test]
fn a_fetch_without_parts_leaves_known_attachments_alone_and_a_refetch_replaces_them() {
    let t = setup();
    t.db()
        .upsert_messages(&A.into(), &[ParsedMessage { attachments: Some(vec![att("a.pdf", "application/pdf"), att("b.pdf", "application/pdf")]), ..rec("g1") }])
        .unwrap();
    t.db().upsert_messages(&A.into(), &[ParsedMessage { attachments: None, seen: true, ..rec("g1") }]).unwrap();
    assert_eq!(t.db().message_attachments(&A.into(), &"g1".into()).unwrap().len(), 2);
    t.db().upsert_messages(&A.into(), &[ParsedMessage { attachments: Some(vec![att("c.pdf", "application/pdf")]), ..rec("g1") }]).unwrap();
    let atts = t.db().message_attachments(&A.into(), &"g1".into()).unwrap();
    assert_eq!(atts.iter().map(|a| a.filename.as_str()).collect::<Vec<_>>(), vec!["c.pdf"]);
}

fn attachment_rows(path: &std::path::Path) -> i64 {
    Connection::open(path).unwrap().query_row("SELECT COUNT(*) FROM attachments", [], |r| r.get(0)).unwrap()
}

#[test]
fn deleting_a_message_or_its_account_deletes_its_attachments() {
    let t = setup();
    t.db()
        .upsert_messages(
            &A.into(),
            &[
                ParsedMessage { attachments: Some(vec![att("a.pdf", "application/pdf")]), ..rec("g1") },
                ParsedMessage { attachments: Some(vec![att("b.pdf", "application/pdf")]), ..rec("g2") },
            ],
        )
        .unwrap();
    assert_eq!(attachment_rows(&t.path()), 2);
    t.db().delete_message(&A.into(), &"g1".into()).unwrap();
    assert_eq!(attachment_rows(&t.path()), 1);
    t.db().delete_account(&A.into()).unwrap();
    assert_eq!(attachment_rows(&t.path()), 0);
}

#[test]
fn local_mail_counts_as_known() {
    let t = setup();
    let li = LocalMessageInput { account_id: A.into(), subject: "s".into(), text: "t".into(), ..Default::default() };
    t.db().put_local_message(&li, &"<d@flint.local>".into(), &mbox(None, "me@example.com"), MessageState::Draft, Folder::Drafts, None).unwrap();
    let m = t.db().get_message_wire_by_hdr(&A.into(), &"<d@flint.local>".into()).unwrap().unwrap();
    assert!(m.attachments_known());
}

#[test]
fn unknown_attachments_are_listed_newest_first_and_wait_for_bodies() {
    let t = setup();
    t.db()
        .upsert_messages(
            &A.into(),
            &[
                unknown("old", 1),
                unknown("new", 3),
                unknown("mid", 2),
                rec("known"),
                ParsedMessage { body_state: BodyState::Missing, body_text: String::new(), ..unknown("bodiless", 4) },
            ],
        )
        .unwrap();
    assert_eq!(t.db().list_unknown_attachment_ids(&A.into(), 10).unwrap(), strings(&["new", "mid", "old"]));
    assert_eq!(t.db().list_unknown_attachment_ids(&A.into(), 2).unwrap(), strings(&["new", "mid"]));
    assert_eq!(t.db().count_unknown_attachments(&A.into()).unwrap(), 3);
    t.db().mark_attachments_none(&A.into(), &"new".into()).unwrap();
    assert_eq!(t.db().count_unknown_attachments(&A.into()).unwrap(), 2);
    let m = t.db().get_message_wire(&A.into(), &"new".into()).unwrap().unwrap();
    assert!(m.attachments_known() && m.attachments.is_empty());
}

/// A store as v4 left it: no att_count column, no attachments table
fn downgrade_to_v4(path: &std::path::Path) {
    let c = Connection::open(path).unwrap();
    c.execute_batch(
        "DROP INDEX idx_messages_att_unknown;
         DROP TABLE attachments;
         ALTER TABLE messages DROP COLUMN att_count;
         PRAGMA user_version = 4;",
    )
    .unwrap();
}

#[test]
fn v5_migration_marks_stored_mail_unknown_without_rewriting_the_file() {
    let mut t = setup();
    let n = 23_000;
    {
        let c = Connection::open(t.path()).unwrap();
        c.execute_batch("BEGIN").unwrap();
        let mut insert = c
            .prepare(
                "INSERT INTO messages (account_id, gmail_id, thread_id, message_id_hdr, subject, date, folder)
                 VALUES ('acct', ?1, ?1, '<' || ?1 || '@x>', 'subject', ?2, 'inbox')",
            )
            .unwrap();
        for i in 0..n {
            insert.execute(rusqlite::params![format!("g{i}"), i]).unwrap();
        }
        drop(insert);
        c.execute_batch("COMMIT").unwrap();
    }
    downgrade_to_v4(&t.path());
    let free_before: i64 = Connection::open(t.path()).unwrap().query_row("PRAGMA freelist_count", [], |r| r.get(0)).unwrap();
    let started = Instant::now();
    t.reopen();
    let took = started.elapsed();
    eprintln!("v4 → v5 over {n} messages: {} ms", took.as_millis());
    assert!(took < Duration::from_secs(5), "{took:?}");
    let c = Connection::open(t.path()).unwrap();
    let version: i64 = c.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
    assert_eq!(version, crate::db::SCHEMA_VERSION);
    // Nothing rewritten, so no VACUUM: the free pages the downgrade left are still there
    let free_after: i64 = c.query_row("PRAGMA freelist_count", [], |r| r.get(0)).unwrap();
    assert!(free_before > 0 && free_after > 0, "{free_before} → {free_after}");
    assert_eq!(t.db().count_unknown_attachments(&A.into()).unwrap(), n);
    assert_eq!(t.db().list_unknown_attachment_ids(&A.into(), 2).unwrap(), strings(&["g22999", "g22998"]));
    // The fill's query reads the partial index, not the table
    let plan: String = c
        .query_row(
            "EXPLAIN QUERY PLAN SELECT gmail_id FROM messages
             WHERE account_id = 'acct' AND att_count IS NULL AND gmail_id IS NOT NULL AND body_state = 'full'
             ORDER BY date DESC LIMIT 50",
            [],
            |r| r.get(3),
        )
        .unwrap();
    assert!(plan.contains("idx_messages_att_unknown"), "{plan}");
}

// ---------- sync ----------

fn sync_setup() -> (TestDb, Arc<FakeGmail>, Arc<SyncEngine>) {
    let t = setup();
    let api = FakeGmail::new();
    let sync = Arc::new(SyncEngine::new(
        t.db().clone(),
        Arc::new(Notifier::noop()),
        tokio::runtime::Handle::current(),
        reqwest::Client::new(),
    ));
    sync.apis.lock().unwrap().insert(A.into(), api.clone());
    (t, api, sync)
}

fn listed_ids(api: &FakeGmail) -> Vec<Vec<String>> {
    api.args_of("listAttachments").into_iter().map(|a| serde_json::from_value(a[0].clone()).unwrap()).collect()
}

#[tokio::test]
async fn the_fill_records_parts_for_mail_stored_without_them_newest_first() {
    let (t, api, sync) = sync_setup();
    t.db().upsert_messages(&A.into(), &[unknown("g1", 1), unknown("g2", 3), unknown("g3", 2), rec("known")]).unwrap();
    api.script(|s| {
        s.list_attachments = Some(Box::new(|ids: Vec<String>| {
            Ok(ids
                .iter()
                .map(|id| match id.as_str() {
                    "g2" => Some(vec![att("deck.pdf", "application/pdf")]),
                    "g3" => None, // gone from the server
                    _ => Some(vec![]),
                })
                .collect())
        }))
    });
    sync.attachment_fill_loop(&A.into()).await.unwrap();
    assert_eq!(listed_ids(&api), vec![strings(&["g2", "g3", "g1"])]);
    assert_eq!(t.db().count_unknown_attachments(&A.into()).unwrap(), 0);
    assert_eq!(t.db().message_attachments(&A.into(), &"g2".into()).unwrap()[0].filename, "deck.pdf");
    for id in ["g1", "g3"] {
        let m = t.db().get_message_wire(&A.into(), &id.into()).unwrap().unwrap();
        assert!(m.attachments_known() && m.attachments.is_empty(), "{id}");
    }
    // Nothing is fetched twice, and no bodies are fetched at all
    sync.attachment_fill_loop(&A.into()).await.unwrap();
    assert_eq!(api.count("listAttachments"), 1);
    assert_eq!(api.count("getMessage"), 0);
}

#[tokio::test]
async fn the_fill_stops_on_an_error_and_leaves_the_rest_for_later() {
    let (t, api, sync) = sync_setup();
    t.db().upsert_messages(&A.into(), &[unknown("g1", 1)]).unwrap();
    api.script(|s| s.list_attachments = reject(0, "offline"));
    assert!(sync.attachment_fill_loop(&A.into()).await.is_err());
    assert_eq!(t.db().count_unknown_attachments(&A.into()).unwrap(), 1);
    // It starts again (and finishes) once the server answers
    api.script(|s| s.list_attachments = None);
    sync.start_attachment_fill(&A.into());
    for _ in 0..400 {
        if !sync.attachment_filling.lock().unwrap().contains(A) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(t.db().count_unknown_attachments(&A.into()).unwrap(), 0);
    // Nothing left: it does not start
    sync.start_attachment_fill(&A.into());
    assert!(!sync.attachment_filling.lock().unwrap().contains(A));
}

#[tokio::test]
async fn opening_a_thread_fills_its_attachments_first() {
    let (t, api, sync) = sync_setup();
    t.db()
        .upsert_messages(&A.into(), &[ParsedMessage { attachments: None, ..in_thread("g1", "T", 1) }, unknown("elsewhere", 2), in_thread("g2", "T", 3)])
        .unwrap();
    api.script(|s| s.list_attachments = Some(Box::new(|ids: Vec<String>| Ok(ids.iter().map(|_| Some(vec![att("a.pdf", "application/pdf")])).collect()))));
    assert!(sync.ensure_bodies(&A.into(), &"T".into()).await.unwrap());
    assert_eq!(listed_ids(&api), vec![strings(&["g1"])]);
    assert_eq!(t.db().message_attachments(&A.into(), &"g1".into()).unwrap().len(), 1);
    // Known now: a second open asks for nothing
    assert!(!sync.ensure_bodies(&A.into(), &"T".into()).await.unwrap());
    assert_eq!(api.count("listAttachments"), 1);
}

#[tokio::test]
async fn a_stale_attachment_id_is_refreshed_and_tried_again() {
    let (t, api, sync) = sync_setup();
    let stale = Attachment { fetch_id: Some("old".into()), part_id: "0.1".into(), ..att("plan.pdf", "application/pdf") };
    t.db().upsert_messages(&A.into(), &[ParsedMessage { attachments: Some(vec![stale.clone()]), ..rec("g1") }]).unwrap();
    api.script(|s| {
        s.get_attachment = Some(Box::new(|(_, a): (String, Attachment)| match a.fetch_id.as_deref() {
            Some("new") => Ok(b"%PDF-1.7".to_vec()),
            _ => Err(GmailError::new(400, "Invalid attachment token")),
        }));
        s.list_attachments = Some(Box::new(|_| {
            Ok(vec![Some(vec![
                Attachment { part_id: "0.0".into(), fetch_id: Some("other".into()), ..att("other.png", "image/png") },
                Attachment { part_id: "0.1".into(), fetch_id: Some("new".into()), ..att("plan.pdf", "application/pdf") },
            ])])
        }));
    });
    let bytes = sync.fetch_attachment(&A.into(), &"g1".into(), &stale).await.unwrap();
    assert_eq!(bytes, b"%PDF-1.7");
    assert_eq!(api.called(), vec!["getAttachment", "listAttachments", "getAttachment"]);
    // The fresh ids are kept for next time
    let stored = t.db().message_attachments(&A.into(), &"g1".into()).unwrap();
    assert_eq!(stored.iter().map(|a| a.fetch_id.as_deref()).collect::<Vec<_>>(), vec![Some("other"), Some("new")]);
}

#[tokio::test]
async fn a_message_gone_from_the_server_says_so() {
    let (t, api, sync) = sync_setup();
    let a = att("plan.pdf", "application/pdf");
    t.db().upsert_messages(&A.into(), &[ParsedMessage { attachments: Some(vec![a.clone()]), ..rec("g1") }]).unwrap();
    api.script(|s| {
        s.get_attachment = reject(404, "Requested entity was not found.");
        s.list_attachments = Some(Box::new(|_| Ok(vec![None])));
    });
    let err = sync.fetch_attachment(&A.into(), &"g1".into(), &a).await.unwrap_err();
    assert_eq!(crate::attachments::error_text(&err), "It is no longer on the server.");
    // An attachment that vanished from a message that is still there
    api.script(|s| s.list_attachments = Some(Box::new(|_| Ok(vec![Some(vec![])]))));
    let err = sync.fetch_attachment(&A.into(), &"g1".into(), &a).await.unwrap_err();
    assert!(err.to_string().contains("no longer in the message"), "{err}");
}

#[tokio::test]
async fn transient_failures_are_not_mistaken_for_stale_ids() {
    let (_t, api, sync) = sync_setup();
    api.script(|s| s.get_attachment = reject(0, "error sending request"));
    let err = sync.fetch_attachment(&A.into(), &"g1".into(), &att("a.pdf", "application/pdf")).await.unwrap_err();
    assert_eq!(api.called(), vec!["getAttachment"]);
    assert_eq!(crate::attachments::error_text(&err), "Couldn't reach the mail server. Check your connection and try again.");
}

// ---------- engine ----------

#[test]
fn downloads_land_in_the_cache_once_and_are_reused() {
    let t = setup();
    let cache = t.dir.path().join("cache");
    let engine = Engine::build_with_attachment_dir(t.store.clone(), cache.clone());
    let api = FakeGmail::new();
    engine.sync_engine().apis.lock().unwrap().insert(A.into(), api.clone());
    let a = Attachment { idx: 0, ..att("../../escape.pdf", "application/pdf") };
    t.db().upsert_messages(&A.into(), &[ParsedMessage { attachments: Some(vec![a.clone()]), ..in_thread("g1", "T", 1) }]).unwrap();
    api.script(|s| s.get_attachment = Some(Box::new(|_| Ok(b"bytes of the pdf".to_vec()))));

    assert_eq!(engine.cached_attachment(&A.into(), &"g1".into(), &a), None);
    let path = engine.download_attachment(&A.into(), &"g1".into(), &a).unwrap();
    assert!(path.starts_with(&cache), "{}", path.display());
    assert_eq!(path.file_name().unwrap(), "escape.pdf");
    assert_eq!(std::fs::read(&path).unwrap(), b"bytes of the pdf");
    assert_eq!(engine.cached_attachment(&A.into(), &"g1".into(), &a), Some(path.clone()));
    assert_eq!(engine.download_attachment(&A.into(), &"g1".into(), &a).unwrap(), path);
    assert_eq!(api.count("getAttachment"), 1, "the second download reuses the file");

    // The thread comes back with its attachments
    let thread = engine.get_thread(&ThreadRef { account_id: A.into(), thread_key: "T".into() }).unwrap();
    assert_eq!(thread[0].attachments, vec![a.clone()]);

    // A failed download leaves nothing behind
    let b = Attachment { idx: 1, ..att("b.pdf", "application/pdf") };
    api.script(|s| s.get_attachment = reject(503, "backend error"));
    assert!(engine.download_attachment(&A.into(), &"g1".into(), &b).is_err());
    assert!(!engine.attachment_path(&A.into(), &"g1".into(), &b).exists());
}

/// A file that can't be read any more (moved, deleted) never costs the
/// message: a draft is saved without it, a send stays in Drafts, and the
/// error names the file
#[test]
fn a_file_that_cant_be_read_keeps_the_message() {
    let t = setup();
    let engine = Engine::build_with_attachment_dir(t.store.clone(), t.dir.path().join("cache"));
    let ok = t.dir.path().join("ok.txt");
    std::fs::write(&ok, b"fine").unwrap();
    let gone = OutgoingFile { filename: "gone.pdf".into(), path: t.dir.path().join("gone.pdf"), ..Default::default() };
    let files = vec![crate::outgoing::describe(&ok).unwrap(), gone];
    let hdr: MsgIdHeader = "<keep@flint.local>".into();
    let message = LocalMessageInput { message_id_hdr: Some(hdr.clone()), files, ..input(A) };

    let err = engine.queue_send(message.clone(), 0).unwrap_err().to_string();
    assert!(err.contains("“gone.pdf”") && err.contains("wasn't sent") && err.contains("Drafts"), "{err}");
    let local = t.db().get_local_message(&A.into(), &hdr).unwrap().expect("kept");
    assert_eq!(local.state, MessageState::Draft);
    assert_eq!(local.files.iter().map(|f| f.filename.as_str()).collect::<Vec<_>>(), ["ok.txt"]);
    assert_eq!(std::fs::read(&local.files[0].path).unwrap(), b"fine", "a copy Flint keeps");

    let err = engine.save_draft(message).unwrap_err().to_string();
    assert!(err.contains("“gone.pdf”") && err.contains("saved without it"), "{err}");
    assert_eq!(t.db().get_local_message(&A.into(), &hdr).unwrap().unwrap().files.len(), 1);
}

/// What a forward takes along: every file and in-body image, fetched if need
/// be, and all of them or an error
#[test]
fn a_messages_files_are_ready_to_go_out_again() {
    let t = setup();
    let engine = Engine::build_with_attachment_dir(t.store.clone(), t.dir.path().join("cache"));
    let api = FakeGmail::new();
    engine.sync_engine().apis.lock().unwrap().insert(A.into(), api.clone());
    let sheet = Attachment { idx: 0, ..att("sheet.csv", "text/csv") };
    let chart = Attachment { idx: 1, part_id: "2".into(), content_id: Some("chart@x".into()), inline: true, ..att("chart.png", "image/png") };
    let with = |a: Vec<Attachment>, id: &str| ParsedMessage { attachments: Some(a), ..in_thread(id, id, 1) };
    t.db().upsert_messages(&A.into(), &[with(vec![sheet, chart], "g1"), with(vec![], "g2")]).unwrap();
    let id_of = |key: &str| engine.get_thread(&ThreadRef { account_id: A.into(), thread_key: key.into() }).unwrap()[0].id;

    api.script(|s| s.get_attachment = reject(503, "backend error"));
    assert!(engine.message_files(id_of("g1")).is_err(), "never quietly without a file");
    api.script(|s| s.get_attachment = Some(Box::new(|_| Ok(b"bytes".to_vec()))));
    let files = engine.message_files(id_of("g1")).unwrap();
    let shown: Vec<_> = files.iter().map(|f| (f.filename.as_str(), f.size, f.content_id.as_deref())).collect();
    assert_eq!(shown, [("sheet.csv", 5, None), ("chart.png", 5, Some("chart@x"))]);
    assert!(files.iter().all(|f| std::fs::read(&f.path).unwrap() == b"bytes"));
    assert!(engine.message_files(id_of("g2")).unwrap().is_empty());

    // Forwarded, they are the new message's own; and it can be passed on in turn before it is sent
    let hdr = engine.save_draft(LocalMessageInput { files, ..input(A) }).unwrap();
    let draft = engine.store().message_by_hdr(&A.into(), &hdr).unwrap().unwrap();
    let again = engine.message_files(draft.id).unwrap();
    assert_eq!(again.iter().map(|f| f.content_id.as_deref()).collect::<Vec<_>>(), [None, Some("chart@x")]);
}
