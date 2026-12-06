//! Identifier newtypes. Each wraps today's stored representation (TEXT
//! for the string ids, the INTEGER rowid for the numeric ones) and keeps it
//! private, so a schema change (integer account ids, say) changes the
//! inside of one type rather than every signature, and two ids of different
//! kinds can't be passed for one another.
//!
//! The string ids share their text (`Arc<str>`): a clone is a reference
//! count, never a copy, so list rows, refs and cursors are cheap to hand
//! around. They read and write as plain TEXT (`ToSql`/`FromSql`) and as JSON
//! strings, so nothing on disk changes.

use rusqlite::types::{FromSql, FromSqlResult, ToSql, ToSqlOutput, ValueRef};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::borrow::Borrow;
use std::fmt;
use std::ops::Deref;
use std::sync::Arc;

macro_rules! text_id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
        pub struct $name(Arc<str>);

        impl $name {
            pub fn new(s: impl Into<Arc<str>>) -> Self {
                $name(s.into())
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl Deref for $name {
            type Target = str;
            fn deref(&self) -> &str {
                &self.0
            }
        }

        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                &self.0
            }
        }

        impl Borrow<str> for $name {
            fn borrow(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                fmt::Debug::fmt(&*self.0, f)
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl From<&str> for $name {
            fn from(s: &str) -> Self {
                $name(s.into())
            }
        }

        impl From<String> for $name {
            fn from(s: String) -> Self {
                $name(s.into())
            }
        }

        impl From<&String> for $name {
            fn from(s: &String) -> Self {
                $name(s.as_str().into())
            }
        }

        impl From<$name> for String {
            fn from(id: $name) -> String {
                id.0.to_string()
            }
        }

        impl PartialEq<str> for $name {
            fn eq(&self, other: &str) -> bool {
                &*self.0 == other
            }
        }

        impl PartialEq<&str> for $name {
            fn eq(&self, other: &&str) -> bool {
                &*self.0 == *other
            }
        }

        impl PartialEq<String> for $name {
            fn eq(&self, other: &String) -> bool {
                *self.0 == **other
            }
        }

        impl ToSql for $name {
            fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
                Ok(ToSqlOutput::Borrowed(ValueRef::Text(self.0.as_bytes())))
            }
        }

        impl FromSql for $name {
            fn column_result(v: ValueRef<'_>) -> FromSqlResult<Self> {
                Ok($name(v.as_str()?.into()))
            }
        }

        impl From<$name> for rusqlite::types::Value {
            fn from(id: $name) -> Self {
                rusqlite::types::Value::Text(id.0.to_string())
            }
        }

        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.serialize_str(&self.0)
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                Ok($name(String::deserialize(d)?.into()))
            }
        }
    };
}

macro_rules! row_id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(i64);

        impl $name {
            pub const fn new(id: i64) -> Self {
                $name(id)
            }

            pub const fn get(self) -> i64 {
                self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                fmt::Display::fmt(&self.0, f)
            }
        }

        impl ToSql for $name {
            fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
                self.0.to_sql()
            }
        }

        impl FromSql for $name {
            fn column_result(v: ValueRef<'_>) -> FromSqlResult<Self> {
                i64::column_result(v).map($name)
            }
        }
    };
}

text_id!(
    /// An account (`accounts.id`, a UUID today)
    AccountId
);

text_id!(
    /// A conversation within an account: Gmail's thread id, or for mail
    /// Gmail has not threaded (local mail, IMAP) the Message-ID it started
    /// with (`messages.thread_key`). A Gmail thread id (`messages.thread_id`)
    /// is the key of its conversation, so it is one of these too.
    ThreadKey
);

text_id!(
    /// A message as the server knows it (`messages.gmail_id`): Gmail's
    /// message id, or an IMAP account's stable key ('m' or 'h' and 20 hex
    /// digits; see `crate::imap`)
    RemoteId
);

text_id!(
    /// A Gmail draft (`messages.gmail_draft_id`), which wraps a draft message
    DraftId
);

text_id!(
    /// A Message-ID header value, angle brackets included
    /// (`messages.message_id_hdr`, `in_reply_to`, the entries of `refs`)
    MsgIdHeader
);

row_id!(
    /// A message row (`messages.id`, also the full-text index's rowid)
    MessageId
);

row_id!(
    /// An outbox op (`ops.id`)
    OpId
);

impl nohash_hasher::IsEnabled for MessageId {}
impl nohash_hasher::IsEnabled for OpId {}

/// A map keyed by message, hashing the row id as itself
pub type MessageMap<V> = std::collections::HashMap<MessageId, V, nohash_hasher::BuildNoHashHasher<MessageId>>;
/// A set of messages, hashing the row id as itself
pub type MessageSet = std::collections::HashSet<MessageId, nohash_hasher::BuildNoHashHasher<MessageId>>;

impl MsgIdHeader {
    /// The key of a conversation Gmail has not threaded, which is the
    /// Message-ID it started with (sharing this header's text)
    pub fn as_thread_key(&self) -> ThreadKey {
        ThreadKey(self.0.clone())
    }
}

/// A conversation in one account
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ThreadRef {
    pub account_id: AccountId,
    pub thread_key: ThreadKey,
}

impl ThreadRef {
    pub fn new(account_id: impl Into<AccountId>, thread_key: impl Into<ThreadKey>) -> Self {
        ThreadRef { account_id: account_id.into(), thread_key: thread_key.into() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_ids_are_their_text_in_sql_and_json() {
        let c = rusqlite::Connection::open_in_memory().unwrap();
        let id = MsgIdHeader::from("<a@b>");
        let back: MsgIdHeader = c.query_row("SELECT ?", [&id], |r| r.get(0)).unwrap();
        assert_eq!(back, id);
        let as_text: String = c.query_row("SELECT ?", [&id], |r| r.get(0)).unwrap();
        assert_eq!(as_text, "<a@b>");
        assert_eq!(serde_json::to_string(&vec![id.clone()]).unwrap(), r#"["<a@b>"]"#);
        assert_eq!(serde_json::from_str::<Vec<MsgIdHeader>>(r#"["<a@b>"]"#).unwrap(), vec![id]);
    }

    #[test]
    fn message_maps_hash_the_row_id() {
        let mut m: MessageMap<&str> = MessageMap::default();
        m.insert(MessageId::new(7), "seven");
        assert_eq!(m.get(&MessageId::new(7)), Some(&"seven"));
        let s: MessageSet = [MessageId::new(1), MessageId::new(2)].into_iter().collect();
        assert!(s.contains(&MessageId::new(2)) && !s.contains(&MessageId::new(3)));
    }

    #[test]
    fn clones_share_their_text() {
        let a = AccountId::from("acct");
        let b = a.clone();
        assert!(std::ptr::eq(a.as_str(), b.as_str()));
        assert_eq!(std::mem::size_of::<AccountId>(), 16);
        assert_eq!(std::mem::size_of::<Option<AccountId>>(), 16);
    }
}
