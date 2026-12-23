//! IMAP accounts end to end against a real local IMAP + SMTP server.
//! Skipped unless `FLINT_IMAP_TEST=host:imap_port:smtp_port` is set, e.g.
//!
//! ```sh
//! docker run -d --rm --name flint-greenmail \
//!   -e GREENMAIL_OPTS='-Dgreenmail.setup.test.smtp -Dgreenmail.setup.test.imap -Dgreenmail.hostname=0.0.0.0 -Dgreenmail.auth.disabled -Dgreenmail.users.login=email' \
//!   -p 127.0.0.1:3025:3025 -p 127.0.0.1:3143:3143 greenmail/standalone:2.1.3
//! FLINT_IMAP_TEST=127.0.0.1:3143:3025 cargo test -p flint-core imap_live -- --nocapture
//! ```
//!
//! Every run uses fresh synthetic addresses, so runs don't see each other's mail.

use super::*;
use crate::imap::conn::{self, Conn};
use crate::imap::{smtp, ImapConfig, Security};
use crate::sync::NewImapAccount;
use crate::Engine;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

const PASSWORD: &str = "test-password";

fn server() -> Option<(String, u16, u16)> {
    let spec = std::env::var("FLINT_IMAP_TEST").ok()?;
    let p: Vec<&str> = spec.split(':').collect();
    match p[..] {
        [h, i, s] => Some((h.to_string(), i.parse().ok()?, s.parse().ok()?)),
        _ => None,
    }
}

fn config(email: &str, (host, imap, smtp): &(String, u16, u16), saves_sent: bool) -> ImapConfig {
    ImapConfig {
        provider: Provider::Imap,
        email: email.into(),
        imap_host: host.clone(),
        imap_port: *imap,
        imap_security: Security::Plain,
        imap_username: email.into(),
        smtp_host: host.clone(),
        smtp_port: *smtp,
        smtp_security: Security::Plain,
        smtp_username: email.into(),
        server_may_save_sent: saves_sent,
    }
}

fn mb(addr: &str) -> Mailbox {
    Mailbox { name: None, address: addr.into() }
}

/// Mailbox → (Message-ID, flags) for everything on the server
async fn server_state(c: &mut Conn) -> BTreeMap<String, Vec<(String, Vec<String>)>> {
    let mut out = BTreeMap::new();
    for m in c.list().await.unwrap() {
        if m.no_select {
            continue;
        }
        let st = c.status(&m.name).await.unwrap();
        let mut rows = Vec::new();
        if st.exists > 0 {
            c.select(&m.name).await.unwrap();
            for f in c.uid_fetch("1:*", "(UID FLAGS BODY.PEEK[HEADER.FIELDS (MESSAGE-ID)])").await.unwrap() {
                let info = crate::imap::parse::parse_header_block(f.header().unwrap_or_default());
                let mut flags: Vec<String> = f.flags().map(|fl| format!("{fl:?}")).collect();
                flags.sort();
                rows.push((info.message_id.unwrap_or_default(), flags));
            }
        }
        rows.sort();
        out.insert(m.name.clone(), rows);
    }
    out
}

fn wait_until(what: &str, secs: u64, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(secs), "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn messages(t: &TestDb, account: &str) -> Vec<WireMessage> {
    t.db().query_window(10_000).unwrap().into_iter().filter(|m| m.account_id == account).collect()
}

fn by_hdr<'a>(ms: &'a [WireMessage], hdr: &str) -> &'a WireMessage {
    ms.iter().find(|m| m.message_id_hdr.as_deref() == Some(hdr)).unwrap_or_else(|| panic!("no message {hdr}"))
}

fn raw_mail(from: &str, to: &str, mid: &str, subject: &str, extra_headers: &str, body: &str) -> Vec<u8> {
    format!(
        "From: Friend <{from}>\r\nTo: {to}\r\nSubject: {subject}\r\nMessage-ID: {mid}\r\nDate: Tue, 14 Nov 2023 22:13:20 +0000\r\nMIME-Version: 1.0\r\n{extra_headers}\r\n{body}"
    )
    .into_bytes()
}

