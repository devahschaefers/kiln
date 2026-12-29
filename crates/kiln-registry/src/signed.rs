//! `apps.json`: the apps, and the registry's signature over them, in one file
//! so that the two always belong together.
//!
//! ```text
//! { "signature": "<Base64>", "signed": { "format": 1, "apps": [ … ] } }
//! ```
//!
//! The signature (Ed25519) is over the bytes of the value of `signed`, as they
//! are in the file, so nothing in it is looked at before the signature is.

use crate::release::APPS_FILE;
use crate::{App, RegistryError};
use base64::prelude::{Engine, BASE64_STANDARD};
use ring::rand::SystemRandom;
use ring::signature::{Ed25519KeyPair, KeyPair, UnparsedPublicKey, ED25519, ED25519_PUBLIC_KEY_LEN};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

/// The `format` this crate writes, and the newest it can read
const FORMAT: u32 = 1;

#[derive(Serialize, Deserialize)]
struct SignedFile<'a> {
    signature: String,
    #[serde(borrow)]
    signed: &'a RawValue,
}

#[derive(Serialize, Deserialize)]
struct Content {
    format: u32,
    apps: Vec<App>,
}

/// The key a registry's `apps.json` is signed with. As text it is one line:
/// the Base64 of an Ed25519 key pair in PKCS#8 (version 2) form.
pub struct PrivateKey(Ed25519KeyPair);

impl PrivateKey {
    /// A new key, as text. Whoever has it can sign releases.
    pub fn generate() -> Result<String, RegistryError> {
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new())
            .map_err(|_| RegistryError::BadKey("this machine could not make a key".into()))?;
        Ok(BASE64_STANDARD.encode(pkcs8))
    }

    pub fn parse(text: &str) -> Result<PrivateKey, RegistryError> {
        let pkcs8 = BASE64_STANDARD.decode(text.trim()).ok();
        let pair = pkcs8.and_then(|pkcs8| Ed25519KeyPair::from_pkcs8(&pkcs8).ok());
        // Without a word on what it is instead: that may be most of a key
        pair.map(PrivateKey).ok_or_else(|| RegistryError::BadKey("that is not a registry's private key".into()))
    }

    pub(crate) fn sign(&self, message: &[u8]) -> impl AsRef<[u8]> {
        self.0.sign(message)
    }

    /// The public key it belongs to, as [`Registry`](crate::Registry) has it
    pub fn public_key(&self) -> String {
        BASE64_STANDARD.encode(self.0.public_key())
    }
}

/// The content of an `apps.json` with these apps
pub(crate) fn sign(apps: Vec<App>, key: &PrivateKey) -> Vec<u8> {
    let content = serde_json::to_string_pretty(&Content { format: FORMAT, apps }).expect("apps are plain JSON");
    let signature = BASE64_STANDARD.encode(key.0.sign(content.as_bytes()));
    let signed = RawValue::from_string(content).expect("just written as JSON");
    let mut file =
        serde_json::to_vec_pretty(&SignedFile { signature, signed: &signed }).expect("a signed file is plain JSON");
    file.push(b'\n');
    file
}

/// A [`Registry`](crate::Registry)'s public key
pub(crate) struct PublicKey(UnparsedPublicKey<Vec<u8>>);

impl PublicKey {
    pub fn parse(text: &str) -> Result<PublicKey, RegistryError> {
        let key = BASE64_STANDARD.decode(text).ok().filter(|key| key.len() == ED25519_PUBLIC_KEY_LEN);
        let key = key.ok_or_else(|| RegistryError::BadKey(format!("{text:?} is not a registry's public key")))?;
        Ok(PublicKey(UnparsedPublicKey::new(&ED25519, key)))
    }
}

