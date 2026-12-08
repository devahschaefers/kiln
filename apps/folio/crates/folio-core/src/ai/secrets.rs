//! Where the OpenAI key is kept: only in the system's secret store.
//!
//! - macOS: the login Keychain (`kiln_core::secrets::KeychainStore`).
//! - Linux: the Secret Service (`org.freedesktop.secrets` on the session bus: GNOME Keyring,
//!   KWallet, KeePassXC), in its default collection. A locked keyring is reported as locked
//!   ([`is_locked`]), never as "no key", and unlocked only when the reader asks ([`Store::unlock`]:
//!   the desktop asks for the password).
//! - When no Secret Service is running, a sealed file under the app's data folder: the value
//!   encrypted (ChaCha20-Poly1305) with a key derived (HKDF-SHA256) from this machine's id and
//!   the user's id, salted by a random salt kept in the file (0600 in a 0700 folder): it only
//!   defeats a copy of the home folder. See
//!   [`SealedFile`] for what that does and doesn't protect against.
//! - `FOLIO_SECRETS=memory` or `FOLIO_SECRETS=file:<folder>`: development and tests, so they never
//!   touch the reader's own keyring.
//!
//! Secrets are never logged: errors carry the store's message, never the value.

use kiln_core::secrets::{Error, ErrorKind, MemoryStore, Result, SecretStore};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The item's service and account
pub const SERVICE: &str = "Folio";
pub const OPENAI_KEY: &str = "openai-api-key";
/// The ChatGPT sign-in: its registrations and tokens, one JSON record (`auth::Record`)
pub const CHATGPT: &str = "chatgpt-session";

/// A store and how to describe it to the reader ("the GNOME Keyring", "a sealed file")
pub struct Store {
    pub store: Box<dyn SecretStore>,
    pub name: String,
    /// A folder of Folio's own beside the store, for the lock held while a ChatGPT sign-in is
    /// refreshed (none for a store in memory)
    pub dir: Option<PathBuf>,
    /// Unlocks an item (by account) when its keyring is locked (the Secret Service)
    unlocker: Option<Unlocker>,
}

type Unlocker = Box<dyn Fn(&str) -> Result<()> + Send + Sync>;

/// What a locked keyring's error says ([`is_locked`])
pub const LOCKED: &str = "the keyring is locked";

/// The error for a locked keyring
pub fn locked() -> Error {
    Error::new(ErrorKind::Store, LOCKED)
}

/// Whether `e` says the keyring is locked (the key may well be there)
pub fn is_locked(e: &Error) -> bool {
    e.kind() == ErrorKind::Store && e.to_string() == LOCKED
}

impl Store {
    fn plain(store: Box<dyn SecretStore>, name: impl Into<String>, dir: Option<PathBuf>) -> Store {
        Store { store, name: name.into(), dir, unlocker: None }
    }

    /// Unlock the keyring holding `account`'s item ([`OPENAI_KEY`], [`CHATGPT`]; the desktop
    /// asks the reader for its password); Ok at once when nothing is locked or the store has no
    /// locks. Blocks: off the UI thread.
    pub fn unlock(&self, account: &str) -> Result<()> {
        self.unlocker.as_ref().map_or(Ok(()), |u| u(account))
    }
}

/// The store to use. `data_dir` holds the sealed file when there is no Secret Service.
/// It may block for a moment (connecting to the session bus): call it off the UI thread.
pub fn open(data_dir: &Path) -> Store {
    let chosen = std::env::var_os("FOLIO_SECRETS");
    if let Some(store) = chosen.as_ref().and_then(|v| development(&v.to_string_lossy())) {
        return store;
    }
    // A development run (FOLIO_ settings, no FOLIO_LIVE=1) never reads or writes the reader's
    // own keyring or sealed file: it keeps a key in memory for the run (VERIFY-M4b N-2)
    if super::net::dev_run() {
        return Store::plain(Box::new(MemoryStore::new()), "memory (a development run; FOLIO_LIVE=1 uses the keyring)", None);
    }
    #[cfg(target_os = "macos")]
    {
        return Store::plain(Box::new(kiln_core::secrets::KeychainStore), "the macOS Keychain", Some(data_dir.to_path_buf()));
    }
    #[cfg(target_os = "linux")]
    {
        match secret_service::SecretService::connect() {
            Ok(s) => {
                let name = s.name();
                let s = std::sync::Arc::new(s);
                let u = s.clone();
                return Store { store: Box::new(s), name, dir: Some(data_dir.to_path_buf()), unlocker: Some(Box::new(move |account| u.unlock_item(SERVICE, account))) };
            }
            Err(e) => log::info!("secrets: no Secret Service ({e}); using a sealed file"),
        }
    }
    #[allow(unreachable_code)]
    Store::plain(Box::new(SealedFile::new(data_dir.join("secrets"))), "a sealed file in Folio's data folder", Some(data_dir.join("secrets")))
}

