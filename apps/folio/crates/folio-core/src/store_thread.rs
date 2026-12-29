//! The store on a thread of its own (VERIFY-M2 M-2): the UI sends what to remember and is
//! answered by a callback; it never waits on SQLite, which can wait seconds for another
//! process's lock. Place saves are coalesced (only the newest per document is written), and a
//! write that finds the store locked is tried again later. Quitting flushes with a deadline and
//! gives up past it.

use crate::store::{content_key, Bookmark, Chat, ChatHit, ChatId, ChatTurn, DocKey, DocState, OpenError, Recent, SavedSignature, Store, Thumb};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Something to remember, or to look up
pub enum Cmd {
    /// A document is opening: find it (or add it), answered by [`Reply::Opened`] with `id`
    Open { id: u64, path: PathBuf, title: String },
    Save { key: DocKey, state: DocState },
    Pages { key: DocKey, pages: u32 },
    /// The first page's picture; `make` runs here (it may scale a big page down)
    Thumb { key: DocKey, pages: u32, make: Box<dyn FnOnce() -> Option<Thumb> + Send> },
    /// [`Cmd::Save`] and [`Cmd::Thumb`] for the document asked for by `Open { id }`, for when
    /// the reader leaves it before the store has answered (the key isn't known yet); dropped if
    /// it couldn't be opened
    SaveOpened { id: u64, state: DocState },
    ThumbOpened { id: u64, pages: u32, make: Box<dyn FnOnce() -> Option<Thumb> + Send> },
    /// Answered by [`Reply::Recents`]
    Recents { limit: usize },
    Forget { key: DocKey },
    Bookmark { key: DocKey, page: u32, label: String, on: bool },
    Setting { name: String, value: String },
    /// Keep a chat's turn `n`. Its document by key, or before the store has answered for it,
    /// by the id it was asked for with (`open_id`)
    ChatTurn { chat: ChatId, doc: Option<DocKey>, open_id: u64, title: String, path: PathBuf, n: u32, turn: ChatTurn },
    /// Answered by [`Reply::Chats`] with `id`
    Chats { id: u64, query: String, limit: usize },
    /// Answered by [`Reply::Chat`]
    Chat { chat: ChatId },
    DeleteChat { chat: ChatId },
    /// The saved signatures: answered by [`Reply::Signatures`] (as are adding and deleting one)
    Signatures,
    AddSignature { kind: String, meta: String, png: Option<Vec<u8>>, w: f32, h: f32 },
    UseSignature { id: i64 },
    DeleteSignature { id: i64 },
    /// Answered on the channel once everything sent before it is written
    Flush(mpsc::Sender<()>),
}

#[derive(Debug)]
pub enum Reply {
    /// The store is open (or couldn't be: `failed`, and nothing is remembered this run)
    Ready { settings: HashMap<String, String>, set_aside: Option<PathBuf>, failed: Option<String> },
    Opened { id: u64, key: DocKey, state: Option<DocState>, bookmarks: Vec<Bookmark>, has_thumb: bool },
    /// Newest first, each with whether its file is still there
    Recents(Vec<(Recent, bool)>),
    /// The chats found for `Cmd::Chats { id, .. }`, newest first
    Chats { id: u64, hits: Vec<ChatHit> },
    /// A chat asked for (none: it's gone)
    Chat { id: ChatId, chat: Option<Chat> },
    /// The saved signatures, most recently used first
    Signatures(Vec<SavedSignature>),
}

/// What to do with a store that can't be read
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unreadable {
    /// Move it aside and start afresh
    SetAside,
    /// Leave it as it is: [`Reply::Ready`] then says it failed
    Leave,
}

pub struct StoreThread {
    tx: mpsc::Sender<Cmd>,
}

/// How long a write waits for another process's lock before it's put off
const BUSY: Duration = Duration::from_millis(200);
/// How soon put-off writes are tried again
const RETRY: Duration = Duration::from_secs(1);

fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

impl StoreThread {
    /// Start the thread on the store at `path` (opened there). `reply` is called on the thread.
    pub fn start(path: PathBuf, unreadable: Unreadable, reply: impl Fn(Reply) + Send + 'static) -> StoreThread {
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("folio-store".into())
            .spawn(move || run(&path, unreadable, rx, &reply))
            .expect("spawn the store thread");
        StoreThread { tx }
    }

    /// Never blocks
    pub fn send(&self, cmd: Cmd) {
        let _ = self.tx.send(cmd);
    }

