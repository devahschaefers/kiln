//! Ask AI (SPEC §4, M4), with no GPUI: the OpenAI Responses API request and its streamed
//! events, the errors a reader is shown, page citations in answers, the HTTP calls, where the
//! API key and the ChatGPT sign-in are kept, and Sign in with ChatGPT itself (`auth`, `jwt`,
//! `loopback`). Nothing here sends anything by itself: every call starts from something the
//! reader did (asked a question, signed in, signed out).

pub mod auth;
pub mod cite;
pub mod jwt;
pub mod loopback;
pub mod math;
pub mod md;
pub mod net;
pub mod openai;
pub mod secrets;
pub mod session;
pub mod sse;
