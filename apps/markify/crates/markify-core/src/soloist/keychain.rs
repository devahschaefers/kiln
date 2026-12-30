//! The Soloist API key in the macOS Keychain (generic password, service
//! `markify.soloist-api-key`). Never logged, printed or written elsewhere.
//!
//! The Keychain itself is `kiln_core::secrets::KeychainStore` (a stub off
//! macOS, where `get` finds nothing).

use anyhow::{anyhow, Result};
#[cfg(target_os = "macos")]
use kiln_core::secrets::KeychainStore;
use kiln_core::secrets::SecretStore;

pub const SERVICE: &str = "markify.soloist-api-key";
const ACCOUNT: &str = "soloist";

/// Where the key comes from (the Keychain; tests use their own)
pub trait KeySource: Send + Sync {
    fn key(&self) -> Option<String>;
}

pub struct Keychain;

impl KeySource for Keychain {
    fn key(&self) -> Option<String> {
        get()
    }
}

impl KeySource for String {
    fn key(&self) -> Option<String> {
        Some(self.clone()).filter(|k| !k.is_empty())
    }
}

/// The key in `store`, trimmed; None when missing, empty or unreadable
pub fn get_from(store: &dyn SecretStore) -> Option<String> {
    let bytes = store.get(SERVICE, ACCOUNT).ok().flatten()?;
    String::from_utf8(bytes).ok().map(|k| k.trim().to_string()).filter(|k| !k.is_empty())
}

/// Save `key` (trimmed) to `store`, refusing what can't be an API key
pub fn set_in(store: &dyn SecretStore, key: &str) -> Result<()> {
    let key = key.trim();
    if key.is_empty() || key.chars().any(char::is_whitespace) {
        return Err(anyhow!("that doesn't look like an API key"));
    }
    store.set(SERVICE, ACCOUNT, key.as_bytes()).map_err(|e| anyhow!("couldn't save to the Keychain: {e}"))
}

/// Remove the key from `store` (an error when there is none)
pub fn delete_from(store: &dyn SecretStore) -> Result<()> {
    store.delete(SERVICE, ACCOUNT).map_err(|e| anyhow!("couldn't remove it from the Keychain: {e}"))
}

#[cfg(target_os = "macos")]
pub fn get() -> Option<String> {
    get_from(&KeychainStore)
}

/// Whether a key was saved, without reading it: macOS may ask the owner
/// before it lets a new build do that, and the launch would wait for the answer
#[cfg(target_os = "macos")]
pub fn is_set() -> bool {
    KeychainStore.contains(SERVICE, ACCOUNT).unwrap_or(false)
}

#[cfg(target_os = "macos")]
pub fn set(key: &str) -> Result<()> {
    set_in(&KeychainStore, key)
}

#[cfg(target_os = "macos")]
pub fn delete() -> Result<()> {
    delete_from(&KeychainStore)
}

#[cfg(not(target_os = "macos"))]
pub fn get() -> Option<String> {
    None
}

#[cfg(not(target_os = "macos"))]
pub fn is_set() -> bool {
    false
}

#[cfg(not(target_os = "macos"))]
pub fn set(_key: &str) -> Result<()> {
    Err(anyhow!("the Keychain is macOS only"))
}

#[cfg(not(target_os = "macos"))]
pub fn delete() -> Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiln_core::secrets::MemoryStore;

    #[test]
    fn the_key_round_trips_through_a_store() {
        let store = MemoryStore::new();
        assert_eq!(get_from(&store), None);
        set_in(&store, "  abc123\n").unwrap();
        assert_eq!(store.get(SERVICE, ACCOUNT).unwrap(), Some(b"abc123".to_vec()), "saved trimmed");
        assert_eq!(get_from(&store), Some("abc123".into()));
        delete_from(&store).unwrap();
        assert_eq!(get_from(&store), None);
        assert!(delete_from(&store).unwrap_err().to_string().starts_with("couldn't remove it from the Keychain: "));
    }

    #[test]
    fn what_cant_be_a_key_is_refused_before_the_store() {
        let store = MemoryStore::new();
        for bad in ["", "   ", "two words"] {
            assert_eq!(set_in(&store, bad).unwrap_err().to_string(), "that doesn't look like an API key");
        }
        assert_eq!(store.find_service(SERVICE).unwrap(), None);
    }

    #[test]
    fn a_blank_or_unreadable_item_is_no_key() {
        let store = MemoryStore::new();
        store.set(SERVICE, ACCOUNT, b"  \n").unwrap();
        assert_eq!(get_from(&store), None);
        store.set(SERVICE, ACCOUNT, &[0xff, 0xfe]).unwrap();
        assert_eq!(get_from(&store), None);
    }
}