    /// Wait at most `deadline` for everything sent so far to be written; false if it wasn't
    pub fn flush(&self, deadline: Duration) -> bool {
        let (tx, rx) = mpsc::channel();
        self.send(Cmd::Flush(tx));
        rx.recv_timeout(deadline).is_ok()
    }
}

fn run(path: &Path, unreadable: Unreadable, rx: mpsc::Receiver<Cmd>, reply: &dyn Fn(Reply)) {
    let mut store = match open(path, unreadable) {
        Ok(o) => {
            let settings = o.store.settings().unwrap_or_default();
            reply(Reply::Ready { settings, set_aside: o.set_aside, failed: None });
            o.store
        }
        Err(e) => {
            log::warn!("store at {}: {e}; Folio won't remember documents this time", path.display());
            reply(Reply::Ready { settings: HashMap::new(), set_aside: None, failed: Some(e.to_string()) });
            // Answer flushes; forget everything else
            for cmd in rx {
                if let Cmd::Flush(done) = cmd {
                    let _ = done.send(());
                }
            }
            return;
        }
    };
    store.set_busy_timeout(BUSY);
    // Writes put off by a lock, by kind and key: tried again before anything newer
    let mut later: Vec<Cmd> = Vec::new();
    // The documents asked for by id, once found
    let mut ids: HashMap<u64, DocKey> = HashMap::new();
    loop {
        let first = if later.is_empty() {
            match rx.recv() {
                Ok(c) => Some(c),
                Err(_) => return,
            }
        } else {
            match rx.recv_timeout(RETRY) {
                Ok(c) => Some(c),
                Err(mpsc::RecvTimeoutError::Timeout) => None,
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            }
        };
        let mut batch = std::mem::take(&mut later);
        batch.extend(first);
        batch.extend(rx.try_iter());
        for cmd in coalesce(batch) {
            let cmd = match cmd {
                Cmd::SaveOpened { id, state } => match ids.get(&id) {
                    Some(&key) => Cmd::Save { key, state },
                    None => continue,
                },
                Cmd::ThumbOpened { id, pages, make } => match ids.get(&id) {
                    Some(&key) => Cmd::Thumb { key, pages, make },
                    None => continue,
                },
                c => c,
            };
            // Once a write is put off, so is everything after it: order is kept, and a flush
            // isn't answered while something before it is unwritten
            if !later.is_empty() {
                later.push(cmd);
            } else if let Some(again) = apply(&mut store, cmd, &mut ids, reply) {
                later.push(again);
            }
        }
    }
}

/// Open the store, waiting out another process's lock (commands queue meanwhile; a flush at
/// quit has its own deadline)
fn open(path: &Path, unreadable: Unreadable) -> Result<crate::store::Opened, OpenError> {
    let mut wait = Duration::from_millis(250);
    loop {
        let opened = match unreadable {
            Unreadable::SetAside => Store::open_or_recover(path, now_ms()),
            Unreadable::Leave => Store::open(path).map(|store| crate::store::Opened { store, set_aside: None }),
        };
        match opened {
            Err(OpenError::Busy(e)) => {
                log::info!("store: {e}; trying again in {} ms", wait.as_millis());
                std::thread::sleep(wait);
                wait = (wait * 2).min(Duration::from_secs(4));
            }
            r => return r,
        }
    }
}

/// Only the newest place per document is worth writing; everything else stays, in order
pub fn coalesce(batch: Vec<Cmd>) -> Vec<Cmd> {
    let mut newest: HashMap<DocKey, usize> = HashMap::new();
    for (i, c) in batch.iter().enumerate() {
        if let Cmd::Save { key, .. } = c {
            newest.insert(*key, i);
        }
    }
    batch.into_iter().enumerate().filter(|(i, c)| !matches!(c, Cmd::Save { key, .. } if newest[key] != *i)).map(|(_, c)| c).collect()
}

fn is_busy(e: &kiln_sqlite::rusqlite::Error) -> bool {
    use kiln_sqlite::rusqlite::ErrorCode::{DatabaseBusy, DatabaseLocked};
    matches!(e.sqlite_error_code(), Some(DatabaseBusy | DatabaseLocked))
}

