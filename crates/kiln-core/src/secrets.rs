//! Secrets: a named-secret store, and a sealing key kept in one.
//!
//! - [`SecretStore`]: get/set/delete a secret named by `(service, account)`,
//!   the shape of a macOS Keychain generic password.
//! - Backends:
//!   - `KeychainStore` (feature `keychain`): the macOS Keychain. On other
//!     platforms it is a stub where every call is [`ErrorKind::Unsupported`]
//!     (no app has a Linux store yet).
//!   - [`MemoryStore`]: in memory, for tests and development. Never touches
//!     the system.
//! - [`Sealed`]: the key an app seals values in its own database with. The
//!   key's secret lives in a store (read, or created on first use, then cached
//!   for the life of the process) or is fixed (tests). The cipher is the
//!   app's: a [`Codec`] says how a stored secret becomes a key, how a new
//!   secret is made, and how a value is sealed and opened.
//!
//! Nothing here names an app: services, accounts and codecs come from the app.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::{Arc, Mutex};

/// What kind of failure an [`Error`] is
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    /// There is no such secret (`get` never returns this: it returns `Ok(None)`)
    NotFound,
    /// This platform has no store of this kind
    Unsupported,
    /// The store failed or refused (locked, denied, ...)
    Store,
    /// A sealed value could not be opened (wrong key or corrupt data)
    Open,
    /// No sealing key could be had from the store
    NoKey,
}

/// A secret store or sealing failure. Its text is the platform's own
/// message when there is one (the Keychain's, say), unchanged.
#[derive(Debug)]
pub struct Error {
    kind: ErrorKind,
    code: Option<i32>,
    source: Option<Box<dyn std::error::Error + Send + Sync>>,
    message: Option<String>,
}

impl Error {
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Error {
        Error { kind, code: None, source: None, message: Some(message.into()) }
    }

    /// A platform error, shown with its own text. `code` is the platform's
    /// status (an `OSStatus` on macOS) when it has one.
    pub fn platform(kind: ErrorKind, code: Option<i32>, source: impl std::error::Error + Send + Sync + 'static) -> Error {
        Error { kind, code, source: Some(Box::new(source)), message: None }
    }

    pub fn unsupported() -> Error {
        Error::new(ErrorKind::Unsupported, "no keychain on this platform")
    }

    pub fn kind(&self) -> ErrorKind {
        self.kind
    }

    /// The platform's status code, if any
    pub fn code(&self) -> Option<i32> {
        self.code
    }

