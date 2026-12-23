//! A document's password on its way from the prompt to the workers. It lives in memory only,
//! for as long as the document is open: it never shows in a debug print or a log, and its bytes
//! are wiped when the last copy goes.

use std::sync::Arc;
use zeroize::Zeroizing;

#[derive(Clone, PartialEq, Eq)]
pub struct Password(Arc<Zeroizing<String>>);

impl Password {
    /// None for what no document's password can be: nothing at all (a document that opens with
    /// an empty password never asks), or one with a NUL in it (pdfium takes C strings)
    pub fn new(s: impl Into<String>) -> Option<Password> {
        let s = Zeroizing::new(s.into());
        (!s.is_empty() && !s.contains('\0')).then(|| Password(Arc::new(s)))
    }

    pub(crate) fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Password {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Password(…)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_password_never_shows_itself() {
        let p = Password::new("hunter2").unwrap();
        assert_eq!(format!("{p:?}"), "Password(…)");
        let m = crate::ToWorker::Open { doc: 1, path: "/a.pdf".into(), password: Some(p.clone()) };
        assert!(!format!("{m:?}").contains("hunter2"));
        assert_eq!(p.expose(), "hunter2");
    }

    #[test]
    fn what_cant_be_a_password_isnt() {
        assert!(Password::new("").is_none());
        assert!(Password::new("a\0b").is_none());
        assert!(Password::new(" ").is_some(), "a space is a password");
    }
}