#[test]
fn imap_live_add_backfill_act_send_and_delta() {
    let Some(srv) = server() else {
        eprintln!("FLINT_IMAP_TEST not set; skipping the live IMAP test");
        return;
    };
    let run = &uuid::Uuid::new_v4().to_string()[..8];
    let me = format!("me-{run}@example.com");
    let friend = format!("friend-{run}@example.com");
    let hidden = format!("hidden-{run}@example.com");
    let my_cfg = config(&me, &srv, true);
    let friend_cfg = config(&friend, &srv, false);
    let t = fresh();
    let engine = Engine::build_with_attachment_dir(t.store.clone(), t.dir.path().join("attachments"));
    let rt = || engine.inner.rt();

    // ---- mail waiting before the account is added ----
    let deliver = |raw: Vec<u8>| rt().block_on(smtp::send(&friend_cfg, PASSWORD, std::slice::from_ref(&me), &raw)).unwrap();
    deliver(raw_mail(&friend, &me, "<root@test>", "Plans", "Content-Type: text/plain; charset=utf-8\r\n", "Lunch on Friday?\r\n"));
    deliver(raw_mail(
        &friend,
        &me,
        "<news@test>",
        "Weekly digest",
        "List-Unsubscribe: <mailto:unsub@example.com>\r\nContent-Type: text/html; charset=utf-8\r\n",
        "<h1>Digest</h1><p>Five things this week</p>\r\n",
    ));
    deliver(raw_mail(
        &friend,
        &me,
        "<reply1@test>",
        "Re: Plans",
        "In-Reply-To: <root@test>\r\nReferences: <root@test>\r\nContent-Type: text/plain\r\n",
        "Or Saturday.\r\n",
    ));
    // Over the whole-message limit: only its text part may be downloaded
    let attachment = "QUJD".repeat(400_000);
    deliver(raw_mail(
        &friend,
        &me,
        "<big@test>",
        "Slides",
        "Content-Type: multipart/mixed; boundary=XX\r\n",
        &format!(
            "--XX\r\nContent-Type: text/plain; charset=iso-8859-1\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\nHere are the slides, gr=FC=DFe.\r\n--XX\r\nContent-Type: application/pdf; name=deck.pdf\r\nContent-Disposition: attachment; filename=deck.pdf\r\nContent-Transfer-Encoding: base64\r\n\r\n{attachment}\r\n--XX--\r\n"
        ),
    ));

    // A file, a text file with an RFC 2231 name, and an image the HTML shows inline
    let (pdf, png) = files();
    deliver(raw_mail(&friend, &me, "<files@test>", "Report", "Content-Type: multipart/mixed; boundary=MIX\r\n", &with_files(&pdf, &png)));

    // ---- a wrong login is refused before anything is saved (any login works on
    // GreenMail with auth disabled, so point at a closed port instead) ----
    let mut dead = my_cfg.clone();
    dead.imap_port = 1;
    let err = engine
        .add_imap_account(NewImapAccount { email: me.clone(), password: PASSWORD.into(), name: None, config: Some(dead) })
        .unwrap_err();
    assert!(format!("{err:#}").starts_with("Couldn't reach 127.0.0.1."), "{err:#}");
    assert!(t.db().list_accounts().unwrap().is_empty());

    // ---- add + backfill ----
    let account = engine
        .add_imap_account(NewImapAccount { email: me.clone(), password: PASSWORD.into(), name: Some("Me".into()), config: Some(my_cfg.clone()) })
        .unwrap();
    assert_eq!(account.provider, Provider::Imap);
    assert_eq!(account.name, "Me");
    let id = account.id.clone();
    // The password is stored sealed, not in the config
    assert!(!t.db().imap_config(&id).unwrap().unwrap().contains(PASSWORD));
    wait_until("backfill", 60, || {
        let s = t.db().get_backfill_state(&id).unwrap().unwrap();
        s.done && t.db().count_missing_bodies(&id).unwrap() == 0 && t.db().count_messages(&id).unwrap() == 5
    });
    let ms = messages(&t, &id);
    let root = by_hdr(&ms, "<root@test>");
    let reply = by_hdr(&ms, "<reply1@test>");
    let news = by_hdr(&ms, "<news@test>");
    let big = by_hdr(&ms, "<big@test>");
    assert_eq!(root.thread_key, reply.thread_key, "replies thread with their root");
    assert_ne!(root.thread_key, news.thread_key);
    assert_eq!((root.folder, root.seen, root.category), (Folder::Inbox, false, Category::People));
    assert_eq!(root.body_text.trim(), "Lunch on Friday?");
    assert_eq!(root.snippet, "Lunch on Friday?");
    assert_eq!(root.from, Mailbox { name: Some("Friend".into()), address: friend.clone() });
    assert_eq!(news.category, Category::Notifications);
    assert_eq!(news.body_text, "Digest\nFive things this week");
    assert!(news.body_html.as_deref().unwrap().contains("<h1>Digest</h1>"));
    assert_eq!(big.body_text.trim(), "Here are the slides, grüße.");

    // ---- attachments: recorded from BODYSTRUCTURE, downloaded on demand ----
    let wire = |m: &WireMessage| t.db().get_message_wire(&id, &RemoteId::from(m.gmail_id.as_deref().unwrap())).unwrap().unwrap();
    let big_files = wire(big);
    assert_eq!(big_files.file_attachments().map(|a| a.filename.as_str()).collect::<Vec<_>>(), vec!["deck.pdf"]);
    assert!(wire(root).attachments_known() && wire(root).attachments.is_empty());
    let files_msg = wire(by_hdr(&ms, "<files@test>"));
    assert!(files_msg.body_html.as_deref().unwrap().contains("cid:chart@test"));
    let summary: Vec<(&str, &str, &str, bool, Option<&str>)> = files_msg
        .attachments
        .iter()
        .map(|a| (a.part_id.as_str(), a.filename.as_str(), a.mime_type.as_str(), a.inline, a.content_id.as_deref()))
        .collect();
    assert_eq!(
        summary,
        vec![
            ("1.2", "chart.png", "image/png", true, Some("chart@test")),
            ("2", "report.pdf", "application/pdf", false, None),
            ("3", "résumé.txt", "text/plain", false, None),
        ]
    );
    let gid = files_msg.gmail_id.clone().unwrap();
    let report = &files_msg.attachments[1];
    assert!(report.size.abs_diff(pdf.len() as u64) < 64, "size estimate {} for {} bytes", report.size, pdf.len());
    let path = engine.download_attachment(&id, &gid, report).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), pdf, "the PDF comes back byte for byte");
    assert_eq!(path.file_name().unwrap(), "report.pdf");
    let notes = engine.download_attachment(&id, &gid, &files_msg.attachments[2]).unwrap();
    assert_eq!(std::fs::read_to_string(notes).unwrap(), "Ünïcödé notes, quoted-printable.");
    let chart = crate::attachments::find_by_cid(&files_msg.attachments, "cid:chart@test").expect("the cid resolves");
    assert_eq!(std::fs::read(engine.download_attachment(&id, &gid, chart).unwrap()).unwrap(), png);
    // The background fill reads the same from BODYSTRUCTURE alone
    rusqlite::Connection::open(t.path()).unwrap().execute("UPDATE messages SET att_count = NULL", []).unwrap();
    assert_eq!(t.db().count_unknown_attachments(&id).unwrap(), 5);
    rt().block_on(engine.sync_engine().attachment_fill_loop(&id)).unwrap();
    assert_eq!(t.db().count_unknown_attachments(&id).unwrap(), 0);
    assert_eq!(wire(&files_msg).attachments, files_msg.attachments);

    // ---- read, flag, archive (MOVE), trash (COPY fallback) ----
    let thread = |m: &WireMessage| ThreadRef { account_id: id.clone(), thread_key: m.thread_key.clone() };
    let drain = || rt().block_on(engine.inner.outbox.drain()).unwrap();
    engine.thread_action(&[thread(root)], ThreadAction::MarkSeen).unwrap();
    engine.thread_action(&[thread(news)], ThreadAction::ToggleFlagged).unwrap();
    engine.thread_action(&[thread(news)], ThreadAction::Archive).unwrap();
    drain();
    crate::imap::NO_MOVE.store(true, std::sync::atomic::Ordering::Relaxed);
    engine.thread_action(&[thread(big)], ThreadAction::Trash).unwrap();
    drain();
    crate::imap::NO_MOVE.store(false, std::sync::atomic::Ordering::Relaxed);
    assert!(engine.list_outbox().unwrap().is_empty(), "{:?}", engine.list_outbox().unwrap());
    let mut probe = rt().block_on(conn::connect(&my_cfg, &me, PASSWORD)).unwrap();
    let state = rt().block_on(server_state(&mut probe));
    let ids_in = |mbox: &str| state.get(mbox).map(|v| v.iter().map(|(m, _)| m.clone()).collect::<Vec<_>>()).unwrap_or_default();
    assert_eq!(ids_in("INBOX"), vec!["<files@test>", "<reply1@test>", "<root@test>"]);
    assert_eq!(ids_in("Archive"), vec!["<news@test>"]);
    assert_eq!(ids_in("Deleted Messages"), vec!["<big@test>"]);
    let flags_of = |mbox: &str, hdr: &str| state[mbox].iter().find(|(m, _)| m == hdr).unwrap().1.clone();
    assert!(flags_of("INBOX", "<root@test>").contains(&"Seen".to_string()));
    assert!(flags_of("Archive", "<news@test>").contains(&"Flagged".to_string()));
    // Our own moves are already in the map: a delta finds nothing to change
    rt().block_on(engine.sync_engine().delta_inner(&id)).unwrap();
    let ms = messages(&t, &id);
    assert_eq!(by_hdr(&ms, "<news@test>").folder, Folder::Archive);
    assert!(by_hdr(&ms, "<news@test>").flagged);
    assert_eq!(by_hdr(&ms, "<big@test>").folder, Folder::Trash);
    assert!(by_hdr(&ms, "<root@test>").seen);
    // ...and back to the inbox
    engine.thread_action(&[thread(by_hdr(&ms, "<news@test>"))], ThreadAction::Inbox).unwrap();
    drain();

    // ---- drafts: saved, replaced, deleted ----
    let draft_input = |text: &str, hdr: Option<MsgIdHeader>| LocalMessageInput {
        account_id: id.clone(),
        message_id_hdr: hdr,
        to: vec![mb(&friend)],
        cc: vec![],
        bcc: vec![],
        subject: "Draft".into(),
        text: text.into(),
        html: None,
        source: None,
        in_reply_to: None,
        references: vec![],
        thread_id: None,
        category: None,
        files: vec![],
    };
    let hdr = engine.save_draft(draft_input("first", None)).unwrap();
    drain();
    engine.save_draft(draft_input("second", Some(hdr.clone()))).unwrap();
    drain();
    let state = rt().block_on(server_state(&mut probe));
    assert_eq!(state["Drafts"].len(), 1, "an updated draft replaces the old version: {state:?}");
    assert!(state["Drafts"][0].1.contains(&"Draft".to_string()));
    engine.delete_local(&id, &hdr).unwrap();
    drain();
    let state = rt().block_on(server_state(&mut probe));
    assert!(state["Drafts"].is_empty(), "{state:?}");

    // ---- send a reply: SMTP out, copy in Sent, threaded, parent answered ----
    let ms = messages(&t, &id);
    let root = by_hdr(&ms, "<root@test>").clone();
    // Written as a draft first (pushed to Drafts), then sent from it
    let reply_input = |hdr: Option<MsgIdHeader>| LocalMessageInput {
        account_id: id.clone(),
        message_id_hdr: hdr,
        to: vec![mb(&friend)],
        cc: vec![],
        bcc: vec![mb(&hidden)],
        subject: "Re: Plans".into(),
        text: "Friday works.".into(),
        html: Some("<p>Friday works.</p>".into()),
        source: None,
        in_reply_to: Some("<root@test>".into()),
        references: vec!["<root@test>".into()],
        thread_id: root.thread_id.clone(),
        category: None,
        files: vec![],
    };
    let draft_hdr = engine.save_draft(reply_input(None)).unwrap();
    drain();
    assert_eq!(rt().block_on(server_state(&mut probe))["Drafts"].len(), 1);
    let sent_hdr = engine.queue_send(reply_input(Some(draft_hdr.clone())), T0).unwrap();
    assert_eq!(sent_hdr, draft_hdr);
    drain();
    let ms = messages(&t, &id);
    let sent = by_hdr(&ms, &sent_hdr);
    assert_eq!(sent.state, MessageState::Synced, "{:?}", sent.send_error);
    assert_eq!(sent.folder, Folder::Sent);
    assert_eq!(sent.thread_key, root.thread_key, "the reply joins the conversation");
    let state = rt().block_on(server_state(&mut probe));
    assert_eq!(ids_in_state(&state, "Sent Messages"), vec![sent_hdr.to_string()]);
    assert!(flags_of_state(&state, "INBOX", "<root@test>").contains(&"Answered".to_string()));
    assert!(state["Drafts"].is_empty(), "the draft it was sent from is gone: {state:?}");
    let mut friend_probe = rt().block_on(conn::connect(&friend_cfg, &friend, PASSWORD)).unwrap();
    let friend_state = rt().block_on(server_state(&mut friend_probe));
    assert_eq!(ids_in_state(&friend_state, "INBOX"), vec![sent_hdr.to_string()]);
    // The blind copy arrived, and only the user's own message says so
    assert_eq!(sent.bcc, vec![mb(&hidden)]);
    let mut hidden_probe = rt().block_on(conn::connect(&config(&hidden, &srv, false), &hidden, PASSWORD)).unwrap();
    assert_eq!(ids_in_state(&rt().block_on(server_state(&mut hidden_probe)), "INBOX"), vec![sent_hdr.to_string()]);
    let received = rt().block_on(async {
        friend_probe.select("INBOX").await.unwrap();
        friend_probe.uid_fetch("1:*", "(UID BODY.PEEK[HEADER])").await.unwrap()
    });
    let header = String::from_utf8_lossy(received[0].header().unwrap_or_default()).into_owned();
    assert!(header.contains("Subject") && !header.to_lowercase().contains("bcc") && !header.contains(&hidden), "{header}");

    // ---- changes made elsewhere arrive with the next delta ----
    deliver(raw_mail(
        &friend,
        &me,
        "<reply2@test>",
        "Re: Plans",
        "In-Reply-To: <reply1@test>\r\nReferences: <root@test> <reply1@test>\r\nContent-Type: text/plain\r\n",
        "See you then.\r\n",
    ));
    rt().block_on(async {
        // Another client flags the root and deletes the digest for good
        probe.select("INBOX").await.unwrap();
        let root_uid = probe.uid_search("HEADER Message-ID \"<root@test>\"").await.unwrap();
        probe.uid_store(&crate::imap::uid_set(&root_uid), "+FLAGS (\\Flagged)").await.unwrap();
        let news_uid = probe.uid_search("HEADER Message-ID \"<news@test>\"").await.unwrap();
        probe.delete_uids(&crate::imap::uid_set(&news_uid)).await.unwrap();
        // ...and files the first reply away
        let reply_uid = probe.uid_search("HEADER Message-ID \"<reply1@test>\"").await.unwrap();
        probe.uid_move(&crate::imap::uid_set(&reply_uid), "Archive").await.unwrap();
    });
    rt().block_on(engine.sync_engine().delta_inner(&id)).unwrap();
    let ms = messages(&t, &id);
    let fresh_reply = by_hdr(&ms, "<reply2@test>");
    assert_eq!(fresh_reply.thread_key, root.thread_key);
    assert_eq!(fresh_reply.body_text.trim(), "See you then.");
    assert_eq!(fresh_reply.folder, Folder::Inbox);
    assert!(by_hdr(&ms, "<root@test>").flagged);
    assert!(ms.iter().all(|m| m.message_id_hdr.as_deref() != Some("<news@test>")), "deleted elsewhere");
    assert_eq!(by_hdr(&ms, "<reply1@test>").folder, Folder::Archive);
    // A second delta with nothing new changes nothing
    let before = messages(&t, &id);
    rt().block_on(engine.sync_engine().delta_inner(&id)).unwrap();
    assert_eq!(messages(&t, &id), before);

    // ---- removing the account forgets its map too ----
    engine.remove_account(&id).unwrap();
    assert!(t.db().imap_mailboxes(&id).unwrap().is_empty());
    assert!(t.db().imap_config(&id).unwrap().is_none());
}