    pub fn is_not_found(&self) -> bool {
        self.kind == ErrorKind::NotFound
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (&self.source, &self.message) {
            (Some(s), _) => fmt::Display::fmt(s, f),
            (None, Some(m)) => f.write_str(m),
            (None, None) => write!(f, "{:?}", self.kind),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.source.as_deref().map(|s| s as &(dyn std::error::Error + 'static))
    }
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Named secrets, in the shape of a Keychain generic password: a service
/// (what the secret is for) and an account (which one of those)
pub trait SecretStore: Send + Sync {
    /// The secret, or `Ok(None)` when there is no such item
    fn get(&self, service: &str, account: &str) -> Result<Option<Vec<u8>>>;

    /// Whether there is such an item, without reading the secret. (The
    /// Keychain may ask the user before an app reads one, and the call waits
    /// for the answer. This never asks.)
    fn contains(&self, service: &str, account: &str) -> Result<bool> {
        Ok(self.get(service, account)?.is_some())
    }

    /// Any one secret under `service`, whatever its account (for items an
    /// older build saved under another account name). `Ok(None)` when there
    /// is none. Stores that can't search return `Ok(None)`.
    fn find_service(&self, service: &str) -> Result<Option<Vec<u8>>> {
        let _ = service;
        Ok(None)
    }

    /// Create or replace the secret
    fn set(&self, service: &str, account: &str, secret: &[u8]) -> Result<()>;

    /// Remove the secret. A missing item is an error ([`Error::is_not_found`]),
    /// as the Keychain reports it.
    fn delete(&self, service: &str, account: &str) -> Result<()>;
}

impl<S: SecretStore + ?Sized> SecretStore for Arc<S> {
    fn get(&self, service: &str, account: &str) -> Result<Option<Vec<u8>>> {
        (**self).get(service, account)
    }
    fn contains(&self, service: &str, account: &str) -> Result<bool> {
        (**self).contains(service, account)
    }
    fn find_service(&self, service: &str) -> Result<Option<Vec<u8>>> {
        (**self).find_service(service)
    }
    fn set(&self, service: &str, account: &str, secret: &[u8]) -> Result<()> {
        (**self).set(service, account, secret)
    }
    fn delete(&self, service: &str, account: &str) -> Result<()> {
        (**self).delete(service, account)
    }
}

/// Secrets in memory, for tests and development. `find_service` returns the
/// item with the smallest account name.
#[derive(Default)]
pub struct MemoryStore {
    items: Mutex<BTreeMap<(String, String), Vec<u8>>>,
}

impl MemoryStore {
    pub fn new() -> MemoryStore {
        MemoryStore::default()
    }

    fn items(&self) -> std::sync::MutexGuard<'_, BTreeMap<(String, String), Vec<u8>>> {
        self.items.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl SecretStore for MemoryStore {
    fn get(&self, service: &str, account: &str) -> Result<Option<Vec<u8>>> {
        Ok(self.items().get(&(service.to_string(), account.to_string())).cloned())
    }
    fn find_service(&self, service: &str) -> Result<Option<Vec<u8>>> {
        Ok(self.items().iter().find(|((s, _), _)| s == service).map(|(_, v)| v.clone()))
    }
    fn set(&self, service: &str, account: &str, secret: &[u8]) -> Result<()> {
        self.items().insert((service.to_string(), account.to_string()), secret.to_vec());
        Ok(())
    }
    fn delete(&self, service: &str, account: &str) -> Result<()> {
        match self.items().remove(&(service.to_string(), account.to_string())) {
            Some(_) => Ok(()),
            None => Err(Error::new(ErrorKind::NotFound, "no such secret")),
        }
    }
}

#[cfg(feature = "keychain")]
pub use keychain::KeychainStore;

/// The macOS Keychain (generic passwords). Elsewhere a stub: every call is
/// [`ErrorKind::Unsupported`] ("no keychain on this platform").
#[cfg(feature = "keychain")]
mod keychain {
    /// The login Keychain's generic passwords (macOS); a stub elsewhere
    #[derive(Clone, Copy, Debug, Default)]
    pub struct KeychainStore;

    #[cfg(target_os = "macos")]
    mod mac {
        use super::super::{Error, ErrorKind, Result, SecretStore};
        use super::KeychainStore;
        use security_framework::item::{ItemClass, ItemSearchOptions, SearchResult};
        use security_framework::passwords::{delete_generic_password, get_generic_password, set_generic_password};

        const ERR_SEC_ITEM_NOT_FOUND: i32 = -25300;

        fn err(e: security_framework::base::Error) -> Error {
            let kind = if e.code() == ERR_SEC_ITEM_NOT_FOUND { ErrorKind::NotFound } else { ErrorKind::Store };
            Error::platform(kind, Some(e.code()), e)
        }

        impl SecretStore for KeychainStore {
            fn get(&self, service: &str, account: &str) -> Result<Option<Vec<u8>>> {
                match get_generic_password(service, account) {
                    Ok(pw) => Ok(Some(pw)),
                    Err(e) if e.code() == ERR_SEC_ITEM_NOT_FOUND => Ok(None),
                    Err(e) => Err(err(e)),
                }
            }

            fn contains(&self, service: &str, account: &str) -> Result<bool> {
                let found = ItemSearchOptions::new()
                    .class(ItemClass::generic_password())
                    .service(service)
                    .account(account)
                    .load_attributes(true)
                    .limit(1)
                    .search();
                match found {
                    Ok(results) => Ok(!results.is_empty()),
                    Err(e) if e.code() == ERR_SEC_ITEM_NOT_FOUND => Ok(false),
                    Err(e) => Err(err(e)),
                }
            }

            fn find_service(&self, service: &str) -> Result<Option<Vec<u8>>> {
                let found = ItemSearchOptions::new()
                    .class(ItemClass::generic_password())
                    .service(service)
                    .load_data(true)
                    .limit(1)
                    .search();
                match found {
                    Ok(results) => Ok(results.into_iter().find_map(|r| match r {
                        SearchResult::Data(d) => Some(d),
                        _ => None,
                    })),
                    Err(e) if e.code() == ERR_SEC_ITEM_NOT_FOUND => Ok(None),
                    Err(e) => Err(err(e)),
                }
            }

            fn set(&self, service: &str, account: &str, secret: &[u8]) -> Result<()> {
                set_generic_password(service, account, secret).map_err(err)
            }

            fn delete(&self, service: &str, account: &str) -> Result<()> {
                delete_generic_password(service, account).map_err(err)
            }
        }
    }

    #[cfg(not(target_os = "macos"))]
    impl super::SecretStore for KeychainStore {
        fn get(&self, _service: &str, _account: &str) -> super::Result<Option<Vec<u8>>> {
            Err(super::Error::unsupported())
        }
        fn find_service(&self, _service: &str) -> super::Result<Option<Vec<u8>>> {
            Err(super::Error::unsupported())
        }
        fn set(&self, _service: &str, _account: &str, _secret: &[u8]) -> super::Result<()> {
            Err(super::Error::unsupported())
        }
        fn delete(&self, _service: &str, _account: &str) -> super::Result<()> {
            Err(super::Error::unsupported())
        }
    }
}

/// An app's cipher for values it seals into its own storage
pub trait Codec: Send + Sync {
    type Key: Copy + Send + Sync;
    /// The key a stored secret stands for (a KDF over a password, say)
    fn derive(&self, secret: &[u8]) -> Self::Key;
    /// A new secret, for a store that has none yet
    fn new_secret(&self) -> Vec<u8>;
    fn seal(&self, key: &Self::Key, plaintext: &[u8]) -> Vec<u8>;
    fn open(&self, key: &Self::Key, sealed: &[u8]) -> Result<Vec<u8>>;
}

/// Why [`Sealed::key`] has no key
#[derive(Debug)]
pub enum KeyError {
    /// Looking the secret up failed
    Find(Error),
    /// There was none, and creating one failed
    Create(Error),
}

impl fmt::Display for KeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            KeyError::Find(e) | KeyError::Create(e) => fmt::Display::fmt(e, f),
        }
    }
}

impl std::error::Error for KeyError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            KeyError::Find(e) | KeyError::Create(e) => Some(e),
        }
    }
}

