//! The Soloist API key in the macOS Keychain (generic password, service
//! `markify.soloist-api-key`). Never logged, printed or written elsewhere.

use anyhow::{anyhow, Result};

pub const SERVICE: &str = "markify.soloist-api-key";
#[cfg(target_os = "macos")]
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

#[cfg(target_os = "macos")]
pub fn get() -> Option<String> {
    let bytes = security_framework::passwords::get_generic_password(SERVICE, ACCOUNT).ok()?;
    String::from_utf8(bytes).ok().map(|k| k.trim().to_string()).filter(|k| !k.is_empty())
}

#[cfg(target_os = "macos")]
pub fn set(key: &str) -> Result<()> {
    let key = key.trim();
    if key.is_empty() || key.chars().any(char::is_whitespace) {
        return Err(anyhow!("that doesn't look like an API key"));
    }
    security_framework::passwords::set_generic_password(SERVICE, ACCOUNT, key.as_bytes())
        .map_err(|e| anyhow!("couldn't save to the Keychain: {e}"))
}

#[cfg(target_os = "macos")]
pub fn delete() -> Result<()> {
    security_framework::passwords::delete_generic_password(SERVICE, ACCOUNT)
        .map_err(|e| anyhow!("couldn't remove it from the Keychain: {e}"))
}

#[cfg(not(target_os = "macos"))]
pub fn get() -> Option<String> {
    None
}

#[cfg(not(target_os = "macos"))]
pub fn set(_key: &str) -> Result<()> {
    Err(anyhow!("the Keychain is macOS only"))
}

#[cfg(not(target_os = "macos"))]
pub fn delete() -> Result<()> {
    Ok(())
}
