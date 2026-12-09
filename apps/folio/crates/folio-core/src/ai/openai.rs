//! The OpenAI Responses API, as Folio uses it: one streamed response per question, carrying the
//! PDF (an uploaded file's id, or the file inline, or, when it can't go whole, the text of the
//! pages around the selection), the selection with its page numbers and the text around it, and
//! the thread so far. Requests are `store: false` and resend the thread each time, so nothing is
//! kept on OpenAI's side between questions beyond the uploaded file.
//!
//! Docs used (December 2026):
//! - https://developers.openai.com/api/docs/guides/file-inputs (PDF input, 50 MB per request)
//! - https://developers.openai.com/api/reference/resources/files/methods/create (upload, expiry)
//! - https://developers.openai.com/api/docs/guides/streaming-responses (event types)
//! - https://developers.openai.com/api/docs/guides/error-codes (statuses and codes)
//! - https://developers.openai.com/api/docs/models (current models)

use serde_json::{json, Value};

/// The API's root; `FOLIO_OPENAI_BASE` replaces it in development (a local mock server)
pub const DEFAULT_BASE: &str = "https://api.openai.com/v1";

/// The models offered in Settings: (id, name, what it's for). The first is the default.
pub const MODELS: &[(&str, &str, &str)] = &[
    ("gpt-6.2-astra", "GPT-6.2 Astra", "OpenAI's most capable model: the best answers, a little slower"),
    ("gpt-6.2-sol", "GPT-6.2 Sol", "Nearly as good, quicker, about a quarter of the price"),
    ("gpt-6-luna", "GPT-6 Luna", "The quickest and cheapest, for short questions"),
];

pub fn default_model() -> &'static str {
    MODELS[0].0
}

/// A ChatGPT account's model catalog (`GET /v1/models` with its access token,
/// /siwc/token-sharing-open-source/models-and-inference): the models meant for display, in the
/// server's order, as (slug, display name)
pub fn plan_models(body: &[u8]) -> Option<Vec<(String, String)>> {
    let v: Value = serde_json::from_slice(body).ok()?;
    let list = v["models"].as_array()?;
    Some(
        list.iter()
            .filter(|m| m["visibility"].as_str() == Some("list"))
            .filter_map(|m| {
                let slug = m["slug"].as_str().filter(|s| !s.is_empty())?.to_string();
                let name = m["display_name"].as_str().filter(|s| !s.is_empty()).map_or_else(|| slug.clone(), str::to_string);
                Some((slug, name))
            })
            .collect(),
    )
}

/// A file must be under 50 MB, and so must all the files in a request together
pub const MAX_FILE: u64 = 50_000_000;

/// Uploaded copies expire after this (30 days, the longest the API allows), so they don't pile
/// up in the reader's account; Folio uploads again after
pub const FILE_TTL_SECS: u64 = 30 * 24 * 3600;

/// How the document goes with the first message
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Doc {
    /// Uploaded once (`/files`), referred to by id
    File { id: String },
    /// The PDF itself, base64, in the request
    Inline { name: String, b64: String },
    /// Too large to send (or the upload failed): the text of some pages, 1-based
    Text { pages: Vec<(usize, String)>, of: usize },
}

/// What the reader was looking at when they asked
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Context {
    pub selection: String,
    /// 1-based, first and last
    pub pages: (usize, usize),
    /// The text around the selection on its pages
    pub nearby: String,
}

/// A question and its answer (empty while it streams)
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Turn {
    pub question: String,
    /// The passage this question is about, when it brought one
    pub context: Option<Context>,
    pub answer: String,
}

/// What the model is told, every time (a developer message first in the input, so it is part of
/// the cached prefix)
pub const INSTRUCTIONS: &str = "You help someone read a PDF in Folio, a PDF viewer. They select a passage and ask about it; \
the whole document is attached (or, when it was too large, the text of the pages around the passage). \
Answer the question using the document, focusing on the passage. Be accurate and direct, and say so when the \
document doesn't answer it. Write Markdown. Cite the pages you rely on as [p. 12], or as [p. 12: \"a few exact \
words from that page\"] to point at a specific passage; use the PDF's page numbers counting the first page as 1, \
not the numbers printed on the pages. Write all mathematics as LaTeX, which Folio typesets: formulas, symbols, \
and variables with subscripts or superscripts, inline between $ and $, and a display on lines of its own between \
$$ and $$ (environments such as aligned, pmatrix and cases work), with words in a formula as \\text{...} and named \
functions as \\operatorname{...}. Never write mathematics as Unicode or in code \
blocks.";