/// A store in memory (tests), with `dir` for its lock files
pub fn memory(dir: Option<PathBuf>) -> Store {
    Store::plain(Box::new(MemoryStore::new()), "memory (a test)", dir)
}

/// The store `FOLIO_SECRETS` names: `memory`, `file:<folder>`, or `slow:<ms>:<store>` (that
/// store, each call held for `ms`, as a keyring waiting on its own prompt is: script/check-ask)
fn development(chosen: &str) -> Option<Store> {
    if chosen == "memory" {
        return Some(Store::plain(Box::new(MemoryStore::new()), "memory (development)", None));
    }
    if let Some(dir) = chosen.strip_prefix("file:") {
        return Some(Store::plain(Box::new(SealedFile::new(PathBuf::from(dir))), "a sealed file (development)", Some(PathBuf::from(dir))));
    }
    let (ms, rest) = chosen.strip_prefix("slow:")?.split_once(':')?;
    let inner = development(rest)?;
    let wait = std::time::Duration::from_millis(ms.parse().ok()?);
    Some(Store::plain(Box::new(Slow { inner: inner.store, wait }), inner.name, inner.dir))
}

/// A store whose every call waits a while first (development: see [`development`])
struct Slow {
    inner: Box<dyn SecretStore>,
    wait: std::time::Duration,
}

impl SecretStore for Slow {
    fn get(&self, service: &str, account: &str) -> Result<Option<Vec<u8>>> {
        std::thread::sleep(self.wait);
        self.inner.get(service, account)
    }
    fn set(&self, service: &str, account: &str, value: &[u8]) -> Result<()> {
        std::thread::sleep(self.wait);
        self.inner.set(service, account, value)
    }
    fn delete(&self, service: &str, account: &str) -> Result<()> {
        std::thread::sleep(self.wait);
        self.inner.delete(service, account)
    }
}

/// Secrets sealed in one file, `secrets.sealed`, with a key derived from this machine's id
/// (`/etc/machine-id`) and the user's id, salted by a random salt kept in the file.
///
/// What it protects against: a copy of the home folder alone (a synced or copied folder, a
/// home-only backup, a grep or a screen share) opens nothing; no second file holds a key beside
/// it. What it doesn't: the derivation adds no secret (`/etc/machine-id` is world-readable), so
/// a backup or image of `/`, anyone with the file and the machine's id, or code running as this
/// user opens it. Other users are kept out by the file mode (0600 in a 0700 folder), not by the
/// crypto. That is the case the Secret Service exists for; this store is only the fallback when
/// there is none, and Settings names it.
///
/// Builds before VERIFY-M4 kept a random key in `secrets.key` beside the file; it is read once,
/// the values sealed again with the derived key, and deleted.
pub struct SealedFile {
    dir: PathBuf,
    /// This machine's and user's ids: what the key is derived from
    machine: Vec<u8>,
    lock: Mutex<()>,
}

const NONCE: usize = 12;

/// The salt and the sealed values (name → nonce and ciphertext)
struct Sealed {
    salt: Vec<u8>,
    items: BTreeMap<String, Vec<u8>>,
}

