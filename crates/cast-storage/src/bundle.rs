//! Encrypted `.aerocast-backup` settings bundle format (`ACBK\x02`).
//!
//! Layout:
//! - Magic: `b"ACBK\x02"` (5 bytes); v1 readable for migration
//! - Salt: 32 random bytes
//! - Rounds: `u32` little-endian (v2: Argon2id v19, 64 MiB, 3 passes, 1 lane)
//! - Nonce: 24 random bytes (`XNonce`)
//! - Ciphertext: XChaCha20-Poly1305 AEAD ciphertext over UTF-8 JSON with the 65-byte header as AAD.

use crate::StorageError;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use zeroize::Zeroizing;

pub const BUNDLE_VERSION: u32 = 1;
const MAGIC: &[u8; 5] = b"ACBK\x02";
const LEGACY_MAGIC: &[u8; 5] = b"ACBK\x01";
const SALT_LEN: usize = 32;
const ROUNDS_LEN: usize = 4;
const NONCE_LEN: usize = 24;
const HEADER_LEN: usize = MAGIC.len() + SALT_LEN + ROUNDS_LEN + NONCE_LEN;
const TAG_LEN: usize = 16;
const ARGON_PASSES: u32 = 3;
const MIN_ROUNDS: u32 = 10_000;
const MAX_ROUNDS: u32 = 5_000_000;
const MAX_BUNDLE_BYTES: usize = 8 * 1024 * 1024;
const MIN_PASSPHRASE_CHARS: usize = 8;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettingsBundle {
    pub version: u32,
    pub exported_epoch_secs: i64,
    pub config_toml: Option<String>,
    pub snippets_toml: Option<String>,
    pub favorites: Vec<String>,
    pub workspaces: BTreeMap<String, String>,
}

impl std::fmt::Debug for SettingsBundle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SettingsBundle")
            .field("version", &self.version)
            .finish_non_exhaustive()
    }
}

