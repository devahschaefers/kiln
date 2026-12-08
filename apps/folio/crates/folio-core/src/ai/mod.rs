//! Ask AI (SPEC §4, M4), with no GPUI: the OpenAI Responses API request and its streamed
//! events, the errors a reader is shown, page citations in answers, the HTTP calls, and where
//! the API key is kept. Nothing here sends anything by itself: every call starts from a question
//! the reader asked.

pub mod cite;
pub mod math;
pub mod net;
pub mod openai;
pub mod secrets;
pub mod session;
pub mod sse;
