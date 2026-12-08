//! Where the OpenAI key is kept: only in the system's secret store.
//!
//! - macOS: the login Keychain (`kiln_core::secrets::KeychainStore`).
//! - Linux: the Secret Service (`org.freedesktop.secrets` on the session bus: GNOME Keyring,
//!   KWallet, KeePassXC), in its default collection, unlocking it (the desktop asks for the
//!   password) when it is locked. When no Secret Service is running, a sealed file under the
//!   app's data folder: the value encrypted (ChaCha20-Poly1305) with a key kept in a separate
//!   file, both readable by the user alone (0600 in a 0700 folder). That keeps the key out of
//!   plain sight (backups of one file, a grep, a screen share) but not from someone who can act
//!   as the user; Settings says which store holds it.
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

/// A store and how to describe it to the reader ("the GNOME Keyring", "a sealed file")
pub struct Store {
    pub store: Box<dyn SecretStore>,
    pub name: String,
}

/// The store to use. `data_dir` holds the sealed file when there is no Secret Service.
/// It may block for a moment (connecting to the session bus): call it off the UI thread.
pub fn open(data_dir: &Path) -> Store {
    match std::env::var("FOLIO_SECRETS").ok().as_deref() {
        Some("memory") => return Store { store: Box::new(MemoryStore::new()), name: "memory (development)".into() },
        Some(s) if s.starts_with("file:") => {
            return Store { store: Box::new(SealedFile::new(PathBuf::from(&s[5..]))), name: "a sealed file (development)".into() };
        }
        _ => {}
    }
    #[cfg(target_os = "macos")]
    {
        let _ = data_dir;
        return Store { store: Box::new(kiln_core::secrets::KeychainStore), name: "the macOS Keychain".into() };
    }
    #[cfg(target_os = "linux")]
    {
        match secret_service::SecretService::connect() {
            Ok(s) => {
                let name = s.name();
                return Store { store: Box::new(s), name };
            }
            Err(e) => log::info!("secrets: no Secret Service ({e}); using a sealed file"),
        }
    }
    #[allow(unreachable_code)]
    Store { store: Box::new(SealedFile::new(data_dir.join("secrets"))), name: "a sealed file in Folio's data folder".into() }
}

/// Secrets sealed in a file, with the key in another (see the module notes)
pub struct SealedFile {
    dir: PathBuf,
    lock: Mutex<()>,
}

const NONCE: usize = 12;

impl SealedFile {
    pub fn new(dir: PathBuf) -> SealedFile {
        SealedFile { dir, lock: Mutex::new(()) }
    }

    fn values(&self) -> PathBuf {
        self.dir.join("secrets.sealed")
    }

    fn key_path(&self) -> PathBuf {
        self.dir.join("secrets.key")
    }