/// This machine's id and the user's, for [`SealedFile`]
fn machine_secret() -> Vec<u8> {
    let id = ["/etc/machine-id", "/var/lib/dbus/machine-id"].iter().find_map(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
    #[cfg(unix)]
    let uid = {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata("/proc/self").map(|m| m.uid()).ok()
    };
    #[cfg(not(unix))]
    let uid: Option<u32> = None;
    let home = std::env::var_os("HOME").unwrap_or_default();
    let mut out = format!("folio-sealed\0{}\0{}\0", id.trim(), uid.map(|u| u.to_string()).unwrap_or_default()).into_bytes();
    out.extend_from_slice(home.as_encoded_bytes());
    out
}

fn open_with(key: &ring::aead::LessSafeKey, name: &str, sealed: &[u8]) -> Result<Vec<u8>> {
    use ring::aead::{Aad, Nonce};
    if sealed.len() < NONCE {
        return Err(Error::new(ErrorKind::Open, "the sealed value is damaged"));
    }
    let (n, c) = sealed.split_at(NONCE);
    let nonce = Nonce::try_assume_unique_for_key(n).map_err(|_| Error::new(ErrorKind::Open, "bad nonce"))?;
    let mut c = c.to_vec();
    let plain = key.open_in_place(nonce, Aad::from(name.as_bytes()), &mut c).map_err(|_| Error::new(ErrorKind::Open, "the sealed value can't be opened"))?;
    Ok(plain.to_vec())
}

fn seal_with(key: &ring::aead::LessSafeKey, name: &str, plain: &[u8]) -> Result<Vec<u8>> {
    use ring::aead::{Aad, Nonce};
    let mut n = [0u8; NONCE];
    fill(&mut n)?;
    let mut c = plain.to_vec();
    key.seal_in_place_append_tag(Nonce::assume_unique_for_key(n), Aad::from(name.as_bytes()), &mut c)
        .map_err(|_| Error::new(ErrorKind::Store, "sealing failed"))?;
    Ok([n.to_vec(), c].concat())
}

fn fill(b: &mut [u8]) -> Result<()> {
    use ring::rand::SecureRandom;
    ring::rand::SystemRandom::new().fill(b).map_err(|_| Error::new(ErrorKind::NoKey, "no randomness"))
}

impl SealedFile {
    pub fn new(dir: PathBuf) -> SealedFile {
        SealedFile::for_machine(dir, machine_secret())
    }

    /// As on a machine (and user) with these ids (tests)
    pub fn for_machine(dir: PathBuf, machine: Vec<u8>) -> SealedFile {
        SealedFile { dir, machine, lock: Mutex::new(()) }
    }

    fn values(&self) -> PathBuf {
        self.dir.join("secrets.sealed")
    }

    /// Where builds before VERIFY-M4 kept the sealing key
    fn old_key_path(&self) -> PathBuf {
        self.dir.join("secrets.key")
    }

    fn key(&self, salt: &[u8]) -> Result<ring::aead::LessSafeKey> {
        use ring::aead::{LessSafeKey, UnboundKey, CHACHA20_POLY1305};
        use ring::hkdf::{Salt, HKDF_SHA256};
        let prk = Salt::new(HKDF_SHA256, salt).extract(&self.machine);
        let okm = prk.expand(&[b"folio sealed secrets v2"], &CHACHA20_POLY1305).map_err(|_| Error::new(ErrorKind::NoKey, "no key"))?;
        Ok(LessSafeKey::new(UnboundKey::from(okm)))
    }

    /// The file's contents; a fresh salt and nothing sealed when there is no file. A file from
    /// an older build is sealed again here (see the type's notes).
    fn read(&self) -> Result<Sealed> {
        use base64::Engine as _;
        let b64 = |v: &serde_json::Value| v.as_str().and_then(|s| base64::engine::general_purpose::STANDARD.decode(s).ok());
        let text = match std::fs::read_to_string(self.values()) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let mut salt = vec![0u8; 16];
                fill(&mut salt)?;
                return Ok(Sealed { salt, items: BTreeMap::new() });
            }
            Err(e) => return Err(Error::platform(ErrorKind::Store, None, e)),
        };
        let v: serde_json::Value = serde_json::from_str(&text).map_err(|_| Error::new(ErrorKind::Open, "the sealed file is damaged"))?;
        let items = |o: &serde_json::Value| -> BTreeMap<String, Vec<u8>> { o.as_object().into_iter().flatten().filter_map(|(k, v)| Some((k.clone(), b64(v)?))).collect() };
        if v["version"].as_u64() == Some(2) {
            let salt = b64(&v["salt"]).filter(|s| s.len() >= 16).ok_or_else(|| Error::new(ErrorKind::Open, "the sealed file is damaged"))?;
            return Ok(Sealed { salt, items: items(&v["items"]) });
        }
        self.migrate(items(&v))
    }

    /// Seal an older build's values with the derived key, and delete the old key file
    fn migrate(&self, old: BTreeMap<String, Vec<u8>>) -> Result<Sealed> {
        use ring::aead::{LessSafeKey, UnboundKey, CHACHA20_POLY1305};
        let mut salt = vec![0u8; 16];
        fill(&mut salt)?;
        let mut new = Sealed { salt, items: BTreeMap::new() };
        if !old.is_empty() {
            let bytes = std::fs::read(self.old_key_path()).map_err(|_| Error::new(ErrorKind::NoKey, "the sealing key is missing"))?;
            let old_key = UnboundKey::new(&CHACHA20_POLY1305, &bytes).map(LessSafeKey::new).map_err(|_| Error::new(ErrorKind::Open, "the sealing key is damaged"))?;
            let key = self.key(&new.salt)?;
            for (name, sealed) in old {
                let plain = open_with(&old_key, &name, &sealed)?;
                new.items.insert(name.clone(), seal_with(&key, &name, &plain)?);
            }
        }
        self.write(&new)?;
        let _ = std::fs::remove_file(self.old_key_path());
        log::info!("secrets: the sealed file now uses a derived key; the old key file is gone");
        Ok(new)
    }

    fn write(&self, s: &Sealed) -> Result<()> {
        use base64::Engine as _;
        let e = |b: &[u8]| serde_json::Value::String(base64::engine::general_purpose::STANDARD.encode(b));
        let items: serde_json::Map<String, serde_json::Value> = s.items.iter().map(|(k, v)| (k.clone(), e(v))).collect();
        let doc = serde_json::json!({ "version": 2, "salt": e(&s.salt), "items": items });
        write_private(&self.values(), serde_json::to_string_pretty(&doc).unwrap_or_default().as_bytes())
    }
}