fn doc_part(doc: &Doc, title: &str, page_count: usize) -> Vec<Value> {
    let about = format!("The document is \u{201c}{title}\u{201d}, {page_count} pages.");
    match doc {
        Doc::File { id } => vec![json!({"type": "input_file", "file_id": id}), json!({"type": "input_text", "text": about})],
        Doc::Inline { name, b64 } => vec![
            json!({"type": "input_file", "filename": name, "file_data": format!("data:application/pdf;base64,{b64}")}),
            json!({"type": "input_text", "text": about}),
        ],
        Doc::Text { pages, of } => {
            let mut t = format!(
                "{about} It was too large to attach, so here is the text of {} of its {of} pages, as extracted (layout and figures are lost).\n",
                pages.len()
            );
            for (p, text) in pages {
                t.push_str(&format!("\n--- Page {p} ---\n{}\n", text.trim_end()));
            }
            vec![json!({"type": "input_text", "text": t})]
        }
    }
}

fn pages_label((a, b): (usize, usize)) -> String {
    if a == b {
        format!("page {a}")
    } else {
        format!("pages {a}\u{2013}{b}")
    }
}

/// The text of a question as sent: the passage it is about (if it brought one), then the question
pub fn question_text(question: &str, context: Option<&Context>) -> String {
    let Some(c) = context else { return question.to_string() };
    let mut t = format!("I selected this on {}:\n\"\"\"\n{}\n\"\"\"\n", pages_label(c.pages), c.selection.trim());
    if !c.nearby.trim().is_empty() {
        t.push_str(&format!("\nThe text around it:\n\"\"\"\n{}\n\"\"\"\n", c.nearby.trim()));
    }
    t.push_str(&format!("\nMy question: {}", question.trim()));
    t
}

/// The request body for the last turn of `turns` (the ones before it have their answers)
pub fn request(model: &str, doc: &Doc, title: &str, page_count: usize, turns: &[Turn]) -> Value {
    let mut input = vec![
        json!({"role": "developer", "content": INSTRUCTIONS}),
        json!({"role": "user", "content": doc_part(doc, title, page_count)}),
    ];
    for (i, t) in turns.iter().enumerate() {
        input.push(json!({"role": "user", "content": question_text(&t.question, t.context.as_ref())}));
        if i + 1 < turns.len() {
            input.push(json!({"role": "assistant", "content": [{"type": "output_text", "text": t.answer}]}));
        }
    }
    json!({"model": model, "input": input, "stream": true, "store": false})
}

/// What a streamed event means for the answer
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// More of the answer
    Delta(String),
    /// The answer is complete
    Done,
    Failed(AskError),
    /// Bookkeeping (created, in progress, part added, ...)
    Other,
}

/// One event from the stream (its `type` field says what it is; the SSE `event:` line agrees)
pub fn decode(data: &str) -> Event {
    let Ok(v) = serde_json::from_str::<Value>(data) else { return Event::Other };
    let s = |v: &Value| v.as_str().unwrap_or("").to_string();
    match v["type"].as_str().unwrap_or("") {
        "response.output_text.delta" | "response.refusal.delta" => Event::Delta(s(&v["delta"])),
        "response.completed" => Event::Done,
        "response.incomplete" => {
            let reason = s(&v["response"]["incomplete_details"]["reason"]);
            Event::Failed(AskError::Incomplete(reason))
        }
        "response.failed" => {
            let e = &v["response"]["error"];
            Event::Failed(from_code(&s(&e["code"]), &s(&e["message"]), None))
        }
        "error" => {
            // Either flat ({type, code, message}) or nested under "error"
            let e = if v["error"].is_object() { &v["error"] } else { &v };
            Event::Failed(from_code(&s(&e["code"]), &s(&e["message"]), None))
        }
        _ => Event::Other,
    }
}