/// The apps in an `apps.json` that `public_key` verifies (`None`: a newer
/// `format` than this crate can read)
pub(crate) fn verify(json: &[u8], public_key: &PublicKey) -> Result<Option<Vec<App>>, RegistryError> {
    let malformed =
        |err: serde_json::Error| RegistryError::Malformed { file: APPS_FILE.into(), reason: err.to_string() };
    let file: SignedFile = serde_json::from_slice(json).map_err(malformed)?;
    let content = file.signed.get();
    let signature = BASE64_STANDARD.decode(&file.signature).unwrap_or_default();
    public_key
        .0
        .verify(content.as_bytes(), &signature)
        .map_err(|_| RegistryError::NotSignedByRegistry { file: APPS_FILE.into() })?;

    #[derive(Deserialize)]
    struct Format {
        format: u32,
    }
    // Alone first: a newer format may have changed the shape of everything else
    let Format { format } = serde_json::from_str(content).map_err(malformed)?;
    if format > FORMAT {
        return Ok(None);
    }
    serde_json::from_str(content).map(|content: Content| Some(content.apps)).map_err(malformed)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file with `content` as its signed part, signed for real
    fn signed(content: &str, key: &PrivateKey) -> String {
        let signature = BASE64_STANDARD.encode(key.0.sign(content.as_bytes()));
        format!(r#"{{"signature":"{signature}","signed":{content}}}"#)
    }

    fn new_key() -> PrivateKey {
        PrivateKey::parse(&PrivateKey::generate().unwrap()).unwrap()
    }

    fn public(key: &PrivateKey) -> PublicKey {
        PublicKey::parse(&key.public_key()).unwrap()
    }

    #[test]
    fn the_design_docs_example_reads() {
        let content = r#"{ "format": 1, "apps": [ { "id": "folio", "name": "Folio", "release": {
            "build": 1160, "version": "0.1.0", "commit": "34dfeed", "published_at": "2026-12-28T04:00:00Z",
            "notes": ["Folio: several PDFs open as tabs"], "a_later_field": [1],
            "data_version": 6, "oldest_data_version": 0,
            "files": { "macos-aarch64": { "url": "https://example.org/folio.tar.zst", "sha256": "ab", "size": 1 } } } } ] }"#;
        let key = new_key();
        let apps = verify(signed(content, &key).as_bytes(), &public(&key)).unwrap().unwrap();
        let release = &apps[0].release;
        assert_eq!((release.build, release.data_version), (1160, 6));
        assert!(release.reads_data(0) && release.reads_data(6) && !release.reads_data(7));
        // And what is written comes back
        assert_eq!(verify(&sign(apps.clone(), &key), &public(&key)).unwrap().unwrap(), apps);
    }

    #[test]
    fn only_what_the_key_signed_is_read() {
        let key = new_key();
        let content = r#"{"format":1,"apps":[]}"#;
        let good = signed(content, &key);
        assert!(verify(good.as_bytes(), &public(&key)).unwrap().unwrap().is_empty());
        let not_signed = |json: &str, public_key: &PublicKey| {
            let err = verify(json.as_bytes(), public_key).unwrap_err();
            assert!(matches!(err, RegistryError::NotSignedByRegistry { .. }), "{json}: {err}");
        };
        not_signed(&good, &public(&new_key()));
        // One space more, or a newer format: refused before it is looked at
        not_signed(&good.replace(r#""apps":["#, r#""apps": ["#), &public(&key));
        not_signed(&good.replace(r#""format":1"#, r#""format":2"#), &public(&key));
        not_signed(&format!(r#"{{"signature":"","signed":{content}}}"#), &public(&key));
        not_signed(&format!(r#"{{"signature":"not Base64","signed":{content}}}"#), &public(&key));
        // A second signed part after the good one
        let twice = good.replace(r#""apps":[]}}"#, r#""apps":[]},"signed":{"format":1,"apps":[]}}"#);
        assert!(matches!(verify(twice.as_bytes(), &public(&key)), Err(RegistryError::Malformed { .. })));
    }

    #[test]
    fn a_newer_format_is_none_and_garbage_an_error() {
        let key = new_key();
        let newer = signed(r#"{"format": 2, "apps": {"now": "an object"}}"#, &key);
        assert!(verify(newer.as_bytes(), &public(&key)).unwrap().is_none());
        for garbage in ["", "<html>", "{}", "[]", r#"{"format":1,"apps":[]}"#] {
            let err = verify(garbage.as_bytes(), &public(&key)).unwrap_err();
            assert!(matches!(err, RegistryError::Malformed { .. }), "{garbage}: {err}");
        }
        let err = verify(signed(r#"{"format":1,"apps":7}"#, &key).as_bytes(), &public(&key)).unwrap_err();
        assert!(matches!(err, RegistryError::Malformed { .. }), "{err}");
    }

    #[test]
    fn what_is_not_a_key_is_told_without_showing_a_private_one() {
        let key = PrivateKey::generate().unwrap();
        let err = PrivateKey::parse(&key[..key.len() - 8]).err().unwrap().to_string();
        assert!(!err.contains(&key[..8]), "{err}");
        // A line break after it, as files end with, is fine
        PrivateKey::parse(&format!("{key}\n")).unwrap();
        for not_a_key in ["PLACEHOLDER", "", &BASE64_STANDARD.encode([0; 31])] {
            assert!(matches!(PublicKey::parse(not_a_key), Err(RegistryError::BadKey(_))), "{not_a_key}");
        }
    }
}
