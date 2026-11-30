//! The signature of a release: Ed25519 over a message that holds the version
//! and the SHA-256 of `Fax.tar.gz`. `examples/update-key.rs` uses this file
//! too, so the release workflow and the app use the same message.

use base64::Engine;
use sha2::{Digest, Sha256};

/// The data that the release key signs. The version is in it, so that an old
/// signed archive cannot come back under a new version number.
pub fn message(version: &str, archive: &[u8]) -> Vec<u8> {
    let digest = Sha256::digest(archive);
    let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("fax-update-v1\nversion={version}\nsha256={hex}\n").into_bytes()
}

/// True when `signature` (the text of `Fax.tar.gz.sig`: base64 of 64 bytes) is a
/// signature of `public_key` over the message of `version` and `archive`.
pub fn verify(public_key: &[u8; 32], version: &str, archive: &[u8], signature: &str) -> bool {
    let Ok(signature) = base64::engine::general_purpose::STANDARD.decode(signature.trim()) else {
        return false;
    };
    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, public_key)
        .verify(&message(version, archive), &signature)
        .is_ok()
}

/// 64 hex characters to 32 bytes. `build.rs` refuses a key in another form.
pub fn parse_key(hex: &str) -> Option<[u8; 32]> {
    let hex = hex.trim().as_bytes();
    if hex.len() != 64 {
        return None;
    }
    let mut key = [0u8; 32];
    for (index, pair) in hex.chunks(2).enumerate() {
        let text = std::str::from_utf8(pair).ok()?;
        key[index] = u8::from_str_radix(text, 16).ok()?;
    }
    Some(key)
}

#[cfg(test)]
pub mod tests {
    use base64::Engine;
    use ring::signature::{Ed25519KeyPair, KeyPair};

    use super::*;
    use crate::update::archive::build;

    /// TEST ONLY. A key pair from a fixed seed that exists only in this test code.
    /// No release is signed with it.
    pub fn test_key() -> Ed25519KeyPair {
        Ed25519KeyPair::from_seed_unchecked(&[7u8; 32]).unwrap()
    }

    pub fn public(key: &Ed25519KeyPair) -> [u8; 32] {
        key.public_key().as_ref().try_into().unwrap()
    }

    pub fn sign(key: &Ed25519KeyPair, version: &str, archive: &[u8]) -> String {
        let signature = key.sign(&message(version, archive));
        base64::engine::general_purpose::STANDARD.encode(signature.as_ref())
    }

    #[test]
    fn a_correct_archive_verifies() {
        let key = test_key();
        let archive = build::app();
        let signature = sign(&key, "0.2.0", &archive);
        assert!(verify(&public(&key), "0.2.0", &archive, &signature));
        assert!(verify(&public(&key), "0.2.0", &archive, &format!("{signature}\n")));
    }

    #[test]
    fn a_changed_archive_a_wrong_key_or_a_new_version_number_fails() {
        let key = test_key();
        let archive = build::app();
        let signature = sign(&key, "0.2.0", &archive);
        let mut changed = archive.clone();
        let last = changed.len() - 1;
        changed[last] ^= 1;
        assert!(!verify(&public(&key), "0.2.0", &changed, &signature));

        let other = Ed25519KeyPair::from_seed_unchecked(&[8u8; 32]).unwrap();
        assert!(!verify(&public(&other), "0.2.0", &archive, &signature));

        // An old signed archive under a new version number.
        assert!(!verify(&public(&key), "0.3.0", &archive, &signature));
        assert!(!verify(&public(&key), "0.2.0", &archive, "not base64"));
        assert!(!verify(&public(&key), "0.2.0", &archive, ""));
    }

    #[test]
    fn a_key_is_64_hex_characters() {
        let hex: String = public(&test_key()).iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(parse_key(&hex), Some(public(&test_key())));
        assert_eq!(parse_key(&hex.to_uppercase()), Some(public(&test_key())));
        assert_eq!(parse_key(&hex[..62]), None);
        assert_eq!(parse_key(&format!("{}zz", &hex[..62])), None);
        assert_eq!(parse_key("é".repeat(32).as_str()), None);
    }
}