#[test]
fn imap_live_search_finds_mail_the_store_does_not_hold() {
    let Some(srv) = server() else {
        eprintln!("FLINT_IMAP_TEST not set; skipping the live IMAP search test");
        return;
    };
    let run = &uuid::Uuid::new_v4().to_string()[..8];
    let me = format!("me-{run}@example.com");
    let friend = format!("friend-{run}@example.com");
    let my_cfg = config(&me, &srv, true);
    let friend_cfg = config(&friend, &srv, false);
    let t = fresh();
    let engine = Engine::build_with_attachment_dir(t.store.clone(), t.dir.path().join("attachments"));
    let rt = || engine.inner.rt();
    let deliver = |raw: Vec<u8>| rt().block_on(smtp::send(&friend_cfg, PASSWORD, std::slice::from_ref(&me), &raw)).unwrap();
    let plain = "Content-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: quoted-printable\r\n";
    let mail = [
        ("<z1@test>", "Airships", "The zeppelin leaves at noon.\r\n"),
        ("<z2@test>", "Say \"hi\" \\ now", "Nothing to see.\r\n"),
        ("<z3@test>", "Dinner", "At the caf=C3=A9, r=C3=A9serv=C3=A9.\r\n"),
        ("<z4@test>", "Other", "No match in here.\r\n"),
    ];
    for (mid, subject, body) in mail {
        deliver(raw_mail(&friend, &me, mid, subject, plain, body));
    }
    let (pdf, png) = files();
    deliver(raw_mail(&friend, &me, "<z5@test>", "Report", "Content-Type: multipart/mixed; boundary=MIX\r\n", &with_files(&pdf, &png)));
    let account = engine
        .add_imap_account(NewImapAccount { email: me.clone(), password: PASSWORD.into(), name: None, config: Some(my_cfg) })
        .unwrap();
    let id = account.id.clone();
    let settled = |n: u32| {
        wait_until("bodies", 60, || {
            let s = t.db().get_backfill_state(&id).unwrap().unwrap();
            s.done && t.db().count_missing_bodies(&id).unwrap() == 0 && t.db().count_messages(&id).unwrap() == n
        })
    };
    settled(5);

    // Forget each on this side, then find it again by asking the server
    let key_of = |mid: &str| by_hdr(&messages(&t, &id), mid).gmail_id.clone().unwrap();
    let shown = |q: &str, hits: &[MessageId]| -> Vec<String> {
        let view = ThreadListView::Search(Arc::new(SearchView { query: q.into(), server_hits: hits.to_vec() }));
        let page = t.store.list_threads(&ThreadQuery { account_id: None, view, cursor: None, limit: 50 }).unwrap();
        let mut v: Vec<String> = page.threads.iter().map(|t| t.subject.clone()).collect();
        v.sort();
        v
    };
    for (query, mid, subject) in [
        ("zeppelin", "<z1@test>", "Airships"),
        ("subject:airships from:friend -in:trash", "<z1@test>", "Airships"),
        // Quotes and a backslash inside the string, and a refused breakout
        (r"subject:\", "<z2@test>", "Say \"hi\" \\ now"),
        // Sent as UTF-8 literals, two of them in one search
        ("café réservé", "<z3@test>", "Dinner"),
        ("filename:report has:attachment", "<z5@test>", "Report"),
        ("in:inbox is:unread after:2020/01/01 noon", "<z1@test>", "Airships"),
    ] {
        let all = shown("in:anywhere", &[]).len();
        t.db().delete_message(&id, &key_of(mid)).unwrap();
        assert_eq!(shown("in:anywhere", &[]).len(), all - 1);
        let r = engine.search_servers(query, None, None).unwrap();
        assert_eq!((r.failed, r.next.len()), (0, 0), "{query:?}");
        let found = shown(query, &r.hits);
        if query.starts_with(r"subject:\") {
            // Only punctuation: text to look for, and there is none
            assert!(found.is_empty());
            engine.search_servers("subject:\"hi\" now", None, None).unwrap();
            engine.search_servers("in:inbox", None, None).unwrap();
        } else {
            assert_eq!(found, [subject], "{query:?}");
        }
        settled(5);
    }
    // Nothing there is nothing, and not an error
    let r = engine.search_servers("in:sent zeppelin", None, None).unwrap();
    assert_eq!((r.failed, r.hits.len()), (0, 0));
    engine.remove_account(&id).unwrap();
}

