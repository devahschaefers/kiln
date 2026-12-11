//! The system address book, read-only. On macOS this is Contacts.app's data
//! through the Contacts framework (the user is asked once; a denial is
//! remembered by the system and simply means no contacts). Elsewhere there is
//! none and every call answers empty.
//!
//! Only names and email addresses are read.

#[cfg(target_os = "macos")]
mod macos;

/// One person (or company) from the address book
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SystemContact {
    /// "Given Family", else the nickname, else the organization; may be empty
    pub name: String,
    /// As stored (not lowercased), in the card's order
    pub emails: Vec<String>,
}

/// Where the app stands with the address book
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// Never asked: [`request_access`] shows the system prompt
    NotDetermined,
    Granted,
    /// Denied or restricted; only System Settings can change it
    Denied,
    /// No address book here (not macOS, or a binary without a usage
    /// description, which the system would kill for asking)
    Unavailable,
}

pub fn access() -> Access {
    #[cfg(target_os = "macos")]
    {
        macos::access()
    }
    #[cfg(not(target_os = "macos"))]
    {
        Access::Unavailable
    }
}

/// Ask for access (the system prompt, the first time only) and call `done`
/// with whether it was granted, on an arbitrary thread
pub fn request_access(done: impl FnOnce(bool) + Send + 'static) {
    #[cfg(target_os = "macos")]
    {
        macos::request_access(done)
    }
    #[cfg(not(target_os = "macos"))]
    {
        done(false)
    }
}

/// Every contact with at least one email address. Blocks (call it off the UI
/// thread); empty without access.
pub fn load() -> Vec<SystemContact> {
    #[cfg(target_os = "macos")]
    {
        if access() != Access::Granted {
            return Vec::new();
        }
        match macos::load() {
            Ok(list) => list,
            Err(err) => {
                log::warn!("[contacts] reading the address book failed: {err}");
                Vec::new()
            }
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        Vec::new()
    }
}

/// "Given Family", else the nickname, else the organization
pub fn display_name(given: &str, family: &str, nickname: &str, organization: &str) -> String {
    let full = format!("{} {}", given.trim(), family.trim()).trim().to_string();
    if !full.is_empty() {
        return full;
    }
    let other = [nickname.trim(), organization.trim()].into_iter().find(|s| !s.is_empty());
    other.unwrap_or_default().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_fall_back_from_person_to_nickname_to_company() {
        assert_eq!(display_name("Ann", "Lee", "Annie", "Acme"), "Ann Lee");
        assert_eq!(display_name("", "Lee", "", ""), "Lee");
        assert_eq!(display_name(" ", "", "Annie", "Acme"), "Annie");
        assert_eq!(display_name("", "", "", "Acme"), "Acme");
        assert_eq!(display_name("", "", "", ""), "");
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn elsewhere_there_is_no_address_book() {
        assert_eq!(access(), Access::Unavailable);
        assert!(load().is_empty());
        let (tx, rx) = std::sync::mpsc::channel();
        request_access(move |ok| tx.send(ok).unwrap());
        assert!(!rx.recv().unwrap());
    }
}