/// Do `cmd`; a write the store was too busy for comes back to be tried again
fn apply(store: &mut Store, cmd: Cmd, ids: &mut HashMap<u64, DocKey>, reply: &dyn Fn(Reply)) -> Option<Cmd> {
    let r = match &cmd {
        Cmd::Open { id, path, title } => {
            let found = content_key(path)
                .map_err(|e| e.to_string())
                .and_then(|hash| store.open_doc(&hash, path, title, now_ms(), |p| p.exists()).map_err(|e| e.to_string()));
            match found {
                Ok((key, state)) => {
                    ids.insert(*id, key);
                    let bookmarks = store.bookmarks(key).unwrap_or_default();
                    let has_thumb = store.has_thumb(key).unwrap_or(false);
                    reply(Reply::Opened { id: *id, key, state, bookmarks, has_thumb });
                }
                Err(e) => log::warn!("store: looking up {}: {e}", path.display()),
            }
            return None;
        }
        Cmd::Recents { limit } => {
            let list = store.recents(*limit).unwrap_or_default();
            reply(Reply::Recents(list.into_iter().map(|r| {
                let here = r.path.exists();
                (r, here)
            }).collect()));
            return None;
        }
        Cmd::Flush(done) => {
            let _ = done.send(());
            return None;
        }
        Cmd::Chats { id, query, limit } => {
            let hits = store.search_chats(query, *limit).unwrap_or_else(|e| {
                log::warn!("store: looking through the chats: {e}");
                Vec::new()
            });
            reply(Reply::Chats { id: *id, hits });
            return None;
        }
        Cmd::Chat { chat } => {
            let found = store.chat(*chat).unwrap_or_else(|e| {
                log::warn!("store: reading a chat: {e}");
                None
            });
            reply(Reply::Chat { id: *chat, chat: found });
            return None;
        }
        Cmd::ChatTurn { chat, doc, open_id, title, path, n, turn } => {
            let doc = doc.or_else(|| ids.get(open_id).copied());
            store.save_chat_turn(*chat, doc, title, path, *n, turn, now_ms())
        }
        Cmd::DeleteChat { chat } => store.delete_chat(*chat),
        Cmd::Signatures => {
            reply(Reply::Signatures(signatures(store)));
            return None;
        }
        Cmd::AddSignature { kind, meta, png, w, h } => store.add_signature(kind, meta, png.as_deref(), *w, *h, now_ms()).map(|_| {
            reply(Reply::Signatures(signatures(store)));
        }),
        Cmd::UseSignature { id } => store.use_signature(*id, now_ms()),
        Cmd::DeleteSignature { id } => store.delete_signature(*id).map(|_| {
            reply(Reply::Signatures(signatures(store)));
        }),
        Cmd::Save { key, state } => store.save_state(*key, state),
        Cmd::Pages { key, pages } => store.set_pages(*key, *pages),
        Cmd::Thumb { .. } => {
            let Cmd::Thumb { key, pages, make } = cmd else { unreachable!() };
            let t = make()?;
            let r = store.set_thumb(key, &t).and_then(|_| store.set_pages(key, pages));
            return match r {
                Err(e) if is_busy(&e) => Some(Cmd::Thumb { key, pages, make: Box::new(move || Some(t)) }),
                Err(e) => {
                    log::warn!("store: {e}");
                    None
                }
                Ok(()) => None,
            };
        }
        Cmd::Forget { key } => store.forget(*key),
        // (Resolved to Save and Thumb before they get here)
        Cmd::SaveOpened { .. } | Cmd::ThumbOpened { .. } => return None,
        Cmd::Bookmark { key, page, label, on } => store.set_bookmark(*key, *page, label, *on, now_ms()),
        Cmd::Setting { name, value } => store.set_setting(name, value),
    };
    match r {
        Err(e) if is_busy(&e) => Some(cmd),
        Err(e) => {
            log::warn!("store: {e}");
            None
        }
        Ok(()) => None,
    }
}

fn signatures(store: &Store) -> Vec<SavedSignature> {
    store.signatures().unwrap_or_else(|e| {
        log::warn!("store: reading the signatures: {e}");
        Vec::new()
    })
}