fn name(service: &str, account: &str) -> String {
    format!("{service}/{account}")
}

/// Write a file only the user can read, whole: created 0600 beside the target, then renamed
fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let err = |e: std::io::Error| Error::platform(ErrorKind::Store, None, e);
    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir).map_err(err)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    let mut f = o.open(&tmp).map_err(err)?;
    f.write_all(bytes).and_then(|_| f.sync_all()).map_err(err)?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        err(e)
    })
}

impl SecretStore for SealedFile {
    fn get(&self, service: &str, account: &str) -> Result<Option<Vec<u8>>> {
        let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let all = self.read()?;
        let n = name(service, account);
        let Some(sealed) = all.items.get(&n) else { return Ok(None) };
        open_with(&self.key(&all.salt)?, &n, sealed).map(Some)
    }

    fn set(&self, service: &str, account: &str, secret: &[u8]) -> Result<()> {
        let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut all = self.read()?;
        let n = name(service, account);
        let sealed = seal_with(&self.key(&all.salt)?, &n, secret)?;
        all.items.insert(n, sealed);
        self.write(&all)
    }

    fn delete(&self, service: &str, account: &str) -> Result<()> {
        let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut all = self.read()?;
        if all.items.remove(&name(service, account)).is_none() {
            return Err(Error::new(ErrorKind::NotFound, "no such secret"));
        }
        self.write(&all)
    }
}

#[cfg(target_os = "linux")]
pub mod secret_service {
    //! The freedesktop Secret Service API (https://specifications.freedesktop.org/secret-service-spec/latest/)
    //! over the session bus, blocking. Items carry the attributes `xdg:schema`, `service` and
    //! `account`, and a label people recognise in Seahorse or KWallet. The session uses the
    //! "plain" algorithm: the value crosses the user's own session bus unencrypted, as with
    //! most clients; the bus is not reachable by other users.

