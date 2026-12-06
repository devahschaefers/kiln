//! IMAP mailboxes as Flint folders, and server copies as Gmail-style labels.
//!
//! A mailbox gets a role from its SPECIAL-USE attribute (RFC 6154) when the
//! server offers one, else from its name (iCloud's "Sent Messages",
//! "Deleted Messages", "Junk", plus the usual spellings elsewhere). A message
//! may sit in several mailboxes at once (the copy in Sent and the copy in
//! INBOX of mail to yourself share a Message-ID and so a key); its labels are
//! the union over its copies, which [`crate::google::gmail::labels_to_state`]
//! then turns into one folder exactly as for Gmail.

use std::collections::HashSet;

/// Flag bits stored per copy
pub mod flag {
    pub const SEEN: u8 = 1;
    pub const FLAGGED: u8 = 2;
    pub const ANSWERED: u8 = 4;
    pub const DRAFT: u8 = 8;
    pub const DELETED: u8 = 16;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Role {
    Inbox,
    Archive,
    Sent,
    Drafts,
    Trash,
    Junk,
    /// Any other selectable mailbox: its mail counts as archived
    Other,
}

crate::types::text_enum!(Role, fallback = Role::Other, {
    Inbox => "inbox",
    Archive => "archive",
    Sent => "sent",
    Drafts => "drafts",
    Trash => "trash",
    Junk => "junk",
    Other => "other",
});

impl Role {
    /// The name to create when the server has no mailbox for this role (iCloud's)
    pub fn default_name(self) -> &'static str {
        match self {
            Role::Inbox => "INBOX",
            Role::Archive => "Archive",
            Role::Sent => "Sent Messages",
            Role::Drafts => "Drafts",
            Role::Trash => "Deleted Messages",
            Role::Junk => "Junk",
            Role::Other => "Archive",
        }
    }
}