/// How long quitting waits for the last writes (a locked store: they're given up)
pub const QUIT_FLUSH: Duration = Duration::from_millis(50);

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use std::time::Instant;

    fn state(page: u32) -> DocState {
        DocState { page, frac: 0., sx: 0., mode: "width".into(), zoom: 1., panel: None, view: String::new() }
    }

    fn pdf(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
        let p = dir.join(name);
        std::fs::write(&p, bytes).unwrap();
        p
    }

    fn started(db: &Path) -> (StoreThread, Arc<Mutex<Vec<Reply>>>) {
        let got = Arc::new(Mutex::new(Vec::new()));
        let g = got.clone();
        let t = StoreThread::start(db.to_path_buf(), Unreadable::SetAside, move |r| g.lock().unwrap().push(r));
        (t, got)
    }

    fn opened(got: &Mutex<Vec<Reply>>, id: u64) -> Option<(DocKey, Option<DocState>)> {
        got.lock().unwrap().iter().find_map(|r| match r {
            Reply::Opened { id: i, key, state, .. } if *i == id => Some((*key, state.clone())),
            _ => None,
        })
    }

    #[test]
    fn places_are_coalesced_to_the_newest_per_document() {
        let batch = vec![
            Cmd::Save { key: 1, state: state(1) },
            Cmd::Save { key: 2, state: state(5) },
            Cmd::Pages { key: 1, pages: 9 },
            Cmd::Save { key: 1, state: state(2) },
            Cmd::Save { key: 1, state: state(3) },
        ];
        let out: Vec<String> = coalesce(batch)
            .iter()
            .map(|c| match c {
                Cmd::Save { key, state } => format!("save {key} {}", state.page),
                Cmd::Pages { key, pages } => format!("pages {key} {pages}"),
                _ => "?".into(),
            })
            .collect();
        assert_eq!(out, ["save 2 5", "pages 1 9", "save 1 3"]);
    }

    #[test]
    fn a_document_opened_is_answered_with_its_place() {
        let db = kiln_sqlite::testing::TempDb::new("folio.sqlite");
        let dir = db.path.parent().unwrap().to_path_buf();
        let a = pdf(&dir, "a.pdf", b"%PDF-1.4 a");
        let (t, got) = started(&db.path);
        t.send(Cmd::Open { id: 1, path: a.clone(), title: "a.pdf".into() });
        assert!(t.flush(Duration::from_secs(5)));
        let (key, st) = opened(&got, 1).unwrap();
        assert_eq!(st, None);
        for p in 0..50 {
            t.send(Cmd::Save { key, state: state(p) });
        }
        t.send(Cmd::Open { id: 2, path: a, title: "a.pdf".into() });
        assert!(t.flush(Duration::from_secs(5)));
        assert_eq!(opened(&got, 2), Some((key, Some(state(49)))));
        assert!(matches!(got.lock().unwrap()[0], Reply::Ready { failed: None, .. }));
    }

    /// A document left before the store answered (switching fast) still has its place, page
    /// count and picture remembered: they go by the id it was asked for with
    #[test]
    fn a_document_left_before_the_store_answered_is_still_remembered() {
        let db = kiln_sqlite::testing::TempDb::new("folio.sqlite");
        let dir = db.path.parent().unwrap().to_path_buf();
        let a = pdf(&dir, "a.pdf", b"%PDF-1.4 a");
        let (t, got) = started(&db.path);
        // All sent at once, before any answer
        t.send(Cmd::Open { id: 7, path: a.clone(), title: "a.pdf".into() });
        t.send(Cmd::SaveOpened { id: 7, state: state(12) });
        let thumb = Thumb { w: 1, h: 1, bgra: vec![1, 2, 3, 255] };
        t.send(Cmd::ThumbOpened { id: 7, pages: 40, make: Box::new(move || Some(thumb)) });
        // One never found is dropped
        t.send(Cmd::SaveOpened { id: 99, state: state(3) });
        t.send(Cmd::Open { id: 8, path: a, title: "a.pdf".into() });
        assert!(t.flush(Duration::from_secs(5)));
        let (key, st) = opened(&got, 8).unwrap();
        assert_eq!(st, Some(state(12)));
        let has = got.lock().unwrap().iter().any(|r| matches!(r, Reply::Opened { id: 8, has_thumb: true, .. }));
        assert!(has, "the picture was kept");
        t.send(Cmd::Recents { limit: 4 });
        assert!(t.flush(Duration::from_secs(5)));
        let pages = got.lock().unwrap().iter().find_map(|r| match r {
            Reply::Recents(list) => list.iter().find(|(r, _)| r.key == key).map(|(r, _)| r.pages),
            _ => None,
        });
        assert_eq!(pages, Some(40));
    }

    #[test]
    fn a_locked_store_never_holds_up_the_sender_and_a_flush_gives_up_on_time() {
        let db = kiln_sqlite::testing::TempDb::new("folio.sqlite");
        let dir = db.path.parent().unwrap().to_path_buf();
        let a = pdf(&dir, "a.pdf", b"%PDF-1.4 a");
        let (t, got) = started(&db.path);
        t.send(Cmd::Open { id: 1, path: a.clone(), title: "a.pdf".into() });
        assert!(t.flush(Duration::from_secs(5)));
        let (key, _) = opened(&got, 1).unwrap();

        // Another process takes the store (VERIFY-M2 M-2's repro)
        let holder = kiln_sqlite::rusqlite::Connection::open(&db.path).unwrap();
        holder.execute_batch("BEGIN EXCLUSIVE; CREATE TABLE other_process (a);").unwrap();
        let t0 = Instant::now();
        for p in 0..100 {
            t.send(Cmd::Save { key, state: state(p) });
            t.send(Cmd::Bookmark { key, page: 3, label: "x".into(), on: true });
        }
        assert!(t0.elapsed() < Duration::from_millis(20), "sending waited {:?}", t0.elapsed());
        let t1 = Instant::now();
        assert!(!t.flush(QUIT_FLUSH), "a locked store can't have been written");
        let waited = t1.elapsed();
        assert!(waited < QUIT_FLUSH + Duration::from_millis(20), "the flush waited {waited:?}");

        // The lock goes: what was put off is written
        holder.execute_batch("ROLLBACK").unwrap();
        assert!(t.flush(Duration::from_secs(10)));
        t.send(Cmd::Open { id: 2, path: a, title: "a.pdf".into() });
        assert!(t.flush(Duration::from_secs(5)));
        assert_eq!(opened(&got, 2), Some((key, Some(state(99)))));
        let marks = got.lock().unwrap().iter().find_map(|r| match r {
            Reply::Opened { id: 2, bookmarks, .. } => Some(bookmarks.len()),
            _ => None,
        });
        assert_eq!(marks, Some(1));
    }

    /// A turn kept before the store answered for its document still belongs to it; chats are
    /// looked through and read back on the thread
    #[test]
    fn a_chat_is_kept_and_found_through_the_thread() {
        let db = kiln_sqlite::testing::TempDb::new("folio.sqlite");
        let dir = db.path.parent().unwrap().to_path_buf();
        let a = pdf(&dir, "a.pdf", b"%PDF-1.4 a");
        let (t, got) = started(&db.path);
        let turn = ChatTurn { turn: crate::ai::openai::Turn { question: "Why?".into(), context: None, answer: "Because.".into() }, stopped: false, model: String::new() };
        t.send(Cmd::Open { id: 3, path: a.clone(), title: "A".into() });
        t.send(Cmd::ChatTurn { chat: 42, doc: None, open_id: 3, title: "A".into(), path: a.clone(), n: 0, turn: turn.clone() });
        t.send(Cmd::Chats { id: 1, query: "because".into(), limit: 10 });
        t.send(Cmd::Chat { chat: 42 });
        assert!(t.flush(Duration::from_secs(5)));
        let (key, _) = opened(&got, 3).unwrap();
        let g = got.lock().unwrap();
        let hits = g.iter().find_map(|r| match r {
            Reply::Chats { id: 1, hits } => Some(hits.clone()),
            _ => None,
        });
        assert_eq!(hits.map(|h| h.iter().map(|h| (h.id, h.doc)).collect::<Vec<_>>()), Some(vec![(42, Some(key))]));
        let chat = g.iter().find_map(|r| match r {
            Reply::Chat { id: 42, chat } => chat.clone(),
            _ => None,
        });
        assert_eq!(chat.map(|c| (c.path, c.turns)), Some((a, vec![turn])));
    }

    #[test]
    fn an_unreadable_store_is_replaced_and_said_so() {
        let db = kiln_sqlite::testing::TempDb::new("folio.sqlite");
        std::fs::write(&db.path, vec![0x5a; 4096]).unwrap();
        let (t, got) = started(&db.path);
        assert!(t.flush(Duration::from_secs(5)));
        let g = got.lock().unwrap();
        match &g[0] {
            Reply::Ready { set_aside: Some(p), failed: None, .. } => assert!(p.exists()),
            r => panic!("{r:?}"),
        }
    }

    #[test]
    fn an_unreadable_store_can_be_left_as_it_is() {
        let db = kiln_sqlite::testing::TempDb::new("folio.sqlite");
        std::fs::write(&db.path, vec![0x5a; 4096]).unwrap();
        let (tx, rx) = mpsc::channel();
        let t = StoreThread::start(db.path.clone(), Unreadable::Leave, move |r| tx.send(r).unwrap());
        assert!(t.flush(Duration::from_secs(5)));
        assert!(matches!(rx.recv().unwrap(), Reply::Ready { set_aside: None, failed: Some(_), .. }));
        assert_eq!(std::fs::read(&db.path).unwrap(), vec![0x5a; 4096]);
    }
}
