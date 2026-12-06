//! Turning the server's state into a Gmail-style history entry.
//!
//! IMAP has no history log, so each delta compares two snapshots: the
//! location map (every copy on the server, just rescanned) against what the
//! store holds. That makes the delta self-healing: if applying it fails
//! halfway, the next one reports whatever is still different, and nothing
//! needs committing on the IMAP side.
//!
//! - added: keys first seen by a delta scan (`announced = 0`) that the store
//!   doesn't hold yet. Keys from the initial scan are backfill's to fetch.
//! - deleted: synced rows whose key has no copy left on the server.
//! - label changes: rows whose folder/flags differ from what the copies say
//!   (IMPORTANT is carried over from the row: it comes from the content),
//!   except messages with an outbox action still owed to the server (the
//!   server hasn't caught up with the user yet; reporting would undo it).

use super::mailboxes::{labels_for, Role};
use crate::db::{ImapCopyRole, LabelState};
use crate::google::gmail::{labels_to_state, HistoryEntry};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Delta {
    pub entry: HistoryEntry,
    /// Keys the store now holds that were still marked unannounced
    pub now_announced: Vec<String>,
}

/// Labels per key from the location map
pub fn labels_by_key(copies: &[ImapCopyRole]) -> HashMap<String, Vec<String>> {
    let mut grouped: HashMap<&str, Vec<(Role, u8)>> = HashMap::new();
    for c in copies {
        grouped.entry(c.key.as_str()).or_default().push((c.role, c.flags));
    }
    grouped.into_iter().map(|(k, v)| (k.to_string(), labels_for(&v))).collect()
}

pub fn compute(copies: &[ImapCopyRole], stored: &[(String, LabelState)], held: &HashSet<String>, busy: &HashSet<String>) -> Delta {
    let labels = labels_by_key(copies);
    let unannounced: HashSet<&str> = copies.iter().filter(|c| !c.announced).map(|c| c.key.as_str()).collect();
    let mut entry = HistoryEntry::default();
    let mut now_announced = Vec::new();
    let mut added: Vec<&str> = unannounced.iter().copied().filter(|k| !held.contains(*k)).collect();
    added.sort();
    entry.messages_added = added.into_iter().map(str::to_string).collect();
    let mut announced: Vec<&str> = unannounced.iter().copied().filter(|k| held.contains(*k)).collect();
    announced.sort();
    now_announced.extend(announced.into_iter().map(str::to_string));
    for (key, state) in stored {
        match labels.get(key) {
            None => entry.messages_deleted.push(key.clone()),
            Some(l) if !busy.contains(key) => {
                let next = labels_to_state(l);
                // `important` has no IMAP counterpart: keep whatever the row says
                if (next.folder, next.seen, next.flagged) != (state.folder, state.seen, state.flagged) {
                    let mut l = l.clone();
                    if state.important {
                        l.push("IMPORTANT".into());
                    }
                    entry.label_changes.push((key.clone(), l));
                }
            }
            Some(_) => {}
        }
    }
    entry.messages_deleted.sort();
    entry.label_changes.sort();
    Delta { entry, now_announced }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imap::mailboxes::flag::*;
    use crate::types::Folder;

    fn copy(key: &str, role: &str, flags: u8, announced: bool) -> ImapCopyRole {
        ImapCopyRole { key: key.into(), role: Role::parse(role).unwrap(), flags, announced }
    }

    fn st(folder: Folder, seen: bool, flagged: bool) -> LabelState {
        LabelState { folder, seen, flagged, important: false }
    }

    #[test]
    fn reports_new_gone_moved_and_reflagged_mail() {
        let copies = vec![
            copy("same", "inbox", SEEN, true),
            copy("moved", "archive", SEEN, true),
            copy("read-elsewhere", "inbox", SEEN | FLAGGED, true),
            copy("new", "inbox", 0, false),
            copy("backfill-later", "inbox", 0, true),
            copy("fetched", "inbox", 0, false),
        ];
        let stored = vec![
            ("same".to_string(), st(Folder::Inbox, true, false)),
            ("moved".to_string(), st(Folder::Inbox, true, false)),
            ("read-elsewhere".to_string(), st(Folder::Inbox, false, false)),
            ("gone".to_string(), st(Folder::Inbox, true, false)),
            ("fetched".to_string(), st(Folder::Inbox, false, false)),
        ];
        let held: HashSet<String> = stored.iter().map(|(k, _)| k.clone()).collect();
        let d = compute(&copies, &stored, &held, &HashSet::new());
        assert_eq!(d.entry.messages_added, vec!["new"]);
        assert_eq!(d.entry.messages_deleted, vec!["gone"]);
        assert_eq!(
            d.entry.label_changes,
            vec![("moved".to_string(), vec![]), ("read-elsewhere".to_string(), vec!["INBOX".to_string(), "STARRED".to_string()])]
        );
        assert_eq!(d.now_announced, vec!["fetched"]);
    }

    #[test]
    fn label_changes_keep_a_row_important() {
        let copies = vec![copy("a", "archive", SEEN, true)];
        let stored = vec![("a".to_string(), LabelState { important: true, ..st(Folder::Inbox, true, false) })];
        let held: HashSet<String> = ["a".to_string()].into();
        let d = compute(&copies, &stored, &held, &HashSet::new());
        assert_eq!(d.entry.label_changes, vec![("a".to_string(), vec!["IMPORTANT".to_string()])]);
        assert!(labels_to_state(&d.entry.label_changes[0].1).important);
    }

    #[test]
    fn pending_actions_hold_back_label_changes_but_not_deletions() {
        let copies = vec![copy("a", "inbox", SEEN, true)];
        let stored = vec![("a".to_string(), st(Folder::Archive, true, false)), ("b".to_string(), st(Folder::Archive, true, false))];
        let held: HashSet<String> = stored.iter().map(|(k, _)| k.clone()).collect();
        let busy: HashSet<String> = ["a".to_string(), "b".to_string()].into();
        let d = compute(&copies, &stored, &held, &busy);
        assert!(d.entry.label_changes.is_empty());
        assert_eq!(d.entry.messages_deleted, vec!["b"]);
    }

    #[test]
    fn a_message_in_two_mailboxes_is_one_message() {
        let copies = vec![copy("me", "sent", SEEN, true), copy("me", "inbox", 0, true)];
        let labels = labels_by_key(&copies);
        assert_eq!(labels_to_state(&labels["me"]), st(Folder::Inbox, false, false));
        let stored = vec![("me".to_string(), st(Folder::Inbox, false, false))];
        let held: HashSet<String> = ["me".to_string()].into();
        assert_eq!(compute(&copies, &stored, &held, &HashSet::new()), Delta::default());
    }
}