    fn key(&self, create: bool) -> Result<Option<ring::aead::LessSafeKey>> {
        use ring::aead::{LessSafeKey, UnboundKey, CHACHA20_POLY1305};
        let bytes = match std::fs::read(self.key_path()) {
            Ok(b) if b.len() == 32 => b,
            Ok(_) => return Err(Error::new(ErrorKind::Open, "the sealing key is damaged")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && create => {
                use ring::rand::SecureRandom;
                let mut b = vec![0u8; 32];
                ring::rand::SystemRandom::new().fill(&mut b).map_err(|_| Error::new(ErrorKind::NoKey, "no randomness for a key"))?;
                write_private(&self.key_path(), &b)?;
                b
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(Error::platform(ErrorKind::Store, None, e)),
        };
        let k = UnboundKey::new(&CHACHA20_POLY1305, &bytes).map_err(|_| Error::new(ErrorKind::NoKey, "bad key"))?;
        Ok(Some(LessSafeKey::new(k)))
    }

    /// Name → nonce and ciphertext
    fn read_all(&self) -> Result<BTreeMap<String, Vec<u8>>> {
        use base64::Engine as _;
        let text = match std::fs::read_to_string(self.values()) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
            Err(e) => return Err(Error::platform(ErrorKind::Store, None, e)),
        };
        let v: serde_json::Value = serde_json::from_str(&text).map_err(|_| Error::new(ErrorKind::Open, "the sealed file is damaged"))?;
        let mut out = BTreeMap::new();
        for (k, v) in v.as_object().into_iter().flatten() {
            if let Some(b) = v.as_str().and_then(|s| base64::engine::general_purpose::STANDARD.decode(s).ok()) {
                out.insert(k.clone(), b);
            }
        }
        Ok(out)
    }

    fn write_all(&self, all: &BTreeMap<String, Vec<u8>>) -> Result<()> {
        use base64::Engine as _;
        let map: serde_json::Map<String, serde_json::Value> =
            all.iter().map(|(k, v)| (k.clone(), serde_json::Value::String(base64::engine::general_purpose::STANDARD.encode(v)))).collect();
        write_private(&self.values(), serde_json::to_string_pretty(&map).unwrap_or_default().as_bytes())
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
        use ring::aead::{Aad, Nonce};
        let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let Some(sealed) = self.read_all()?.remove(&name(service, account)) else { return Ok(None) };
        let Some(key) = self.key(false)? else { return Err(Error::new(ErrorKind::NoKey, "the sealing key is missing")) };
        if sealed.len() < NONCE {
            return Err(Error::new(ErrorKind::Open, "the sealed value is damaged"));
        }
        let (n, c) = sealed.split_at(NONCE);
        let nonce = Nonce::try_assume_unique_for_key(n).map_err(|_| Error::new(ErrorKind::Open, "bad nonce"))?;
        let mut c = c.to_vec();
        let aad = name(service, account);
        let plain = key.open_in_place(nonce, Aad::from(aad.as_bytes()), &mut c).map_err(|_| Error::new(ErrorKind::Open, "the sealed value can't be opened"))?;
        Ok(Some(plain.to_vec()))
    }

    fn set(&self, service: &str, account: &str, secret: &[u8]) -> Result<()> {
        use ring::aead::{Aad, Nonce};
        use ring::rand::SecureRandom;
        let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let key = self.key(true)?.ok_or_else(|| Error::new(ErrorKind::NoKey, "no sealing key"))?;
        let mut n = [0u8; NONCE];
        ring::rand::SystemRandom::new().fill(&mut n).map_err(|_| Error::new(ErrorKind::NoKey, "no randomness for a nonce"))?;
        let mut c = secret.to_vec();
        let aad = name(service, account);
        key.seal_in_place_append_tag(Nonce::assume_unique_for_key(n), Aad::from(aad.as_bytes()), &mut c)
            .map_err(|_| Error::new(ErrorKind::Store, "sealing failed"))?;
        let mut all = self.read_all().unwrap_or_default();
        all.insert(aad, [n.to_vec(), c].concat());
        self.write_all(&all)
    }

    fn delete(&self, service: &str, account: &str) -> Result<()> {
        let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut all = self.read_all()?;
        if all.remove(&name(service, account)).is_none() {
            return Err(Error::new(ErrorKind::NotFound, "no such secret"));
        }
        self.write_all(&all)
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
                return Err(Error::new(ErrorKind::Store, "the keyring stayed locked"));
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

        fn search(&self, service: &str, account: &str) -> Result<Vec<OwnedObjectPath>> {
            let svc = self.proxy(PATH, SERVICE_IFACE)?;
            let (unlocked, locked): (Vec<OwnedObjectPath>, Vec<OwnedObjectPath>) =
                svc.call("SearchItems", &(Self::attributes(service, account),)).map_err(err)?;
            self.unlock(&locked)?;
            Ok(unlocked.into_iter().chain(locked).collect())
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
        fn get(&self, service: &str, account: &str) -> Result<Option<Vec<u8>>> {
            let Some(item) = self.search(service, account)?.into_iter().next() else { return Ok(None) };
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

        fn delete(&self, service: &str, account: &str) -> Result<()> {
            let items = self.search(service, account)?;
            if items.is_empty() {
                return Err(Error::new(ErrorKind::NotFound, "no such secret"));
            }
            for item in items {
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
        // Nothing in plain text on disk, and only the user can read either file
        let sealed = std::fs::read(dir.join("secrets.sealed")).unwrap();
        assert!(!String::from_utf8_lossy(&sealed).contains("sk-test"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for f in ["secrets.sealed", "secrets.key"] {
                assert_eq!(std::fs::metadata(dir.join(f)).unwrap().permissions().mode() & 0o777, 0o600, "{f}");
            }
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
    fn a_sealed_value_moved_to_another_name_or_key_does_not_open() {
        let dir = tmp("moved");
        let s = SealedFile::new(dir.clone());
        s.set(SERVICE, "a", b"secret-a").unwrap();
        // Copy a's sealed bytes under b's name: the name is bound in, so it won't open
        let mut all = s.read_all().unwrap();
        let a = all["Folio/a"].clone();
        all.insert("Folio/b".into(), a);
        s.write_all(&all).unwrap();
        assert_eq!(s.get(SERVICE, "b").unwrap_err().kind(), ErrorKind::Open);
        // A different key opens nothing
        std::fs::write(dir.join("secrets.key"), [7u8; 32]).unwrap();
        assert_eq!(s.get(SERVICE, "a").unwrap_err().kind(), ErrorKind::Open);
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
        s.delete(SERVICE, &account).unwrap();
        assert_eq!(s.get(SERVICE, &account).unwrap(), None);
        assert!(s.delete(SERVICE, &account).unwrap_err().is_not_found());
    }
}