/// Why a question got no (whole) answer, in terms a reader can act on
#[derive(Clone, Debug, PartialEq)]
pub enum AskError {
    /// No API key in Settings
    NoKey,
    /// The key was refused (401)
    BadKey,
    /// Out of credit, or a spending limit reached
    Quota,
    /// Too many requests; try again after this many seconds, when the server said
    RateLimit { retry_after: Option<u64> },
    /// OpenAI can't be reached
    Offline,
    /// The document is too large for the request, even as text
    TooLarge,
    /// The model isn't available to this key
    Model(String),
    /// OpenAI is overloaded or failing (5xx)
    Busy { retry_after: Option<u64> },
    /// The API isn't offered where the reader is
    Region,
    /// The answer stopped early (token limit, content filter)
    Incomplete(String),
    /// The document and the thread are more than the model can read at once
    ContextTooLong,
    /// No words for `secs` (before the first if `!started`), or the answer ran past the
    /// overall limit (`overall`)
    TooSlow { secs: u64, started: bool, overall: bool },
    /// The answer passed the length Folio shows; what came first is kept
    LongAnswer,
    /// The keyring holding the key is locked, and wasn't unlocked
    Locked,
    /// Folio won't call OpenAI from here (a test or script without FOLIO_LIVE=1, or a
    /// development address that isn't this machine)
    NotAllowed(String),
    /// Signed in with ChatGPT no longer (signed out, disconnected in ChatGPT, or the sign-in ran
    /// out): sign in again
    SignedOut,
    /// ChatGPT refused the session's tokens even fresh from a refresh, so Folio signed out (and
    /// `revoked` its access, when ChatGPT confirmed that)
    Refused { revoked: bool },
    /// Signed in with ChatGPT without allowing Folio to use the plan
    PlanOff,
    /// The ChatGPT plan's usage limit (or Folio's own limit in ChatGPT's settings) is reached
    PlanLimit,
    /// ChatGPT plan use isn't available for this account, workspace or request (why)
    PlanUnavailable(String),
    /// Anything else, with OpenAI's message (shortened, keys taken out: [`tidy`])
    Other(String),
}

impl AskError {
    /// A short title
    pub fn title(&self) -> &'static str {
        match self {
            AskError::NoKey => "Connect OpenAI to ask",
            AskError::BadKey => "OpenAI didn't accept the key",
            AskError::Quota => "Your OpenAI account is out of credit",
            AskError::RateLimit { .. } => "Too many questions at once",
            AskError::Offline => "Can't reach OpenAI",
            AskError::TooLarge => "This document is too large to send",
            AskError::Model(_) => "That model isn't available",
            AskError::Busy { .. } => "OpenAI is busy",
            AskError::Region => "OpenAI isn't available here",
            AskError::Incomplete(_) => "The answer stopped early",
            AskError::ContextTooLong => "Too much for the model to read at once",
            AskError::TooSlow { .. } => "The answer took too long",
            AskError::LongAnswer => "The answer was very long",
            AskError::Locked => "The keyring is locked",
            AskError::NotAllowed(_) => "Folio won't call OpenAI from here",
            AskError::SignedOut => "Signed out of ChatGPT",
            AskError::Refused { .. } => "ChatGPT refused this sign-in",
            AskError::PlanOff => "ChatGPT plan use is off",
            AskError::PlanLimit => "Your ChatGPT plan\u{2019}s limit is reached",
            AskError::PlanUnavailable(_) => "ChatGPT plan use isn\u{2019}t available",
            AskError::Other(_) => "Something went wrong",
        }
    }

    /// How long OpenAI asked Folio to wait before asking again (seconds), when it said
    pub fn retry_after(&self) -> Option<u64> {
        match self {
            AskError::RateLimit { retry_after } | AskError::Busy { retry_after } => retry_after.filter(|s| *s > 0),
            _ => None,
        }
    }

    /// What to do about it
    pub fn detail(&self) -> String {
        let wait = |s: &Option<u64>| match s {
            Some(s) if *s > 0 => format!("Try again in {}.", if *s < 90 { format!("{s} seconds") } else { format!("{} minutes", s.div_ceil(60)) }),
            // No wait given: the card's Try Again says it
            _ => String::new(),
        };
        match self {
            AskError::NoKey => "Add an OpenAI API key in Settings.".into(),
            AskError::BadKey => "Check it in Settings.".into(),
            AskError::Quota => "Add credit or raise the spending limit on platform.openai.com, then ask again.".into(),
            AskError::RateLimit { retry_after } => wait(retry_after),
            AskError::Offline => "Check the connection.".into(),
            AskError::TooLarge => "Try a shorter selection.".into(),
            AskError::Model(m) => format!("This key can't use {m}. Choose another model."),
            AskError::Busy { retry_after } => wait(retry_after),
            AskError::Region => "OpenAI doesn't offer its API in this country or region.".into(),
            AskError::Incomplete(r) if r == "max_output_tokens" => "It reached the length limit. Ask a narrower question.".into(),
            AskError::Incomplete(r) if r == "content_filter" => "OpenAI's content filter stopped it.".into(),
            AskError::Incomplete(r) => format!("OpenAI stopped it ({r})."),
            AskError::ContextTooLong => "Start a new thread, or ask about a shorter passage.".into(),
            AskError::TooSlow { secs, overall: true, .. } => {
                format!("It was still going after {}, so Folio stopped it. Ask something narrower.", span(*secs))
            }
            AskError::TooSlow { secs, started: false, .. } => format!("OpenAI sent nothing for {}.", span(*secs)),
            AskError::TooSlow { secs, .. } => format!("OpenAI stopped sending for {}. What came is kept.", span(*secs)),
            AskError::LongAnswer => "Folio kept its first part and stopped it there. Ask something narrower for the rest.".into(),
            AskError::Locked => "Folio keeps the OpenAI key in it. Unlock it to ask.".into(),
            AskError::NotAllowed(why) => why.clone(),
            AskError::SignedOut => String::new(),
            AskError::Refused { revoked: true } => "Folio signed out and revoked its access.".into(),
            AskError::Refused { revoked: false } => {
                "Folio signed out, but ChatGPT didn’t confirm the revocation. To be sure, disconnect Folio in ChatGPT’s settings.".into()
            }
            AskError::PlanOff => "Allow it in Settings, or use an API key.".into(),
            AskError::PlanLimit => "Try again later, or use an API key.".into(),
            AskError::PlanUnavailable(why) => why.clone(),
            AskError::Other(m) if m.is_empty() => "OpenAI gave no reason.".into(),
            AskError::Other(m) => m.clone(),
        }
    }

    /// Settings is where to fix it
    pub fn wants_settings(&self) -> bool {
        matches!(self, AskError::NoKey | AskError::BadKey | AskError::Model(_) | AskError::PlanOff)
    }

    /// ChatGPT's usage settings are where to look (Manage usage)
    pub fn wants_usage(&self) -> bool {
        matches!(self, AskError::PlanLimit)
    }
}

