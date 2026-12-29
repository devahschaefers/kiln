//! A signature as `ssh-keygen -Y verify` checks it, which every Mac has, while
//! its `openssl` knows no Ed25519. The format is OpenSSH's `PROTOCOL.sshsig`.

use crate::PrivateKey;
use base64::prelude::{Engine, BASE64_STANDARD};
use sha2::{Digest, Sha512};

const MAGIC: &[u8] = b"SSHSIG";
const KEY_TYPE: &[u8] = b"ssh-ed25519";
/// What is signed, so that no signature of the same key for another purpose counts
const NAMESPACE: &[u8] = b"kiln-registry";
const HASH: &[u8] = b"sha512";

pub fn sign(message: &[u8], key: &PrivateKey) -> String {
    let nothing: &[u8] = b"";
    let hash = Sha512::digest(message);
    let to_sign = [MAGIC, &strings(&[NAMESPACE, nothing, HASH, &hash])].concat();
    let public_key = BASE64_STANDARD.decode(key.public_key()).expect("just encoded");
    let signature = strings(&[KEY_TYPE, key.sign(&to_sign).as_ref()]);
    let fields = strings(&[&strings(&[KEY_TYPE, &public_key]), NAMESPACE, nothing, HASH, &signature]);
    let version = 1u32.to_be_bytes();
    let base64 = BASE64_STANDARD.encode([MAGIC, &version, &fields].concat());
    let lines: Vec<&str> = base64.as_bytes().chunks(70).map(|line| std::str::from_utf8(line).expect("ASCII")).collect();
    format!("-----BEGIN SSH SIGNATURE-----\n{}\n-----END SSH SIGNATURE-----\n", lines.join("\n"))
}

/// Each with its length before it
fn strings(strings: &[&[u8]]) -> Vec<u8> {
    strings.iter().flat_map(|string| [&(string.len() as u32).to_be_bytes(), *string].concat()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};

    #[test]
    fn ssh_keygen_takes_it_for_that_message_and_key_only() {
        if Command::new("ssh-keygen").arg("-?").output().is_err() {
            eprintln!("skipped: there is no ssh-keygen here");
            return;
        }
        let new_key = || PrivateKey::parse(&PrivateKey::generate().unwrap()).unwrap();
        let (key, other_key) = (new_key(), new_key());
        let dir = tempfile::tempdir().unwrap();
        let (message, signature) = (dir.path().join("message"), dir.path().join("signature"));
        std::fs::write(&signature, sign(b"message", &key)).unwrap();
        let verifies = |content: &str, key: &PrivateKey| {
            let public_key = BASE64_STANDARD.decode(key.public_key()).unwrap();
            let public_key = BASE64_STANDARD.encode(strings(&[KEY_TYPE, &public_key]));
            let signers = dir.path().join("signers");
            std::fs::write(&signers, format!("registry ssh-ed25519 {public_key}\n")).unwrap();
            std::fs::write(&message, content).unwrap();
            let mut keygen = Command::new("ssh-keygen");
            keygen.args(["-Y", "verify", "-I", "registry", "-n", "kiln-registry", "-f"]).arg(signers).arg("-s");
            keygen.arg(&signature).stdin(std::fs::File::open(&message).unwrap()).stdout(Stdio::null());
            keygen.stderr(Stdio::null()).status().unwrap().success()
        };
        assert!(verifies("message", &key));
        assert!(!verifies("messagf", &key));
        assert!(!verifies("message", &other_key));
    }
}
