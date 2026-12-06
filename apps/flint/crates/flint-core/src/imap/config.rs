//! Server settings of an IMAP account. Generic host/port/security so other
//! providers can be added; iCloud is the one preset for now.

use crate::types::Provider;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Security {
    /// TLS from the first byte (IMAP 993, SMTP 465)
    Tls,
    /// Plain connect, then STARTTLS (SMTP 587)
    StartTls,
    /// No encryption: local test servers only, never offered in the UI
    Plain,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImapConfig {
    /// `Icloud` or `Imap`
    pub provider: Provider,
    pub email: String,
    pub imap_host: String,
    pub imap_port: u16,
    pub imap_security: Security,
    /// What LOGIN takes; filled in by the login check (iCloud accepts the
    /// name part of the address or, failing that, the whole address)
    pub imap_username: String,
    pub smtp_host: String,
    pub smtp_port: u16,
    pub smtp_security: Security,
    pub smtp_username: String,
    /// The server may file sent mail in Sent by itself (look for the copy
    /// before appending one); false: always append
    #[serde(default)]
    pub server_may_save_sent: bool,
}

pub const ICLOUD_DOMAINS: [&str; 3] = ["icloud.com", "me.com", "mac.com"];

impl ImapConfig {
    /// Apple's published settings: imap.mail.me.com:993 (TLS) and
    /// smtp.mail.me.com:587 (STARTTLS), app-specific password
    pub fn icloud(email: &str) -> ImapConfig {
        let email = email.trim().to_lowercase();
        ImapConfig {
            provider: Provider::Icloud,
            imap_host: "imap.mail.me.com".into(),
            imap_port: 993,
            imap_security: Security::Tls,
            imap_username: email.clone(),
            smtp_host: "smtp.mail.me.com".into(),
            smtp_port: 587,
            smtp_security: Security::StartTls,
            smtp_username: email.clone(),
            server_may_save_sent: true,
            email,
        }
    }

    /// LOGIN names to try, in order. Apple: "usually the name part of your
    /// iCloud Mail address … if that doesn't work, try the full address".
    pub fn login_candidates(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.provider == Provider::Icloud {
            if let Some((local, domain)) = self.email.split_once('@') {
                if ICLOUD_DOMAINS.contains(&domain) {
                    out.push(local.to_string());
                }
            }
        }
        if !out.contains(&self.imap_username) {
            out.push(self.imap_username.clone());
        }
        out
    }

    /// Debug builds only: `FLINT_IMAP_OVERRIDE=host:imap_port:smtp_port`
    /// sends an "iCloud" account to a local test server instead (plain
    /// connections, the address as login), so the UI can be tried end to
    /// end without Apple.
    pub fn with_dev_override(mut self) -> ImapConfig {
        if !cfg!(debug_assertions) {
            return self;
        }
        let Some(spec) = std::env::var("FLINT_IMAP_OVERRIDE").ok().filter(|s| !s.is_empty()) else { return self };
        let parts: Vec<&str> = spec.split(':').collect();
        if let [host, imap, smtp] = parts[..] {
            if let (Ok(imap), Ok(smtp)) = (imap.parse(), smtp.parse()) {
                log::warn!("[imap] FLINT_IMAP_OVERRIDE: using {host}:{imap}/{smtp} without TLS");
                self.provider = Provider::Imap;
                self.imap_host = host.into();
                self.smtp_host = host.into();
                self.imap_port = imap;
                self.smtp_port = smtp;
                self.imap_security = Security::Plain;
                self.smtp_security = Security::Plain;
                self.server_may_save_sent = false;
            }
        }
        self
    }
}

fn app_password_letters(p: &str) -> Option<String> {
    let letters: String = p.chars().filter(|c| !c.is_whitespace() && *c != '-').collect();
    (letters.len() == 16 && letters.chars().all(|c| c.is_ascii_alphabetic())).then(|| letters.to_ascii_lowercase())
}

/// App-specific passwords are shown as xxxx-xxxx-xxxx-xxxx; people paste
/// them with spaces instead of dashes, or in capitals. Anything else is
/// only trimmed.
pub fn normalize_app_password(p: &str) -> String {
    match app_password_letters(p) {
        Some(l) => format!("{}-{}-{}-{}", &l[0..4], &l[4..8], &l[8..12], &l[12..16]),
        None => p.trim().to_string(),
    }
}

/// Does this look like an app-specific password? (16 letters, dashes optional)
pub fn looks_like_app_password(p: &str) -> bool {
    app_password_letters(p).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icloud_preset_and_login_names() {
        let c = ImapConfig::icloud(" Emily.Parker@iCloud.com ");
        assert_eq!(c.email, "emily.parker@icloud.com");
        assert_eq!((c.imap_host.as_str(), c.imap_port, c.imap_security), ("imap.mail.me.com", 993, Security::Tls));
        assert_eq!((c.smtp_host.as_str(), c.smtp_port, c.smtp_security), ("smtp.mail.me.com", 587, Security::StartTls));
        assert_eq!(c.login_candidates(), vec!["emily.parker", "emily.parker@icloud.com"]);
        // Custom-domain addresses only work as the full address
        assert_eq!(ImapConfig::icloud("me@example.dev").login_candidates(), vec!["me@example.dev"]);
        let json = serde_json::to_string(&c).unwrap();
        assert_eq!(serde_json::from_str::<ImapConfig>(&json).unwrap(), c);
    }

    #[test]
    fn app_password_shapes() {
        assert!(looks_like_app_password("abcd-efgh-ijkl-mnop"));
        assert!(looks_like_app_password(" abcd efgh ijkl mnop "));
        assert!(looks_like_app_password("ABCDEFGHIJKLMNOP"));
        assert!(!looks_like_app_password("hunter2"));
        assert!(!looks_like_app_password("abcd-efgh-ijkl-mno1"));
        assert_eq!(normalize_app_password(" abcd efgh IJKL-mnop\n"), "abcd-efgh-ijkl-mnop");
        assert_eq!(normalize_app_password(" secret pass "), "secret pass");
    }
}