/// An error from its code and message (a stream's `error` event or a failed response)
fn from_code(code: &str, message: &str, retry_after: Option<u64>) -> AskError {
    match code {
        "invalid_api_key" | "invalid_authentication" => AskError::BadKey,
        "insufficient_quota" | "credit_balance_exhausted" | "organization_usage_limit_exceeded" => AskError::Quota,
        c if c.ends_with("spend_limit_exceeded") => AskError::Quota,
        "rate_limit_exceeded" | "slow_down" => AskError::RateLimit { retry_after },
        "server_is_overloaded" | "server_error" => AskError::Busy { retry_after },
        "model_not_found" => AskError::Model(tidy(message.split('`').nth(1).unwrap_or("this model"))),
        "unsupported_country_region_territory" => AskError::Region,
        "context_length_exceeded" => AskError::ContextTooLong,
        "file_too_large" | "request_too_large" => AskError::TooLarge,
        // ChatGPT plan usage (/siwc/token-sharing-open-source/errors-and-recovery)
        "subscription_sharing_usage_limit_exceeded" => AskError::PlanLimit,
        "subscription_sharing_user_not_eligible" => {
            AskError::PlanUnavailable("ChatGPT plan use isn\u{2019}t available for this account or workspace. Use an API key instead.".into())
        }
        "subscription_sharing_usage_unavailable" | "subscription_sharing_user_unavailable" => AskError::Busy { retry_after },
        "subscription_sharing_invalid_user" => AskError::SignedOut,
        "chatpass_v2_scope_not_authorized" | "chatpass_v2_invalid_authorization_context" => {
            AskError::PlanUnavailable("ChatGPT didn\u{2019}t allow this request with your plan. Signing out and in again may help; an API key works too.".into())
        }
        "subscription_sharing_unsupported_capability" | "subscription_sharing_route_not_supported" => {
            AskError::Other(format!("ChatGPT plan use doesn\u{2019}t support this request ({}).", tidy(if message.is_empty() { code } else { message })))
        }
        _ => AskError::Other(tidy(message)),
    }
}

/// OpenAI's own words, fit to show: anything that looks like a key taken out (an error can
/// quote the key it refused, or a request's contents), URLs redacted, its first sentence or so
/// only (VERIFY-M4 L-2)
pub fn tidy(message: &str) -> String {
    const MAX: usize = 160;
    let flat = message.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out = String::with_capacity(flat.len());
    for word in flat.split(' ') {
        if !out.is_empty() {
            out.push(' ');
        }
        // Keys and tokens: sk-…, sess-…, Bearer …, and any long unbroken run of key characters
        let bare = word.trim_matches(|c: char| !c.is_ascii_alphanumeric());
        let keyish = |w: &str| w.len() >= 24 && w.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') && w.chars().any(|c| c.is_ascii_digit());
        // …and tokens: a JWT (eyJ…), long dotted or not
        if bare.starts_with("sk-") || bare.starts_with("sess-") || bare.starts_with("eyJ") || keyish(bare) || bare.split('.').any(keyish) {
            out.push_str("[key]");
        } else if let Some(at) = word.find("://") {
            // No user part (kiln_net::redact keeps it), no query
            let rest = &word[at + 3..];
            let host_end = rest.find('/').unwrap_or(rest.len());
            let url = match rest[..host_end].rfind('@') {
                Some(u) => format!("{}{}", &word[..at + 3], &rest[u + 1..]),
                None => word.to_string(),
            };
            out.push_str(kiln_net::redact(&url));
        } else {
            out.push_str(word);
        }
    }
    let out = out.replace("Bearer [key]", "[key]");
    if out.chars().count() <= MAX {
        return out;
    }
    // At a sentence's end when there is one early enough, else at a word
    let cut: String = out.chars().take(MAX).collect();
    let end = cut.rfind(". ").map(|i| i + 1).filter(|&i| i > 40).or_else(|| cut.rfind(' ')).unwrap_or(cut.len());
    format!("{}…", cut[..end].trim_end_matches([',', ';', ':', ' ']))
}