/// The attributes of a LIST response that matter here
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ListedMailbox {
    pub name: String,
    pub delimiter: Option<String>,
    pub no_select: bool,
    /// SPECIAL-USE role, if the server marked one
    pub special: Option<SpecialUse>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpecialUse {
    All,
    Archive,
    Drafts,
    Flagged,
    Junk,
    Sent,
    Trash,
}

/// Name fallbacks per role, compared case-insensitively on the last
/// hierarchy level ("INBOX.Sent" on servers that nest under INBOX)
const NAMES: [(Role, &[&str]); 5] = [
    (Role::Sent, &["sent messages", "sent", "sent items", "sent mail"]),
    (Role::Trash, &["deleted messages", "trash", "deleted items", "deleted", "bin"]),
    (Role::Junk, &["junk", "spam", "junk e-mail", "junk email", "bulk mail"]),
    (Role::Archive, &["archive", "archives"]),
    (Role::Drafts, &["drafts", "draft"]),
];

/// Mailboxes never synced: virtual views of mail held elsewhere, and
/// legacy iCloud stores that aren't mail
const SKIP_NAMES: [&str; 1] = ["notes"];

fn leaf(m: &ListedMailbox) -> &str {
    match m.delimiter.as_deref().filter(|d| !d.is_empty()) {
        Some(d) => m.name.rsplit(d).next().unwrap_or(&m.name),
        None => &m.name,
    }
}

/// Which listed mailboxes to sync, and as what. One mailbox per special
/// role (attribute beats name, and the first listed wins); `\All` and
/// `\Flagged` are skipped because they only mirror mail held in others.
pub fn assign_roles(listed: &[ListedMailbox]) -> Vec<(String, Role)> {
    let mut out: Vec<(String, Role)> = Vec::new();
    let mut taken: HashSet<Role> = HashSet::new();
    let usable: Vec<&ListedMailbox> = listed
        .iter()
        .filter(|m| !m.no_select)
        .filter(|m| !matches!(m.special, Some(SpecialUse::All | SpecialUse::Flagged)))
        .filter(|m| !SKIP_NAMES.contains(&leaf(m).to_lowercase().as_str()))
        .collect();
    // INBOX is case-insensitive and always the inbox
    for m in &usable {
        if m.name.eq_ignore_ascii_case("INBOX") && taken.insert(Role::Inbox) {
            out.push((m.name.clone(), Role::Inbox));
        }
    }
    let assigned = |out: &Vec<(String, Role)>, name: &str| out.iter().any(|(n, _)| n == name);
    for m in &usable {
        let role = match m.special {
            Some(SpecialUse::Archive) => Role::Archive,
            Some(SpecialUse::Drafts) => Role::Drafts,
            Some(SpecialUse::Junk) => Role::Junk,
            Some(SpecialUse::Sent) => Role::Sent,
            Some(SpecialUse::Trash) => Role::Trash,
            _ => continue,
        };
        if !assigned(&out, &m.name) && taken.insert(role) {
            out.push((m.name.clone(), role));
        }
    }
    for m in &usable {
        if assigned(&out, &m.name) {
            continue;
        }
        let name = leaf(m).to_lowercase();
        let by_name = NAMES.iter().find(|(_, names)| names.contains(&name.as_str())).map(|(r, _)| *r);
        let role = match by_name {
            Some(r) if !taken.contains(&r) => r,
            _ => Role::Other,
        };
        if role != Role::Other {
            taken.insert(role);
        }
        out.push((m.name.clone(), role));
    }
    out
}

/// Gmail-style labels for a message from its live copies (role, flags).
/// Copies marked `\Deleted` are on their way out and don't count.
pub fn labels_for(copies: &[(Role, u8)]) -> Vec<String> {
    let live: Vec<&(Role, u8)> = copies.iter().filter(|(_, f)| f & flag::DELETED == 0).collect();
    let mut labels = Vec::new();
    let has = |r: Role| live.iter().any(|(role, _)| *role == r);
    for (role, label) in [
        (Role::Inbox, "INBOX"),
        (Role::Sent, "SENT"),
        (Role::Drafts, "DRAFT"),
        (Role::Trash, "TRASH"),
        (Role::Junk, "SPAM"),
    ] {
        if has(role) {
            labels.push(label.to_string());
        }
    }
    // Your own sent copies and drafts don't make a message unread
    if live.iter().any(|(r, f)| !matches!(r, Role::Sent | Role::Drafts) && f & flag::SEEN == 0) {
        labels.push("UNREAD".into());
    }
    if live.iter().any(|(_, f)| f & flag::FLAGGED != 0) {
        labels.push("STARRED".into());
    }
    labels
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lm(name: &str, special: Option<SpecialUse>) -> ListedMailbox {
        ListedMailbox { name: name.into(), delimiter: Some("/".into()), no_select: false, special }
    }

    #[test]
    fn icloud_names_map_without_special_use() {
        let listed = vec![
            lm("INBOX", None),
            lm("Sent Messages", None),
            lm("Deleted Messages", None),
            lm("Junk", None),
            lm("Drafts", None),
            lm("Archive", None),
            lm("Notes", None),
            lm("Receipts", None),
        ];
        assert_eq!(
            assign_roles(&listed),
            vec![
                ("INBOX".into(), Role::Inbox),
                ("Sent Messages".into(), Role::Sent),
                ("Deleted Messages".into(), Role::Trash),
                ("Junk".into(), Role::Junk),
                ("Drafts".into(), Role::Drafts),
                ("Archive".into(), Role::Archive),
                ("Receipts".into(), Role::Other),
            ]
        );
    }

    #[test]
    fn special_use_beats_names_and_virtual_folders_are_skipped() {
        let listed = vec![
            lm("inbox", None),
            lm("Sent", None),
            lm("Gesendet", Some(SpecialUse::Sent)),
            lm("All Mail", Some(SpecialUse::All)),
            lm("Starred", Some(SpecialUse::Flagged)),
            lm("Papierkorb", Some(SpecialUse::Trash)),
            ListedMailbox { name: "Folders".into(), no_select: true, ..Default::default() },
            lm("Work/Trash", None),
        ];
        assert_eq!(
            assign_roles(&listed),
            vec![
                ("inbox".into(), Role::Inbox),
                ("Gesendet".into(), Role::Sent),
                ("Papierkorb".into(), Role::Trash),
                // Sent already has a mailbox, so this one is just a folder
                ("Sent".into(), Role::Other),
                ("Work/Trash".into(), Role::Other),
            ]
        );
    }

    #[test]
    fn labels_union_over_copies() {
        use flag::*;
        let l = |c: &[(Role, u8)]| labels_for(c);
        assert_eq!(l(&[(Role::Inbox, 0)]), vec!["INBOX", "UNREAD"]);
        assert_eq!(l(&[(Role::Inbox, SEEN | FLAGGED)]), vec!["INBOX", "STARRED"]);
        // Mail to yourself: sent copy read, inbox copy not
        assert_eq!(l(&[(Role::Sent, SEEN), (Role::Inbox, 0)]), vec!["INBOX", "SENT", "UNREAD"]);
        assert_eq!(l(&[(Role::Sent, 0)]), vec!["SENT"]);
        assert_eq!(l(&[(Role::Archive, SEEN)]), Vec::<String>::new());
        assert_eq!(l(&[(Role::Other, SEEN), (Role::Inbox, SEEN | DELETED)]), Vec::<String>::new());
        assert_eq!(l(&[(Role::Junk, 0)]), vec!["SPAM", "UNREAD"]);
        assert_eq!(l(&[(Role::Drafts, DRAFT | SEEN)]), vec!["DRAFT"]);
    }
}