enum Source<K> {
    Fixed(K),
    Stored {
        store: Arc<dyn SecretStore>,
        service: String,
        account: String,
        any_account: bool,
        /// None until first use; Some(None) once a create-path lookup failed
        slot: Mutex<Option<Option<K>>>,
    },
}

/// A sealing key and the codec it is for
pub struct Sealed<C: Codec> {
    codec: C,
    source: Source<C::Key>,
}

impl<C: Codec> Sealed<C> {
    /// The key whose secret is `service`/`account` in `store`, made (with
    /// [`Codec::new_secret`]) the first time a write needs it
    pub fn stored(codec: C, store: Arc<dyn SecretStore>, service: &str, account: &str) -> Sealed<C> {
        Sealed {
            codec,
            source: Source::Stored {
                store,
                service: service.to_string(),
                account: account.to_string(),
                any_account: false,
                slot: Mutex::new(None),
            },
        }
    }

    /// When `service`/`account` is missing, use any item under `service`
    /// before creating one (an older build saved it under another account)
    pub fn or_any_account(mut self) -> Sealed<C> {
        if let Source::Stored { any_account, .. } = &mut self.source {
            *any_account = true;
        }
        self
    }

    /// A fixed key from `secret` (tests, or an app that manages the secret itself)
    pub fn fixed(codec: C, secret: &[u8]) -> Sealed<C> {
        let key = codec.derive(secret);
        Sealed { codec, source: Source::Fixed(key) }
    }

    pub fn codec(&self) -> &C {
        &self.codec
    }

    /// The key. `create`: make the secret when the store has none (a write);
    /// otherwise a missing secret is `Ok(None)` (a read).
    ///
    /// Read from the store once and kept for the life of the process. A
    /// missing secret is not kept after a read (a later write may create it).
    /// A failure while `create` is kept as "no key": later reads return
    /// `Ok(None)` without asking the store again, and only a later `create`
    /// asks again.
    pub fn key(&self, create: bool) -> Result<Option<C::Key>, KeyError> {
        let (store, service, account, any_account, slot) = match &self.source {
            Source::Fixed(k) => return Ok(Some(*k)),
            Source::Stored { store, service, account, any_account, slot } => (store, service, account, *any_account, slot),
        };
        let mut slot = slot.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(k) = *slot {
            if k.is_some() || !create {
                return Ok(k);
            }
        }
        let found = match store.get(service, account) {
            Ok(None) if any_account => store.find_service(service),
            other => other,
        };
        let k = match found {
            Ok(Some(secret)) => Ok(Some(self.codec.derive(&secret))),
            Ok(None) if create => {
                let secret = self.codec.new_secret();
                match store.set(service, account, &secret) {
                    Ok(()) => Ok(Some(self.codec.derive(&secret))),
                    Err(e) => Err(KeyError::Create(e)),
                }
            }
            Ok(None) => Ok(None),
            Err(e) => Err(KeyError::Find(e)),
        };
        // A missing secret is not kept when we were only reading: a later
        // write may create it
        let kept = k.as_ref().ok().copied().flatten();
        if kept.is_some() || create {
            *slot = Some(kept);
        }
        k
    }