/// An HTTP error response as an [`AskError`]
pub fn classify(status: u16, body: &[u8], retry_after: Option<u64>) -> AskError {
    let v: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    let e = &v["error"];
    let code = e["code"].as_str().unwrap_or("");
    let message = e["message"].as_str().unwrap_or("");
    let by_code = from_code(code, message, retry_after);
    if !matches!(by_code, AskError::Other(_)) || code.starts_with("subscription_sharing_") {
        return by_code;
    }
    // ChatGPT plan usage can refuse a request before it starts with only {"detail": "…"}: its
    // words are diagnostic, not a code
    if let (Some(detail), false) = (v["detail"].as_str(), e.is_object()) {
        return match status {
            401 => AskError::BadKey,
            403 => AskError::PlanUnavailable(format!("ChatGPT refused the request: {}", tidy(detail))),
            429 => AskError::RateLimit { retry_after },
            500..=599 => AskError::Busy { retry_after },
            _ => AskError::Other(tidy(detail)),
        };
    }
    let lower = message.to_lowercase();
    match status {
        401 => AskError::BadKey,
        403 if lower.contains("country") || lower.contains("region") => AskError::Region,
        404 if lower.contains("model") => from_code("model_not_found", message, None),
        413 => AskError::TooLarge,
        400 if lower.contains("context") && (lower.contains("too long") || lower.contains("exceed") || lower.contains("maximum")) => AskError::ContextTooLong,
        400 if lower.contains("too large") || lower.contains("too long") || (lower.contains("exceeds") && lower.contains("file")) => AskError::TooLarge,
        429 => AskError::RateLimit { retry_after },
        500..=599 => AskError::Busy { retry_after },
        _ if message.is_empty() => AskError::Other(format!("OpenAI answered {status}.")),
        _ => AskError::Other(tidy(message)),
    }
}

/// The parts of a `multipart/form-data` body around a PDF uploaded for use as model input
/// (what goes before its bytes, what after), expiring after
/// [`FILE_TTL_SECS`]
pub fn upload_parts(boundary: &str, filename: &str) -> (Vec<u8>, Vec<u8>) {
    let name: String = filename.chars().map(|c| if c.is_ascii_graphic() && c != '"' && c != '\\' || c == ' ' { c } else { '_' }).collect();
    let mut b = Vec::with_capacity(1024);
    let field = |b: &mut Vec<u8>, k: &str, v: &str| {
        b.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n").as_bytes());
    };
    field(&mut b, "purpose", "user_data");
    field(&mut b, "expires_after[anchor]", "created_at");
    field(&mut b, "expires_after[seconds]", &FILE_TTL_SECS.to_string());
    b.extend_from_slice(
        format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\nContent-Type: application/pdf\r\n\r\n").as_bytes(),
    );
    (b, format!("\r\n--{boundary}--\r\n").into_bytes())
}

/// An uploaded file's id and when it expires (Unix seconds), from the upload's response
pub fn parse_upload(body: &[u8]) -> Option<(String, Option<u64>)> {
    let v: Value = serde_json::from_slice(body).ok()?;
    let id = v["id"].as_str().filter(|s| !s.is_empty())?.to_string();
    Some((id, v["expires_at"].as_u64()))
}

/// The request named a file the API no longer has (expired, deleted, or another account's)
pub fn is_missing_file(status: u16, body: &[u8]) -> bool {
    let text = String::from_utf8_lossy(body).to_lowercase();
    (status == 400 || status == 404) && text.contains("file") && (text.contains("not found") || text.contains("no such") || text.contains("expired"))
}