    use kiln_core::secrets::{Error, ErrorKind, Result, SecretStore};
    use std::collections::HashMap;
    use zbus::blocking::{Connection, Proxy};
    use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};

    const DEST: &str = "org.freedesktop.secrets";
    const PATH: &str = "/org/freedesktop/secrets";
    const SERVICE_IFACE: &str = "org.freedesktop.Secret.Service";
    const SCHEMA: &str = "dev.kiln.Folio.Secret";

    pub struct SecretService {
        conn: Connection,
        session: OwnedObjectPath,
    }

    /// The (session, parameters, value, content type) a Secret Service passes secrets as
    type Secret = (OwnedObjectPath, Vec<u8>, Vec<u8>, String);

    fn err(e: zbus::Error) -> Error {
        Error::platform(ErrorKind::Store, None, e)
    }

    impl SecretService {
        pub fn connect() -> Result<SecretService> {
            let conn = Connection::session().map_err(err)?;
            let svc = Proxy::new(&conn, DEST, PATH, SERVICE_IFACE).map_err(err)?;
            let (_, session): (OwnedValue, OwnedObjectPath) = svc.call("OpenSession", &("plain", Value::from(""))).map_err(err)?;
            Ok(SecretService { conn, session })
        }

        /// Who provides it ("GNOME Keyring", "KeePassXC", ...), for Settings
        pub fn name(&self) -> String {
            let dbus = Proxy::new(&self.conn, "org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus");
            let pid: Option<u32> = dbus.ok().and_then(|p| p.call("GetConnectionUnixProcessID", &(DEST,)).ok());
            let exe = pid.and_then(|p| std::fs::read_to_string(format!("/proc/{p}/comm")).ok()).map(|s| s.trim().to_string());
            match exe.as_deref() {
                Some("gnome-keyring-d") => "the GNOME Keyring".into(),
                Some(e) if e.starts_with("kwalletd") || e.starts_with("ksecretd") => "KWallet".into(),
                Some(e) if e.to_lowercase().starts_with("keepassxc") => "KeePassXC".into(),
                _ => "the system keyring".into(),
            }
        }

        fn proxy<'a>(&'a self, path: &'a str, iface: &'a str) -> Result<Proxy<'a>> {
            Proxy::new(&self.conn, DEST, path, iface).map_err(err)
        }

        fn attributes(service: &str, account: &str) -> HashMap<&'static str, String> {
            HashMap::from([("xdg:schema", SCHEMA.to_string()), ("service", service.to_string()), ("account", account.to_string())])
        }

        /// Run a prompt (the desktop asks the user, e.g. for the keyring's password) and wait
        /// for its answer. `None` when there was no prompt to run.
        fn prompt(&self, path: &ObjectPath) -> Result<Option<OwnedValue>> {
            if path.as_str() == "/" {
                return Ok(None);
            }
            let p = self.proxy(path.as_str(), "org.freedesktop.Secret.Prompt")?;
            let mut done = p.receive_signal("Completed").map_err(err)?;
            p.call_method("Prompt", &("",)).map_err(err)?;
            let msg = done.next().ok_or_else(|| Error::new(ErrorKind::Store, "the keyring's prompt went away"))?;
            let (dismissed, result): (bool, OwnedValue) = msg.body().deserialize().map_err(err)?;
            if dismissed {
                return Err(super::locked());
            }
            Ok(Some(result))
        }

        /// Unlock these objects if they are locked
        fn unlock(&self, objects: &[OwnedObjectPath]) -> Result<()> {
            if objects.is_empty() {
                return Ok(());
            }
            let svc = self.proxy(PATH, SERVICE_IFACE)?;
            let (_, prompt): (Vec<OwnedObjectPath>, OwnedObjectPath) = svc.call("Unlock", &(objects,)).map_err(err)?;
            self.prompt(&prompt)?;
            Ok(())
        }

        /// Items for this service and account: (unlocked, locked). Searched by service and
        /// account alone: GNOME Keyring doesn't match `xdg:schema` on a locked item, and the
        /// item must be found locked to be reported as locked (VERIFY-M4 M-1).
        fn search(&self, service: &str, account: &str) -> Result<(Vec<OwnedObjectPath>, Vec<OwnedObjectPath>)> {
            let svc = self.proxy(PATH, SERVICE_IFACE)?;
            let lookup = HashMap::from([("service", service.to_string()), ("account", account.to_string())]);
            svc.call("SearchItems", &(lookup,)).map_err(err)
        }

        /// Unlock the item for this service and account, if it is locked: the desktop asks for
        /// the keyring's password. A refusal is [`super::locked`].
        pub fn unlock_item(&self, service: &str, account: &str) -> Result<()> {
            let (_, locked) = self.search(service, account)?;
            self.unlock(&locked)?;
            match self.search(service, account)? {
                (_, l) if !l.is_empty() => Err(super::locked()),
                _ => Ok(()),
            }
        }

        /// Lock the default collection (tests: as after a screen lock or a timeout)
        pub fn lock_default(&self) -> Result<()> {
            let svc = self.proxy(PATH, SERVICE_IFACE)?;
            let path: OwnedObjectPath = svc.call("ReadAlias", &("default",)).map_err(err)?;
            let (_, prompt): (Vec<OwnedObjectPath>, OwnedObjectPath) = svc.call("Lock", &(vec![path],)).map_err(err)?;
            self.prompt(&prompt)?;
            Ok(())
        }

        /// Unlock the default collection with its password, as the desktop's prompt would
        /// (tests only: GNOME Keyring's own interface, no prompt)
        pub fn unlock_default_with(&self, password: &str) -> Result<()> {
            let svc = self.proxy(PATH, SERVICE_IFACE)?;
            let path: OwnedObjectPath = svc.call("ReadAlias", &("default",)).map_err(err)?;
            let s: Secret = (self.session.clone(), Vec::new(), password.as_bytes().to_vec(), "text/plain".to_string());
            let gk = self.proxy(PATH, "org.gnome.keyring.InternalUnsupportedGuiltRiddenInterface")?;
            gk.call_method("UnlockWithMasterPassword", &(path, s)).map_err(err)?;
            Ok(())
        }

        /// The default collection (the login keyring), made if there is none, unlocked
        fn collection(&self) -> Result<OwnedObjectPath> {
            let svc = self.proxy(PATH, SERVICE_IFACE)?;
            let path: OwnedObjectPath = svc.call("ReadAlias", &("default",)).map_err(err)?;
            let path = if path.as_str() == "/" {
                let props = HashMap::from([("org.freedesktop.Secret.Collection.Label", Value::from("Login"))]);
                let (made, prompt): (OwnedObjectPath, OwnedObjectPath) = svc.call("CreateCollection", &(props, "default")).map_err(err)?;
                match self.prompt(&prompt)? {
                    Some(v) => OwnedObjectPath::try_from(v).map_err(|e| err(e.into()))?,
                    None => made,
                }
            } else {
                path
            };
            self.unlock(std::slice::from_ref(&path))?;
            Ok(path)
        }
    }

    impl SecretStore for SecretService {
        /// A locked item is [`super::locked`], not "no key": unlocking is the reader's call
        fn get(&self, service: &str, account: &str) -> Result<Option<Vec<u8>>> {
            let (unlocked, locked) = self.search(service, account)?;
            let Some(item) = unlocked.into_iter().next() else { return if locked.is_empty() { Ok(None) } else { Err(super::locked()) } };
            let p = self.proxy(item.as_str(), "org.freedesktop.Secret.Item")?;
            let (_, _, value, _): Secret = p.call("GetSecret", &(&self.session,)).map_err(err)?;
            Ok(Some(value))
        }

        fn set(&self, service: &str, account: &str, secret: &[u8]) -> Result<()> {
            let coll = self.collection()?;
            let c = self.proxy(coll.as_str(), "org.freedesktop.Secret.Collection")?;
            let label = format!("{service}: OpenAI API key");
            let props: HashMap<&str, Value> = HashMap::from([
                ("org.freedesktop.Secret.Item.Label", Value::from(label)),
                ("org.freedesktop.Secret.Item.Attributes", Value::from(Self::attributes(service, account))),
            ]);
            let s: Secret = (self.session.clone(), Vec::new(), secret.to_vec(), "text/plain".to_string());
            let (_, prompt): (OwnedObjectPath, OwnedObjectPath) = c.call("CreateItem", &(props, s, true)).map_err(err)?;
            self.prompt(&prompt)?;
            Ok(())
        }

        /// Not found only when there is truly no item; a locked one is [`super::locked`]
        fn delete(&self, service: &str, account: &str) -> Result<()> {
            let (unlocked, locked) = self.search(service, account)?;
            if !locked.is_empty() {
                return Err(super::locked());
            }
            if unlocked.is_empty() {
                return Err(Error::new(ErrorKind::NotFound, "no such secret"));
            }
            for item in unlocked {
                let p = self.proxy(item.as_str(), "org.freedesktop.Secret.Item")?;
                let prompt: OwnedObjectPath = p.call("Delete", &()).map_err(err)?;
                self.prompt(&prompt)?;
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("folio-secrets-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn a_sealed_file_keeps_secrets_sealed_and_private() {
        let dir = tmp("sealed");
        let s = SealedFile::new(dir.clone());
        assert_eq!(s.get(SERVICE, OPENAI_KEY).unwrap(), None);
        s.set(SERVICE, OPENAI_KEY, b"sk-test-abcdef123456").unwrap();
        s.set(SERVICE, "other", b"second").unwrap();
        assert_eq!(s.get(SERVICE, OPENAI_KEY).unwrap().as_deref(), Some(&b"sk-test-abcdef123456"[..]));
        // A fresh store over the same folder reads it back
        assert_eq!(SealedFile::new(dir.clone()).get(SERVICE, "other").unwrap().as_deref(), Some(&b"second"[..]));
        // Nothing in plain text on disk, no key beside it, and only the user can read the file
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "only the sealed file");
        let sealed = std::fs::read(dir.join("secrets.sealed")).unwrap();
        assert!(!String::from_utf8_lossy(&sealed).contains("sk-test"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(dir.join("secrets.sealed")).unwrap().permissions().mode() & 0o777, 0o600);
            assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
        }
        // Replacing and deleting
        s.set(SERVICE, OPENAI_KEY, b"sk-new").unwrap();
        assert_eq!(s.get(SERVICE, OPENAI_KEY).unwrap().as_deref(), Some(&b"sk-new"[..]));
        s.delete(SERVICE, OPENAI_KEY).unwrap();
        assert_eq!(s.get(SERVICE, OPENAI_KEY).unwrap(), None);
        assert!(s.delete(SERVICE, OPENAI_KEY).unwrap_err().is_not_found());
        assert_eq!(s.get(SERVICE, "other").unwrap().as_deref(), Some(&b"second"[..]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_sealed_value_moved_to_another_name_or_machine_does_not_open() {
        let dir = tmp("moved");
        let s = SealedFile::for_machine(dir.clone(), b"machine-1/uid-1000".to_vec());
        s.set(SERVICE, "a", b"secret-a").unwrap();
        // Copy a's sealed bytes under b's name: the name is bound in, so it won't open
        let mut all = s.read().unwrap();
        let a = all.items["Folio/a"].clone();
        all.items.insert("Folio/b".into(), a);
        s.write(&all).unwrap();
        assert_eq!(s.get(SERVICE, "b").unwrap_err().kind(), ErrorKind::Open);
        // The folder copied to another machine (or read as another user) opens nothing
        let elsewhere = SealedFile::for_machine(dir.clone(), b"machine-2/uid-1000".to_vec());
        assert_eq!(elsewhere.get(SERVICE, "a").unwrap_err().kind(), ErrorKind::Open);
        let other_user = SealedFile::for_machine(dir.clone(), b"machine-1/uid-1001".to_vec());
        assert_eq!(other_user.get(SERVICE, "a").unwrap_err().kind(), ErrorKind::Open);
        assert_eq!(s.get(SERVICE, "a").unwrap().as_deref(), Some(&b"secret-a"[..]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_older_builds_key_file_is_sealed_again_and_deleted() {
        use base64::Engine as _;
        use ring::aead::{LessSafeKey, UnboundKey, CHACHA20_POLY1305};
        let dir = tmp("migrate");
        std::fs::create_dir_all(&dir).unwrap();
        // As builds before VERIFY-M4 wrote it: a flat map, with the key in secrets.key
        let old = LessSafeKey::new(UnboundKey::new(&CHACHA20_POLY1305, &[9u8; 32]).unwrap());
        let sealed = seal_with(&old, "Folio/openai-api-key", b"sk-test-old").unwrap();
        let map = serde_json::json!({ "Folio/openai-api-key": base64::engine::general_purpose::STANDARD.encode(sealed) });
        std::fs::write(dir.join("secrets.sealed"), map.to_string()).unwrap();
        std::fs::write(dir.join("secrets.key"), [9u8; 32]).unwrap();
        let s = SealedFile::for_machine(dir.clone(), b"m".to_vec());
        assert_eq!(s.get(SERVICE, OPENAI_KEY).unwrap().as_deref(), Some(&b"sk-test-old"[..]));
        assert!(!dir.join("secrets.key").exists(), "the old key file is gone");
        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join("secrets.sealed")).unwrap()).unwrap();
        assert_eq!(v["version"], 2);
        assert_eq!(SealedFile::for_machine(dir.clone(), b"m".to_vec()).get(SERVICE, OPENAI_KEY).unwrap().as_deref(), Some(&b"sk-test-old"[..]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Against a real Secret Service. Run by `script/check-secrets` in a private D-Bus session
    /// with its own gnome-keyring-daemon and a throwaway home, never the reader's keyring.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore]
    fn the_secret_service_stores_reads_replaces_and_deletes() {
        assert_eq!(std::env::var("FOLIO_TEST_PRIVATE_BUS").as_deref(), Ok("1"), "only on a private session bus (script/check-secrets)");
        let s = secret_service::SecretService::connect().expect("a Secret Service on the private bus");
        assert_eq!(s.name(), "the GNOME Keyring");
        let account = format!("test-{}", std::process::id());
        assert_eq!(s.get(SERVICE, &account).unwrap(), None);
        s.set(SERVICE, &account, b"sk-test-one").unwrap();
        assert_eq!(s.get(SERVICE, &account).unwrap().as_deref(), Some(&b"sk-test-one"[..]));
        s.set(SERVICE, &account, b"sk-test-two").unwrap();
        assert_eq!(s.get(SERVICE, &account).unwrap().as_deref(), Some(&b"sk-test-two"[..]));
        // A second connection sees the same item: it is in the keyring, not in this process
        let s2 = secret_service::SecretService::connect().unwrap();
        assert_eq!(s2.get(SERVICE, &account).unwrap().as_deref(), Some(&b"sk-test-two"[..]));

        // Locked (a screen lock, a timeout): the key is reported locked, not missing, and
        // Disconnect can't pretend it removed it
        s.lock_default().unwrap();
        let e = s.get(SERVICE, &account).unwrap_err();
        assert!(is_locked(&e), "{e}");
        assert!(is_locked(&s.delete(SERVICE, &account).unwrap_err()));
        assert!(s.get(SERVICE, "never-stored").unwrap().is_none(), "an item that isn't there is still just absent");
        // Unlocked (as the desktop's prompt would): there it is again
        s.unlock_default_with("throwaway").unwrap();
        assert_eq!(s.get(SERVICE, &account).unwrap().as_deref(), Some(&b"sk-test-two"[..]));
        s.unlock_item(SERVICE, &account).unwrap();

        s.delete(SERVICE, &account).unwrap();
        assert_eq!(s.get(SERVICE, &account).unwrap(), None);
        assert!(s.delete(SERVICE, &account).unwrap_err().is_not_found());
    }
}