fn derive_bundle_key(
    salt: &[u8; SALT_LEN],
    passphrase: &str,
) -> Result<Zeroizing<[u8; 32]>, StorageError> {
    use argon2::{Algorithm, Argon2, Params, Version};
    let params =
        Params::new(64 * 1024, ARGON_PASSES, 1, Some(32)).map_err(|_| StorageError::Crypto)?;
    let mut key = Zeroizing::new([0; 32]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(passphrase.as_bytes(), salt, &mut *key)
        .map_err(|_| StorageError::Crypto)?;
    Ok(key)
}

fn legacy_key(salt: &[u8; SALT_LEN], passphrase: &str, rounds: u32) -> Zeroizing<[u8; 32]> {
    let mut seed = Zeroizing::new(Vec::with_capacity(salt.len() + 4 + passphrase.len()));
    seed.extend_from_slice(salt);
    seed.extend_from_slice(&rounds.to_le_bytes());
    seed.extend_from_slice(passphrase.as_bytes());

    let mut key = Zeroizing::new(blake3::derive_key("aerocast/v1/settings-bundle-kdf", &seed));

    let mut step = Zeroizing::new(Vec::with_capacity(salt.len() + 4 + passphrase.len()));
    for round in 0..rounds {
        step.clear();
        step.extend_from_slice(salt);
        step.extend_from_slice(&round.to_le_bytes());
        step.extend_from_slice(passphrase.as_bytes());
        let next = blake3::keyed_hash(&key, step.as_slice());
        key.copy_from_slice(next.as_bytes());
    }
    key
}

/// Encrypts a `SettingsBundle` into an authenticated `.aerocast-backup` byte stream.
pub fn encrypt_bundle(bundle: &SettingsBundle, passphrase: &str) -> Result<Vec<u8>, StorageError> {
    if passphrase.is_empty() || passphrase.chars().count() < MIN_PASSPHRASE_CHARS {
        return Err(StorageError::InvalidBundle(format!(
            "passphrase must be at least {MIN_PASSPHRASE_CHARS} characters"
        )));
    }
    if bundle.version != BUNDLE_VERSION {
        return Err(StorageError::InvalidBundle(format!(
            "unsupported bundle version {}; expected {BUNDLE_VERSION}",
            bundle.version
        )));
    }

    let plaintext = Zeroizing::new(serde_json::to_vec(bundle)?);
    if HEADER_LEN + plaintext.len() + TAG_LEN > MAX_BUNDLE_BYTES {
        return Err(StorageError::InvalidBundle(
            "serialized bundle exceeds 8 MiB limit".into(),
        ));
    }

    let mut salt = [0u8; SALT_LEN];
    getrandom::fill(&mut salt).map_err(|e| StorageError::Rng(e.to_string()))?;
    let mut nonce = [0u8; NONCE_LEN];
    getrandom::fill(&mut nonce).map_err(|e| StorageError::Rng(e.to_string()))?;

    let mut header = Vec::with_capacity(HEADER_LEN);
    header.extend_from_slice(MAGIC);
    header.extend_from_slice(&salt);
    header.extend_from_slice(&ARGON_PASSES.to_le_bytes());
    header.extend_from_slice(&nonce);
    debug_assert_eq!(header.len(), HEADER_LEN);

    let key = derive_bundle_key(&salt, passphrase)?;
    let cipher = XChaCha20Poly1305::new((&*key).into());
    let ciphertext = cipher
        .encrypt(
            XNonce::from_slice(&nonce),
            Payload {
                msg: plaintext.as_slice(),
                aad: &header,
            },
        )
        .map_err(|_| StorageError::Crypto)?;

    let mut out = Vec::with_capacity(header.len() + ciphertext.len());
    out.extend_from_slice(&header);
    out.extend_from_slice(&ciphertext);
    Ok(out)
}

/// Decrypts and authenticates an `.aerocast-backup` byte stream into a `SettingsBundle`.
pub fn decrypt_bundle(bytes: &[u8], passphrase: &str) -> Result<SettingsBundle, StorageError> {
    if bytes.len() > MAX_BUNDLE_BYTES {
        return Err(StorageError::InvalidBundle(
            "bundle exceeds 8 MiB limit".into(),
        ));
    }
    if bytes.len() < HEADER_LEN + TAG_LEN {
        return Err(StorageError::InvalidBundle("bundle is truncated".into()));
    }
    let legacy = bytes.starts_with(LEGACY_MAGIC);
    if !legacy && !bytes.starts_with(MAGIC) {
        return Err(StorageError::InvalidBundle(
            "invalid bundle magic header".into(),
        ));
    }
    if passphrase.is_empty() {
        return Err(StorageError::InvalidBundle(
            "passphrase must not be empty".into(),
        ));
    }

    let mut salt = [0u8; SALT_LEN];
    salt.copy_from_slice(&bytes[MAGIC.len()..MAGIC.len() + SALT_LEN]);

    let rounds_start = MAGIC.len() + SALT_LEN;
    let rounds = u32::from_le_bytes([
        bytes[rounds_start],
        bytes[rounds_start + 1],
        bytes[rounds_start + 2],
        bytes[rounds_start + 3],
    ]);
    let key = match (legacy, rounds) {
        (true, MIN_ROUNDS..=MAX_ROUNDS) => legacy_key(&salt, passphrase, rounds),
        (false, ARGON_PASSES) => derive_bundle_key(&salt, passphrase)?,
        _ => {
            return Err(StorageError::InvalidBundle(
                "invalid bundle KDF rounds".into(),
            ));
        }
    };

    let nonce_start = rounds_start + ROUNDS_LEN;
    let nonce = &bytes[nonce_start..HEADER_LEN];
    let header = &bytes[..HEADER_LEN];
    let ciphertext = &bytes[HEADER_LEN..];

    let cipher = XChaCha20Poly1305::new((&*key).into());
    let plaintext = Zeroizing::new(
        cipher
            .decrypt(
                XNonce::from_slice(nonce),
                Payload {
                    msg: ciphertext,
                    aad: header,
                },
            )
            .map_err(|_| StorageError::Crypto)?,
    );

    let bundle: SettingsBundle = serde_json::from_slice(&plaintext)?;
    if bundle.version != BUNDLE_VERSION {
        return Err(StorageError::InvalidBundle(format!(
            "unsupported bundle version {}; expected {BUNDLE_VERSION}",
            bundle.version
        )));
    }
    Ok(bundle)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_bundle() -> SettingsBundle {
        let mut workspaces = BTreeMap::new();
        workspaces.insert("coding".into(), r#"{"apps":["Code"]}"#.into());
        SettingsBundle {
            version: BUNDLE_VERSION,
            exported_epoch_secs: 1_750_000_000,
            config_toml: Some("[general]\ntheme = \"dark\"\n".into()),
            snippets_toml: Some("[[snippets]]\nname = \"sig\"\n".into()),
            favorites: vec!["builtin.clipboard:history".into()],
            workspaces,
        }
    }

    #[test]
    fn backup_debug_redacts_contents() {
        let debug = format!("{:?}", sample_bundle());
        assert!(!debug.contains("builtin.clipboard"));
    }

    #[test]
    fn reads_original_v1_export() {
        let fixture = include_bytes!("legacy-test.acbk");
        assert_eq!(
            decrypt_bundle(fixture, "legacy-pass").unwrap(),
            sample_bundle()
        );
    }

    #[test]
    fn bundle_encrypt_decrypt_roundtrip() {
        let bundle = sample_bundle();
        let encrypted = encrypt_bundle(&bundle, "correct-horse-battery").unwrap();
        assert!(encrypted.starts_with(b"ACBK\x02"));
        assert!(encrypted.len() > HEADER_LEN + TAG_LEN);

        // Plaintext config must not appear verbatim in ciphertext
        assert!(
            !encrypted
                .windows(b"builtin.clipboard".len())
                .any(|w| w == b"builtin.clipboard")
        );

        let decrypted = decrypt_bundle(&encrypted, "correct-horse-battery").unwrap();
        assert_eq!(decrypted, bundle);
    }

    #[test]
    fn bundle_rejects_short_or_empty_passphrase() {
        let bundle = sample_bundle();
        assert!(encrypt_bundle(&bundle, "").is_err());
        assert!(encrypt_bundle(&bundle, "1234567").is_err());
        assert!(encrypt_bundle(&bundle, "12345678").is_ok());
    }

    #[test]
    fn bundle_rejects_wrong_passphrase_and_tampering() {
        let bundle = sample_bundle();
        let encrypted = encrypt_bundle(&bundle, "strong-passphrase-1").unwrap();

        // Wrong passphrase -> Crypto error
        assert!(matches!(
            decrypt_bundle(&encrypted, "wrong-passphrase-2"),
            Err(StorageError::Crypto)
        ));

        // Tampered ciphertext byte -> Crypto error
        let mut tampered_ct = encrypted.clone();
        let last = tampered_ct.len() - 1;
        tampered_ct[last] ^= 0x01;
        assert!(matches!(
            decrypt_bundle(&tampered_ct, "strong-passphrase-1"),
            Err(StorageError::Crypto)
        ));

        // Tampered header (salt) -> AAD/key mismatch -> Crypto error
        let mut tampered_hdr = encrypted.clone();
        tampered_hdr[MAGIC.len()] ^= 0x80;
        assert!(matches!(
            decrypt_bundle(&tampered_hdr, "strong-passphrase-1"),
            Err(StorageError::Crypto)
        ));

        // Bad magic -> InvalidBundle
        let mut bad_magic = encrypted.clone();
        bad_magic[0] = b'X';
        assert!(matches!(
            decrypt_bundle(&bad_magic, "strong-passphrase-1"),
            Err(StorageError::InvalidBundle(_))
        ));

        // Rounds out of bounds -> InvalidBundle
        let mut bad_rounds = encrypted.clone();
        bad_rounds[MAGIC.len() + SALT_LEN..MAGIC.len() + SALT_LEN + 4]
            .copy_from_slice(&100u32.to_le_bytes());
        assert!(matches!(
            decrypt_bundle(&bad_rounds, "strong-passphrase-1"),
            Err(StorageError::InvalidBundle(_))
        ));
    }
}