/// A wait, as a reader says it: "1 second", "45 seconds", "1 minute", "2 minutes", "1½ minutes"
pub fn span(secs: u64) -> String {
    match secs {
        1 => "1 second".into(),
        s if s < 60 => format!("{s} seconds"),
        s if s < 90 && s % 60 != 0 => format!("{s} seconds"),
        s if s % 60 == 0 && s / 60 == 1 => "1 minute".into(),
        s if s % 60 == 0 => format!("{} minutes", s / 60),
        s if s % 60 == 30 => format!("{}½ minutes", s / 60),
        s => format!("{} minutes", (s + 30) / 60),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_read_as_a_person_would_say_them() {
        let said: Vec<String> = [0, 1, 45, 60, 75, 90, 120, 900, 3600].into_iter().map(span).collect();
        assert_eq!(said, ["0 seconds", "1 second", "45 seconds", "1 minute", "75 seconds", "1½ minutes", "2 minutes", "15 minutes", "60 minutes"]);
        let overall = AskError::TooSlow { secs: 60, started: true, overall: true }.detail();
        assert!(overall.starts_with("It was still going after 1 minute,"), "{overall}");
        let short = AskError::TooSlow { secs: 1, started: false, overall: false }.detail();
        assert_eq!(short, "OpenAI sent nothing for 1 second.");
    }

    fn turn(q: &str, a: &str, ctx: bool) -> Turn {
        Turn {
            question: q.into(),
            context: ctx.then(|| Context { selection: "the selected words".into(), pages: (5, 6), nearby: "before. the selected words. after".into() }),
            answer: a.into(),
        }
    }

    #[test]
    fn a_request_carries_the_file_the_passage_its_pages_and_the_question() {
        let r = request("gpt-6.2-astra", &Doc::File { id: "file-abc".into() }, "Paper", 73, &[turn("What does it mean?", "", true)]);
        assert_eq!(r["model"], "gpt-6.2-astra");
        assert_eq!(r["stream"], true);
        assert_eq!(r["store"], false);
        let input = r["input"].as_array().unwrap();
        assert_eq!(input[0]["role"], "developer");
        assert!(input[0]["content"].as_str().unwrap().contains("[p. 12]"));
        assert_eq!(input[1]["content"][0], json!({"type": "input_file", "file_id": "file-abc"}));
        assert!(input[1]["content"][1]["text"].as_str().unwrap().contains("\u{201c}Paper\u{201d}, 73 pages"));
        let q = input[2]["content"].as_str().unwrap();
        assert!(q.starts_with("I selected this on pages 5\u{2013}6:\n\"\"\"\nthe selected words\n\"\"\""), "{q}");
        assert!(q.contains("The text around it:\n\"\"\"\nbefore. the selected words. after"));
        assert!(q.ends_with("My question: What does it mean?"));
        assert_eq!(input.len(), 3);
    }

    #[test]
    fn a_follow_up_resends_the_thread_with_the_same_prefix() {
        let first = request("m", &Doc::File { id: "f".into() }, "T", 2, &[turn("Q1", "", true)]);
        let second = request("m", &Doc::File { id: "f".into() }, "T", 2, &[turn("Q1", "A1 [p. 2]", true), turn("Q2", "", false)]);
        let (a, b) = (first["input"].as_array().unwrap(), second["input"].as_array().unwrap());
        // The cached prefix is unchanged: developer message, document, first question
        assert_eq!(a[..], b[..3]);
        assert_eq!(b[3], json!({"role": "assistant", "content": [{"type": "output_text", "text": "A1 [p. 2]"}]}));
        assert_eq!(b[4], json!({"role": "user", "content": "Q2"}));
    }

    #[test]
    fn the_document_can_go_inline_or_as_the_text_of_pages() {
        let r = request("m", &Doc::Inline { name: "a.pdf".into(), b64: "JVBE".into() }, "T", 1, &[turn("Q", "", false)]);
        assert_eq!(r["input"][1]["content"][0]["file_data"], "data:application/pdf;base64,JVBE");
        assert_eq!(r["input"][1]["content"][0]["filename"], "a.pdf");
        let r = request("m", &Doc::Text { pages: vec![(4, "four".into()), (5, "five\n".into())], of: 900 }, "Big", 900, &[turn("Q", "", false)]);
        let t = r["input"][1]["content"][0]["text"].as_str().unwrap();
        assert!(t.contains("too large to attach, so here is the text of 2 of its 900 pages"), "{t}");
        assert!(t.contains("\n--- Page 4 ---\nfour\n\n--- Page 5 ---\nfive\n"), "{t}");
    }

    #[test]
    fn stream_events_decode_to_text_an_end_or_a_failure() {
        assert_eq!(decode(r#"{"type":"response.output_text.delta","item_id":"m","output_index":0,"content_index":0,"delta":"Hel"}"#), Event::Delta("Hel".into()));
        assert_eq!(decode(r#"{"type":"response.completed","response":{"status":"completed"}}"#), Event::Done);
        assert_eq!(decode(r#"{"type":"response.created","response":{}}"#), Event::Other);
        assert_eq!(decode("not json"), Event::Other);
        assert_eq!(
            decode(r#"{"type":"response.incomplete","response":{"incomplete_details":{"reason":"max_output_tokens"}}}"#),
            Event::Failed(AskError::Incomplete("max_output_tokens".into()))
        );
        assert_eq!(
            decode(r#"{"type":"response.failed","response":{"error":{"code":"server_error","message":"x"}}}"#),
            Event::Failed(AskError::Busy { retry_after: None })
        );
        assert_eq!(decode(r#"{"type":"error","code":"rate_limit_exceeded","message":"slow"}"#), Event::Failed(AskError::RateLimit { retry_after: None }));
        assert_eq!(decode(r#"{"type":"error","error":{"code":"insufficient_quota","message":"q"}}"#), Event::Failed(AskError::Quota));
    }

    #[test]
    fn http_errors_become_something_a_reader_can_act_on() {
        let body = |code: &str, msg: &str| format!(r#"{{"error":{{"message":"{msg}","type":"x","param":null,"code":"{code}"}}}}"#).into_bytes();
        assert_eq!(classify(401, &body("invalid_api_key", "Incorrect API key provided"), None), AskError::BadKey);
        assert_eq!(classify(401, b"", None), AskError::BadKey);
        assert_eq!(classify(429, &body("insufficient_quota", "You exceeded your current quota"), None), AskError::Quota);
        assert_eq!(classify(429, &body("credit_balance_exhausted", "No credits"), None), AskError::Quota);
        assert_eq!(classify(429, &body("project_spend_limit_exceeded", "Limit"), None), AskError::Quota);
        assert_eq!(classify(429, &body("", "Rate limit reached for requests"), Some(7)), AskError::RateLimit { retry_after: Some(7) });
        assert_eq!(classify(503, &body("server_is_overloaded", "busy"), Some(2)), AskError::Busy { retry_after: Some(2) });
        assert_eq!(classify(502, b"<html>bad gateway</html>", None), AskError::Busy { retry_after: None });
        assert_eq!(classify(404, &body("model_not_found", "The model `gpt-9` does not exist"), None), AskError::Model("gpt-9".into()));
        assert_eq!(classify(403, &body("unsupported_country_region_territory", "Country, region, or territory not supported"), None), AskError::Region);
        assert_eq!(classify(413, b"", None), AskError::TooLarge);
        assert_eq!(classify(400, &body("context_length_exceeded", "too long"), None), AskError::ContextTooLong);
        assert_eq!(classify(400, &body("", "This model's maximum context length is 400000 tokens."), None), AskError::ContextTooLong);
        assert_eq!(classify(400, &body("invalid_value", "Bad thing"), None), AskError::Other("Bad thing".into()));
        assert_eq!(classify(418, b"", None), AskError::Other("OpenAI answered 418.".into()));
        // Every error says what to do
        for e in [AskError::NoKey, AskError::RateLimit { retry_after: Some(120) }, AskError::Incomplete("content_filter".into())] {
            assert!(!e.title().is_empty() && e.detail().ends_with('.'), "{e:?}: {}", e.detail());
        }
        assert_eq!(AskError::RateLimit { retry_after: Some(120) }.detail(), "Try again in 2 minutes.");
        assert_eq!(AskError::RateLimit { retry_after: Some(7) }.detail(), "Try again in 7 seconds.");
    }

    #[test]
    fn chatgpt_plan_errors_are_said_calmly() {
        let body = |code: &str, status: u16| classify(status, format!(r#"{{"error":{{"message":"m","code":"{code}","param":"tools"}}}}"#).as_bytes(), None);
        assert_eq!(body("subscription_sharing_usage_limit_exceeded", 429), AskError::PlanLimit);
        assert!(matches!(body("subscription_sharing_user_not_eligible", 403), AskError::PlanUnavailable(_)));
        assert_eq!(body("subscription_sharing_usage_unavailable", 503), AskError::Busy { retry_after: None });
        assert_eq!(body("subscription_sharing_invalid_user", 401), AskError::SignedOut);
        assert!(matches!(body("subscription_sharing_unsupported_capability", 400), AskError::Other(m) if m.contains("doesn\u{2019}t support")));
        // Before a stream opens: {"detail": …}, not the usual error object
        assert_eq!(classify(401, br#"{"detail":"Could not validate credentials"}"#, None), AskError::BadKey);
        assert!(matches!(classify(403, br#"{"detail":"Region not permitted"}"#, None), AskError::PlanUnavailable(m) if m.contains("Region not permitted")));
        assert_eq!(classify(503, br#"{"detail":"Direct routing unavailable"}"#, None), AskError::Busy { retry_after: None });
        // A limit can also arrive after the stream began
        assert_eq!(
            decode(r#"{"type":"response.failed","response":{"error":{"code":"subscription_sharing_usage_limit_exceeded","message":"limit"}}}"#),
            Event::Failed(AskError::PlanLimit)
        );
        assert_eq!(AskError::PlanLimit.title(), "Your ChatGPT plan\u{2019}s limit is reached");
        assert!(AskError::PlanLimit.wants_usage() && AskError::PlanLimit.detail().contains("API key"));
        // A JWT in a message never reaches the panel
        assert_eq!(tidy("token eyJhbGciOiJSUzI1NiJ9.eyJzdWIiOiIxIn0.c2lnbmF0dXJlLWJ5dGVz refused"), "token [key] refused");
    }

    #[test]
    fn a_chatgpt_accounts_models_are_its_listed_ones_in_order() {
        let body = br#"{"models":[{"slug":"gpt-6.2-sol","display_name":"GPT-6.2 Sol","visibility":"list"},{"slug":"hidden","visibility":"hide"},{"slug":"gpt-6-luna","visibility":"list"}]}"#;
        assert_eq!(plan_models(body), Some(vec![("gpt-6.2-sol".into(), "GPT-6.2 Sol".into()), ("gpt-6-luna".into(), "gpt-6-luna".into())]));
        assert_eq!(plan_models(br#"{"data":[]}"#), None);
    }

    #[test]
    fn the_upload_is_multipart_with_its_purpose_expiry_and_a_safe_name() {
        let (mut b, tail) = upload_parts("XyZ", "Ann\"ual\r\nreport.pdf");
        b.extend_from_slice(b"%PDF-1.7 bytes");
        b.extend_from_slice(&tail);
        let s = String::from_utf8_lossy(&b);
        assert!(s.starts_with("--XyZ\r\nContent-Disposition: form-data; name=\"purpose\"\r\n\r\nuser_data\r\n"), "{s}");
        assert!(s.contains("name=\"expires_after[seconds]\"\r\n\r\n2592000\r\n"));
        assert!(s.contains("filename=\"Ann_ual__report.pdf\"\r\nContent-Type: application/pdf\r\n\r\n%PDF-1.7 bytes\r\n--XyZ--\r\n"), "{s}");
        assert_eq!(parse_upload(br#"{"id":"file-1","object":"file","expires_at":1700000000}"#), Some(("file-1".into(), Some(1_700_000_000))));
        assert_eq!(parse_upload(br#"{"error":{}}"#), None);
        assert!(is_missing_file(404, br#"{"error":{"message":"No such File object: file-1"}}"#));
        assert!(!is_missing_file(401, b"file not found"));
    }

    /// VERIFY-M4 L-2: OpenAI's words never carry a key or a request's contents to the panel
    #[test]
    fn openai_messages_are_tidied() {
        let m = tidy("Bad key sk-proj-ABCDEFGHIJKLMNOPQRSTUVWX in message");
        assert_eq!(m, "Bad key [key] in message");
        assert_eq!(tidy("Authorization: Bearer abcdefghij0123456789abcdefgh was refused"), "Authorization: [key] was refused");
        let long = format!("Invalid input. It was: {}", "lorem ipsum dolor ".repeat(40));
        let t = tidy(&long);
        assert!(t.chars().count() <= 161 && t.ends_with('…'), "{t}");
        let quoted = format!("The request was refused because one of its values is not valid here. You sent: {}", "x ".repeat(100));
        assert_eq!(tidy(&quoted), "The request was refused because one of its values is not valid here.…");
        let t = tidy("See https://u:pw@example.com/x?key=1 for help");
        assert!(t.starts_with("See https://example.com/x") && !t.contains("pw") && !t.contains("key=1"), "{t}");
        let body = |code: &str, msg: &str| format!(r#"{{"error":{{"message":"{msg}","code":"{code}"}}}}"#).into_bytes();
        assert!(matches!(classify(400, &body("weird", "Bad key sk-proj-ABCDEFGHIJKLMNOPQRSTUVWX"), None), AskError::Other(m) if !m.contains("ABCDEFGH")));
        assert!(matches!(decode(r#"{"type":"error","code":"x","message":"echo sk-live-0123456789abcdefghij"}"#), Event::Failed(AskError::Other(m)) if m == "echo [key]"));
    }
}