    /// `plaintext` sealed with the key (made if needed). Never falls back to
    /// plaintext: no key is an error.
    pub fn seal(&self, plaintext: &[u8]) -> Result<Vec<u8>> {
        match self.key(true) {
            Ok(Some(k)) => Ok(self.codec.seal(&k, plaintext)),
            Ok(None) => Err(Error::new(ErrorKind::NoKey, "no sealing key")),
            Err(KeyError::Find(e) | KeyError::Create(e)) => Err(e),
        }
    }

    /// A sealed value opened with the key
    pub fn open(&self, sealed: &[u8]) -> Result<Vec<u8>> {
        match self.key(false) {
            Ok(Some(k)) => self.codec.open(&k, sealed),
            Ok(None) => Err(Error::new(ErrorKind::NoKey, "no sealing key")),
            Err(KeyError::Find(e) | KeyError::Create(e)) => Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// XOR with a one-byte key: enough to see which key sealed a value
    struct Xor;

    impl Codec for Xor {
        type Key = u8;
        fn derive(&self, secret: &[u8]) -> u8 {
            secret.iter().fold(0, |a, b| a ^ b)
        }
        fn new_secret(&self) -> Vec<u8> {
            vec![0x5a]
        }
        fn seal(&self, key: &u8, plaintext: &[u8]) -> Vec<u8> {
            plaintext.iter().map(|b| b ^ key).collect()
        }
        fn open(&self, key: &u8, sealed: &[u8]) -> Result<Vec<u8>> {
            Ok(sealed.iter().map(|b| b ^ key).collect())
        }
    }

    /// A store that counts calls and can be made to fail
    #[derive(Default)]
    struct Flaky {
        inner: MemoryStore,
        fail_get: std::sync::atomic::AtomicBool,
        fail_set: std::sync::atomic::AtomicBool,
        gets: AtomicUsize,
        finds: AtomicUsize,
        sets: AtomicUsize,
    }

    impl SecretStore for Flaky {
        fn get(&self, s: &str, a: &str) -> Result<Option<Vec<u8>>> {
            self.gets.fetch_add(1, Ordering::SeqCst);
            if self.fail_get.load(Ordering::SeqCst) {
                return Err(Error::new(ErrorKind::Store, "locked"));
            }
            self.inner.get(s, a)
        }
        fn find_service(&self, s: &str) -> Result<Option<Vec<u8>>> {
            self.finds.fetch_add(1, Ordering::SeqCst);
            self.inner.find_service(s)
        }
        fn set(&self, s: &str, a: &str, v: &[u8]) -> Result<()> {
            self.sets.fetch_add(1, Ordering::SeqCst);
            if self.fail_set.load(Ordering::SeqCst) {
                return Err(Error::new(ErrorKind::Store, "denied"));
            }
            self.inner.set(s, a, v)
        }
        fn delete(&self, s: &str, a: &str) -> Result<()> {
            self.inner.delete(s, a)
        }
    }

    #[test]
    fn memory_store_round_trips() {
        let m = MemoryStore::new();
        assert_eq!(m.get("svc", "acct").unwrap(), None);
        m.set("svc", "acct", b"pw").unwrap();
        assert_eq!(m.get("svc", "acct").unwrap(), Some(b"pw".to_vec()));
        assert_eq!(m.find_service("svc").unwrap(), Some(b"pw".to_vec()));
        assert_eq!(m.find_service("other").unwrap(), None);
        assert!(m.contains("svc", "acct").unwrap() && !m.contains("svc", "another").unwrap());
        m.delete("svc", "acct").unwrap();
        assert!(m.delete("svc", "acct").unwrap_err().is_not_found());
        assert_eq!(m.get("svc", "acct").unwrap(), None);
    }

    #[test]
    fn a_read_does_not_create_and_does_not_keep_a_missing_key() {
        let store = Arc::new(Flaky::default());
        let s = Sealed::stored(Xor, store.clone(), "svc", "acct");
        assert_eq!(s.key(false).unwrap(), None);
        assert_eq!(s.key(false).unwrap(), None);
        assert_eq!(store.gets.load(Ordering::SeqCst), 2, "a missing key is asked for again");
        assert_eq!(store.sets.load(Ordering::SeqCst), 0);
        // A write creates it, and it is kept from then on
        assert_eq!(s.key(true).unwrap(), Some(0x5a));
        assert_eq!(store.inner.get("svc", "acct").unwrap(), Some(vec![0x5a]));
        assert_eq!(s.key(false).unwrap(), Some(0x5a));
        assert_eq!(store.gets.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn an_existing_secret_is_read_once() {
        let store = Arc::new(Flaky::default());
        store.inner.set("svc", "acct", &[1, 2]).unwrap();
        let s = Sealed::stored(Xor, store.clone(), "svc", "acct");
        assert_eq!(s.key(false).unwrap(), Some(3));
        assert_eq!(s.key(true).unwrap(), Some(3));
        assert_eq!(store.gets.load(Ordering::SeqCst), 1);
        assert_eq!(store.sets.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn any_account_falls_back_to_the_service() {
        let store = Arc::new(Flaky::default());
        store.inner.set("svc", "old name", &[7]).unwrap();
        let exact = Sealed::stored(Xor, store.clone(), "svc", "acct");
        assert_eq!(exact.key(false).unwrap(), None);
        assert_eq!(store.finds.load(Ordering::SeqCst), 0);
        let any = Sealed::stored(Xor, store.clone(), "svc", "acct").or_any_account();
        assert_eq!(any.key(true).unwrap(), Some(7));
        assert_eq!(store.finds.load(Ordering::SeqCst), 1);
        assert_eq!(store.sets.load(Ordering::SeqCst), 0, "found under the old name, not created");
    }

    #[test]
    fn a_failed_create_path_is_kept_for_reads_and_retried_by_writes() {
        let store = Arc::new(Flaky::default());
        store.fail_get.store(true, Ordering::SeqCst);
        let s = Sealed::stored(Xor, store.clone(), "svc", "acct");
        assert!(matches!(s.key(true), Err(KeyError::Find(_))));
        // Kept as "no key" for reads: the store is not asked again
        assert_eq!(s.key(false).unwrap(), None);
        assert_eq!(store.gets.load(Ordering::SeqCst), 1);
        // A write asks again
        store.fail_get.store(false, Ordering::SeqCst);
        store.fail_set.store(true, Ordering::SeqCst);
        assert!(matches!(s.key(true), Err(KeyError::Create(_))));
        assert_eq!(store.gets.load(Ordering::SeqCst), 2);
        store.fail_set.store(false, Ordering::SeqCst);
        assert_eq!(s.key(true).unwrap(), Some(0x5a));
    }

    #[test]
    fn a_failed_read_is_not_kept() {
        let store = Arc::new(Flaky::default());
        store.fail_get.store(true, Ordering::SeqCst);
        let s = Sealed::stored(Xor, store.clone(), "svc", "acct");
        assert!(matches!(s.key(false), Err(KeyError::Find(_))));
        assert!(matches!(s.key(false), Err(KeyError::Find(_))));
        assert_eq!(store.gets.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn seal_and_open_never_fall_back_to_plaintext() {
        let s = Sealed::fixed(Xor, &[0x0f]);
        let sealed = s.seal(b"abc").unwrap();
        assert_ne!(sealed, b"abc");
        assert_eq!(s.open(&sealed).unwrap(), b"abc");

        let store = Arc::new(Flaky::default());
        store.fail_get.store(true, Ordering::SeqCst);
        let s = Sealed::stored(Xor, store, "svc", "acct");
        assert_eq!(s.seal(b"abc").unwrap_err().kind(), ErrorKind::Store);
        assert_eq!(s.open(b"abc").unwrap_err().kind(), ErrorKind::NoKey);
    }

    #[test]
    fn errors_show_the_platform_text() {
        let io = std::io::Error::other("User interaction is not allowed.");
        let e = Error::platform(ErrorKind::Store, Some(-25308), io);
        assert_eq!(e.to_string(), "User interaction is not allowed.");
        assert_eq!(e.code(), Some(-25308));
        assert_eq!(Error::unsupported().to_string(), "no keychain on this platform");
    }

    #[cfg(all(feature = "keychain", not(target_os = "macos")))]
    #[test]
    fn the_keychain_is_a_stub_off_macos() {
        let k = KeychainStore;
        assert_eq!(k.get("s", "a").unwrap_err().kind(), ErrorKind::Unsupported);
        assert_eq!(k.find_service("s").unwrap_err().kind(), ErrorKind::Unsupported);
        assert_eq!(k.set("s", "a", b"x").unwrap_err().kind(), ErrorKind::Unsupported);
        assert_eq!(k.delete("s", "a").unwrap_err().kind(), ErrorKind::Unsupported);
    }
}
