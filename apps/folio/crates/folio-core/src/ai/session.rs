//! One question, from asking to the last word, on a background thread: send the document the
//! best way that works (its uploaded copy's id, uploaded now if there is none; the text of the
//! pages around the selection when the file is over the limit or the upload fails for a reason
//! other than the account), stream the answer, and upload again once if OpenAI has lost the
//! copy it had.

use super::net::{Api, End, Failure};
use super::openai::{self, AskError, Doc, Event, Turn};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

/// The longest answer kept (characters): far past any real answer, and short enough that the
/// panel lays it out without a stall (VERIFY-M4 L-6)
pub const MAX_ANSWER: usize = 60_000;

/// Everything a question needs (built on the UI thread; nothing is sent until [`run`])
pub struct Job {
    /// Where calls go, or why they may not (`net::base`)
    pub base: Result<String, String>,
    pub key: String,
    pub model: String,
    pub pdf: PathBuf,
    pub title: String,
    pub page_count: usize,
    /// The thread so far, the last being the question to answer
    pub turns: Vec<Turn>,
    /// An uploaded copy from earlier (for this document and this key)
    pub file_id: Option<String>,
    /// The text of the pages around the selection (1-based), in case the file can't go
    pub pages: Vec<(usize, String)>,
}

/// How the document went
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Sent {
    File,
    /// Its text, because the file is over OpenAI's size limit (bytes)
    TextTooLarge(u64),
    /// Its text, because the whole document was more than the model can read at once
    TextTooLong,
    /// Its text, because the upload failed (why, in a few words)
    TextUploadFailed(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Update {
    Uploading,
    /// A new copy: remember it for the next question (id, expiry in Unix seconds)
    Uploaded(String, Option<u64>),
    Sending(Sent),
    Delta(String),
    Done,
    Cancelled,
    Failed(AskError),
}

/// Answer the last turn of `job`, reporting as it goes
pub fn run(job: Job, cancel: &AtomicBool, mut send: impl FnMut(Update)) {
    let api = Api::new(job.base.clone(), job.key.clone());
    run_with(&api, job, cancel, &mut send)
}

/// [`run`] with a given [`Api`] (tests set its limits)
pub fn run_with(api: &Api, job: Job, cancel: &AtomicBool, send: &mut dyn FnMut(Update)) {
    let cancelled = || cancel.load(Ordering::Relaxed);
    let size = std::fs::metadata(&job.pdf).map(|m| m.len()).unwrap_or(0);
    let text = || Doc::Text { pages: job.pages.clone(), of: job.page_count };
    let filename = job.pdf.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "document.pdf".into());
    let upload = |send: &mut dyn FnMut(Update)| -> Result<Doc, Failure> {
        send(Update::Uploading);
        match api.upload(&job.pdf, &filename, cancel) {
            Ok((id, expires)) => {
                send(Update::Uploaded(id.clone(), expires));
                send(Update::Sending(Sent::File));
                Ok(Doc::File { id })
            }
            // Stopped: the loop below says so
            Err(_) if cancelled() => Ok(text()),
            // These would fail the question too: say so instead of sending less
            Err(
                e @ (AskError::BadKey
                | AskError::Quota
                | AskError::Region
                | AskError::Offline
                | AskError::RateLimit { .. }
                | AskError::TooSlow { .. }
                | AskError::NotAllowed(_)
                | AskError::Locked),
            ) => Err(Failure::Ask(e)),
            Err(e) => {
                log::info!("ask: the upload failed ({e:?}); sending the pages' text");
                send(Update::Sending(Sent::TextUploadFailed(
                    match e {
                        AskError::TooLarge => "OpenAI turned it down as too large",
                        AskError::Busy { .. } => "OpenAI was busy",
                        _ => "the upload failed",
                    }
                    .to_string(),
                )));
                Ok(text())
            }
        }
    };
    // A cached copy may be gone: one upload more is allowed
    let mut may_reupload = true;
    let mut doc = if size >= openai::MAX_FILE {
        send(Update::Sending(Sent::TextTooLarge(size)));
        text()
    } else if let Some(id) = &job.file_id {
        send(Update::Sending(Sent::File));
        Doc::File { id: id.clone() }
    } else {
        may_reupload = false;
        match upload(send) {
            Ok(d) => d,
            Err(Failure::Ask(e)) => return send(Update::Failed(e)),
            Err(Failure::MissingFile) => text(),
        }
    };
    loop {
        if cancelled() {
            return send(Update::Cancelled);
        }
        let body = openai::request(&job.model, &doc, &job.title, job.page_count, &job.turns);
        // Characters so far; past MAX_ANSWER the rest is let go
        let mut chars = 0usize;
        let mut long = false;
        let result = api.ask(&body, cancel, |e| match e {
            Event::Delta(d) => {
                let n = d.chars().count();
                if chars + n > MAX_ANSWER {
                    let keep: String = d.chars().take(MAX_ANSWER - chars).collect();
                    if !keep.is_empty() {
                        send(Update::Delta(keep));
                    }
                    long = true;
                    return false;
                }
                chars += n;
                send(Update::Delta(d));
                true
            }
            Event::Done => {
                send(Update::Done);
                true
            }
            _ => true,
        });
        match result {
            Ok(End::Cancelled) if long => return send(Update::Failed(AskError::LongAnswer)),
            Ok(End::Done) => return,
            Ok(End::Cancelled) => return send(Update::Cancelled),
            // A cached copy OpenAI no longer has: upload once more
            Err(Failure::MissingFile) if may_reupload && matches!(doc, Doc::File { .. }) => {
                may_reupload = false;
                doc = match upload(send) {
                    Ok(d) => d,
                    Err(Failure::Ask(e)) => return send(Update::Failed(e)),
                    Err(Failure::MissingFile) => text(),
                };
            }
            Err(Failure::MissingFile) => return send(Update::Failed(AskError::Other("OpenAI lost the uploaded PDF.".into()))),
            // The whole document, with its pages' images, can be more than the model reads at
            // once: try the text of the pages around the selection
            Err(Failure::Ask(AskError::TooLarge | AskError::ContextTooLong)) if !matches!(doc, Doc::Text { .. }) && !job.pages.is_empty() => {
                send(Update::Sending(Sent::TextTooLong));
                doc = text();
            }
            Err(Failure::Ask(e)) => return send(Update::Failed(e)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    /// A request the fake server saw: method and path, and the body
    type Seen = Arc<Mutex<Vec<(String, String)>>>;

    /// A one-thread HTTP server answering each request with `answer(path, body)`: (status, body,
    /// content type)
    fn serve(answer: impl Fn(&str, &str) -> (u16, String, &'static str) + Send + 'static) -> (String, Seen) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/v1", l.local_addr().unwrap());
        let seen: Seen = Arc::default();
        let log = seen.clone();
        std::thread::spawn(move || {
            for c in l.incoming() {
                let Ok(mut c) = c else { break };
                let mut r = BufReader::new(c.try_clone().unwrap());
                let mut line = String::new();
                r.read_line(&mut line).unwrap();
                let path = line.split(' ').nth(1).unwrap_or("").to_string();
                let mut len = 0;
                loop {
                    let mut h = String::new();
                    r.read_line(&mut h).unwrap();
                    if h.trim().is_empty() {
                        break;
                    }
                    if let Some(v) = h.to_ascii_lowercase().strip_prefix("content-length:") {
                        len = v.trim().parse().unwrap();
                    }
                }
                let mut body = vec![0; len];
                r.read_exact(&mut body).unwrap();
                let body = String::from_utf8_lossy(&body).into_owned();
                let (status, text, ctype) = answer(&path, &body);
                log.lock().unwrap().push((path, body));
                let _ = write!(c, "HTTP/1.1 {status} X\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}", text.len());
            }
        });
        (base, seen)
    }

    fn stream(words: &[&str]) -> (u16, String, &'static str) {
        let mut s = String::new();
        for w in words {
            s.push_str(&format!("event: response.output_text.delta\ndata: {{\"type\":\"response.output_text.delta\",\"delta\":{w:?}}}\n\n"));
        }
        s.push_str("event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{}}\n\n");
        (200, s, "text/event-stream")
    }

    fn job(base: &str, file_id: Option<&str>, pdf: &std::path::Path) -> Job {
        Job {
            base: Ok(base.into()),
            key: "sk-test".into(),
            model: "m".into(),
            pdf: pdf.into(),
            title: "T".into(),
            page_count: 3,
            turns: vec![Turn { question: "Q?".into(), context: None, answer: String::new() }],
            file_id: file_id.map(str::to_string),
            pages: vec![(2, "page two text".into())],
        }
    }

    fn pdf() -> PathBuf {
        let p = std::env::temp_dir().join(format!("folio-session-{}-{:?}.pdf", std::process::id(), std::thread::current().id()));
        std::fs::write(&p, b"%PDF-1.7 tiny").unwrap();
        p
    }

    fn run_all(j: Job) -> Vec<Update> {
        let mut out = Vec::new();
        run(j, &AtomicBool::new(false), |u| out.push(u));
        out
    }

    #[test]
    fn the_first_question_uploads_and_streams_the_answer() {
        let (base, seen) = serve(|path, _| match path {
            "/v1/files" => (200, r#"{"id":"file-9","expires_at":99}"#.into(), "application/json"),
            _ => stream(&["Hel", "lo"]),
        });
        let out = run_all(job(&base, None, &pdf()));
        assert_eq!(
            out,
            vec![
                Update::Uploading,
                Update::Uploaded("file-9".into(), Some(99)),
                Update::Sending(Sent::File),
                Update::Delta("Hel".into()),
                Update::Delta("lo".into()),
                Update::Done
            ]
        );
        let seen = seen.lock().unwrap();
        assert!(seen[0].1.contains("%PDF-1.7 tiny") && seen[0].1.contains("user_data"));
        assert!(seen[1].1.contains(r#""file_id":"file-9""#), "{}", seen[1].1);
    }

    #[test]
    fn a_known_copy_is_reused_and_uploaded_again_when_openai_lost_it() {
        let (base, seen) = serve(|path, body| match path {
            "/v1/files" => (200, r#"{"id":"file-new"}"#.into(), "application/json"),
            _ if body.contains("file-old") => (404, r#"{"error":{"message":"No such File object: file-old"}}"#.into(), "application/json"),
            _ => stream(&["ok"]),
        });
        let out = run_all(job(&base, Some("file-old"), &pdf()));
        assert_eq!(out[0], Update::Sending(Sent::File));
        assert!(out.contains(&Update::Uploaded("file-new".into(), None)));
        assert_eq!(out.last(), Some(&Update::Done));
        assert_eq!(seen.lock().unwrap().iter().map(|s| s.0.as_str()).collect::<Vec<_>>(), ["/v1/responses", "/v1/files", "/v1/responses"]);
    }

    #[test]
    fn a_failed_upload_sends_the_pages_text_and_a_refused_key_sends_nothing_more() {
        let (base, seen) = serve(|path, _| match path {
            "/v1/files" => (500, r#"{"error":{"message":"upstream"}}"#.into(), "application/json"),
            _ => stream(&["fine"]),
        });
        let out = run_all(job(&base, None, &pdf()));
        assert!(matches!(&out[1], Update::Sending(Sent::TextUploadFailed(_))), "{out:?}");
        assert_eq!(out.last(), Some(&Update::Done));
        assert!(seen.lock().unwrap()[1].1.contains("--- Page 2 ---\\npage two text"), "{:?}", seen.lock().unwrap()[1]);

        let (base, seen) = serve(|_, _| (401, r#"{"error":{"code":"invalid_api_key","message":"no"}}"#.into(), "application/json"));
        let out = run_all(job(&base, None, &pdf()));
        assert_eq!(out, vec![Update::Uploading, Update::Failed(AskError::BadKey)]);
        assert_eq!(seen.lock().unwrap().len(), 1);
    }

    #[test]
    fn offline_is_said_plainly() {
        // Nothing listens on this port
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/v1", l.local_addr().unwrap());
        drop(l);
        let out = run_all(job(&base, Some("file-1"), &pdf()));
        assert_eq!(out.last(), Some(&Update::Failed(AskError::Offline)));
    }

    #[test]
    fn an_endless_answer_is_cut_at_the_cap() {
        let long = "a".repeat(MAX_ANSWER + 10_000);
        let (base, _) = serve(move |_, _| stream(&["Start ", &long]));
        let out = run_all(job(&base, Some("file-1"), &pdf()));
        let text: String = out.iter().filter_map(|u| if let Update::Delta(d) = u { Some(d.as_str()) } else { None }).collect();
        assert_eq!(text.chars().count(), MAX_ANSWER);
        assert_eq!(out.last(), Some(&Update::Failed(AskError::LongAnswer)));
    }

    #[test]
    fn a_document_too_long_for_the_model_goes_as_its_pages_text() {
        let (base, seen) = serve(|_, body| {
            if body.contains("file-1") {
                (400, r#"{"error":{"code":"context_length_exceeded","message":"Your input exceeds the context window of this model."}}"#.into(), "application/json")
            } else {
                stream(&["ok"])
            }
        });
        let out = run_all(job(&base, Some("file-1"), &pdf()));
        assert_eq!(out, vec![Update::Sending(Sent::File), Update::Sending(Sent::TextTooLong), Update::Delta("ok".into()), Update::Done]);
        assert_eq!(seen.lock().unwrap().len(), 2);
    }

    #[test]
    fn a_base_that_isnt_allowed_sends_nothing() {
        let mut j = job("http://unused", None, &pdf());
        j.base = Err("not here".into());
        assert_eq!(run_all(j), vec![Update::Uploading, Update::Failed(AskError::NotAllowed("not here".into()))]);
    }
}