/// A synthetic PDF and PNG (bytes that exercise base64: every value, odd length)
fn files() -> (Vec<u8>, Vec<u8>) {
    let mut pdf = b"%PDF-1.4\n".to_vec();
    pdf.extend((0..5000u32).map(|i| (i * 7 % 256) as u8));
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    png.extend((0..=255u8).rev());
    (pdf, png)
}

fn base64_lines(bytes: &[u8]) -> String {
    use base64::Engine as _;
    let b = base64::engine::general_purpose::STANDARD.encode(bytes);
    b.as_bytes().chunks(76).map(|l| format!("{}\r\n", String::from_utf8_lossy(l))).collect()
}

fn with_files(pdf: &[u8], png: &[u8]) -> String {
    format!(
        "--MIX\r\nContent-Type: multipart/related; boundary=REL\r\n\r\n\
--REL\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<p>The chart: <img src=\"cid:chart@test\"></p>\r\n\
--REL\r\nContent-Type: image/png\r\nContent-ID: <chart@test>\r\nContent-Disposition: inline; filename=chart.png\r\nContent-Transfer-Encoding: base64\r\n\r\n{}\
--REL--\r\n\
--MIX\r\nContent-Type: application/pdf; name=\"report.pdf\"\r\nContent-Disposition: attachment; filename=\"report.pdf\"\r\nContent-Transfer-Encoding: base64\r\n\r\n{}\
--MIX\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Disposition: attachment; filename*=utf-8''r%C3%A9sum%C3%A9.txt\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\n=C3=9Cn=C3=AFc=C3=B6d=C3=A9 notes, quoted-printable.\r\n\
--MIX--\r\n",
        base64_lines(png),
        base64_lines(pdf)
    )
}

fn ids_in_state(state: &BTreeMap<String, Vec<(String, Vec<String>)>>, mbox: &str) -> Vec<String> {
    state.get(mbox).map(|v| v.iter().map(|(m, _)| m.clone()).collect()).unwrap_or_default()
}

fn flags_of_state(state: &BTreeMap<String, Vec<(String, Vec<String>)>>, mbox: &str, hdr: &str) -> Vec<String> {
    state[mbox].iter().find(|(m, _)| m == hdr).map(|(_, f)| f.clone()).unwrap_or_default()
}
