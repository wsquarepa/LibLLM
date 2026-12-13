//! Backup-specific encryption using XChaCha20-Poly1305 with Argon2id key derivation.

use std::fmt::Write;
use std::path::Path;

use adamantine_core::crypto::KeySet;
use chacha20poly1305::{
    XChaCha20Poly1305,
    aead::{Aead, KeyInit},
};
use hkdf::Hkdf;
use rand::Rng;
use sha2::Sha256;

use crate::error::{BackupError, Result};
use crate::format::decode_base_blob;
use crate::index::WrappedDek;

const NONCE_LEN: usize = 24;
const TAG_LEN: usize = 16;
const MIN_CIPHERTEXT_LEN: usize = NONCE_LEN + TAG_LEN;

/// Borrows the backup key, or returns `None` for a plaintext data directory.
pub fn resolve_backup_key(keys: Option<&KeySet>) -> Option<&[u8; 32]> {
    keys.map(KeySet::backup_key)
}

/// Errors with [`BackupError::SaltMissing`] when the data directory of `backups_dir` has no
/// `.salt`. For where an encrypted backup is at hand.
pub(crate) fn require_salt(backups_dir: &Path) -> Result<()> {
    let path = backups_dir.with_file_name(".salt");
    if path.exists() {
        Ok(())
    } else {
        Err(BackupError::SaltMissing { path })
    }
}

/// Errors with [`BackupError::SaltMissing`] when `data_dir` has encrypted backups but no `.salt`,
/// and so only looks like a plaintext directory. Only a base file with a header shows that it is
/// encrypted. Errors too when the backup files cannot be read.
pub fn require_salt_of_encrypted_backups(data_dir: &Path) -> Result<()> {
    let backups_dir = data_dir.join("backups");
    let read_error = BackupError::io("look for encrypted backups in", &backups_dir);
    let entries = match std::fs::read_dir(&backups_dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(read_error(error)),
    };
    for entry in entries {
        let path = entry.map_err(&read_error)?.path();
        if path.is_file() {
            let bytes = std::fs::read(&path).map_err(&read_error)?;
            if decode_base_blob(&bytes).is_some() {
                return require_salt(&backups_dir);
            }
        }
    }
    Ok(())
}

/// Encrypts plaintext with XChaCha20-Poly1305.
///
/// Output format: [24-byte nonce][ciphertext + 16-byte Poly1305 tag].
pub fn encrypt_payload(plaintext: &[u8], key: &[u8; 32]) -> Result<Vec<u8>> {
    let cipher = XChaCha20Poly1305::new(key.into());
    let mut nonce_bytes = [0u8; NONCE_LEN];
    rand::rng().fill_bytes(&mut nonce_bytes);
    let nonce = chacha20poly1305::XNonce::from_slice(&nonce_bytes);

    let ciphertext = cipher
        .encrypt(nonce, plaintext)
        .map_err(BackupError::Encrypt)?;

    let mut output = Vec::with_capacity(NONCE_LEN + ciphertext.len());
    output.extend_from_slice(nonce_bytes.as_ref());
    output.extend_from_slice(&ciphertext);
    Ok(output)
}

/// Decrypts a payload produced by `encrypt_payload`.
///
/// Expects at least 24 + 16 bytes (nonce + tag). Returns an error if the data is too
/// short or if authentication fails.
pub fn decrypt_payload(data: &[u8], key: &[u8; 32]) -> Result<Vec<u8>> {
    if data.len() < MIN_CIPHERTEXT_LEN {
        return Err(BackupError::CiphertextTooShort {
            expected: MIN_CIPHERTEXT_LEN,
            actual: data.len(),
        });
    }

    let (nonce_bytes, ciphertext) = data.split_at(NONCE_LEN);
    let nonce = chacha20poly1305::XNonce::from_slice(nonce_bytes);
    let cipher = XChaCha20Poly1305::new(key.into());

    cipher
        .decrypt(nonce, ciphertext.as_ref())
        .map_err(BackupError::Decrypt)
}

const FINGERPRINT_CONTEXT: &[u8] = b"libllm-backup-kek-fingerprint-v1";
const FINGERPRINT_LEN: usize = 16;

/// Derives a 16-byte non-reversible fingerprint of a KEK, rendered as
/// 32 lowercase hex chars. Stable across rewraps of the same underlying key.
#[expect(
    clippy::expect_used,
    reason = "HKDF-SHA256 can expand to 16 bytes, and fmt::Write for String is infallible"
)]
pub fn compute_kek_fingerprint(kek: &[u8; 32]) -> String {
    let hk = Hkdf::<Sha256>::new(None, kek);
    let mut out = [0u8; FINGERPRINT_LEN];
    hk.expand(FINGERPRINT_CONTEXT, &mut out)
        .expect("16 bytes is within HKDF-SHA256's output limit");
    let mut hex = String::with_capacity(32);
    for byte in out {
        write!(hex, "{byte:02x}").expect("write to String cannot fail");
    }
    hex
}

/// Generates a random 32-byte data encryption key via the OS CSPRNG.
///
/// Panics if the OS CSPRNG is unavailable (this is the contract of `fill_bytes`).
pub(crate) fn generate_dek() -> [u8; 32] {
    let mut dek = [0u8; 32];
    rand::rng().fill_bytes(&mut dek);
    dek
}

/// Encrypts a DEK under a KEK using the existing AEAD.
pub fn wrap_dek(dek: &[u8; 32], kek: &[u8; 32]) -> Result<WrappedDek> {
    let blob = encrypt_payload(dek, kek)?;
    Ok(WrappedDek { blob })
}

/// Decrypts a wrapped DEK with a KEK. Returns error on authentication failure.
pub fn unwrap_dek(wrapped: &WrappedDek, kek: &[u8; 32]) -> Result<[u8; 32]> {
    let bytes = decrypt_payload(&wrapped.blob, kek)?;
    if bytes.len() != 32 {
        return Err(BackupError::UnwrappedDekWrongLength {
            actual: bytes.len(),
        });
    }
    let mut out = [0u8; 32];
    out.copy_from_slice(&bytes);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use adamantine_core::crypto::derive_key_set;
    use zeroize::Zeroizing;

    const TEST_PASSKEY: &str = "test-passkey-12345";
    const TEST_SALT: &[u8; 16] = b"0123456789abcdef";

    #[test]
    fn derive_backup_key_is_deterministic() {
        let key1 = *derive_key_set(Zeroizing::new(TEST_PASSKEY.to_owned()), TEST_SALT)
            .expect("key1")
            .backup_key();
        let key2 = *derive_key_set(Zeroizing::new(TEST_PASSKEY.to_owned()), TEST_SALT)
            .expect("key2")
            .backup_key();
        assert_eq!(key1, key2);
    }

    #[test]
    fn derive_backup_key_differs_from_db_key() {
        let backup_key = *derive_key_set(Zeroizing::new(TEST_PASSKEY.to_owned()), TEST_SALT)
            .expect("backup key")
            .backup_key();
        let db_key = adamantine_core::crypto::derive_key(TEST_PASSKEY, TEST_SALT).expect("db key");
        assert_ne!(backup_key, *db_key.as_bytes());
    }

    #[test]
    fn encrypt_then_decrypt_round_trip() {
        let key = *derive_key_set(Zeroizing::new(TEST_PASSKEY.to_owned()), TEST_SALT)
            .expect("key")
            .backup_key();
        let plaintext = b"hello, backup world!";

        let ciphertext = encrypt_payload(plaintext, &key).expect("encrypt");
        let decrypted = decrypt_payload(&ciphertext, &key).expect("decrypt");

        assert_eq!(decrypted, plaintext);
    }

    #[test]
    fn decrypt_with_wrong_key_fails() {
        let key = *derive_key_set(Zeroizing::new(TEST_PASSKEY.to_owned()), TEST_SALT)
            .expect("key")
            .backup_key();
        let wrong_key = *derive_key_set(Zeroizing::new("wrong-passkey".to_owned()), TEST_SALT)
            .expect("wrong key")
            .backup_key();

        let ciphertext = encrypt_payload(b"secret data", &key).expect("encrypt");
        let result = decrypt_payload(&ciphertext, &wrong_key);

        assert!(result.is_err());
    }

    #[test]
    fn decrypt_truncated_ciphertext_fails() {
        let key = *derive_key_set(Zeroizing::new(TEST_PASSKEY.to_owned()), TEST_SALT)
            .expect("key")
            .backup_key();
        let ciphertext = encrypt_payload(b"some data", &key).expect("encrypt");

        // Truncate to just the nonce, which drops the tag entirely
        let truncated = &ciphertext[..NONCE_LEN];
        let result = decrypt_payload(truncated, &key);

        assert!(result.is_err());
    }
}

#[cfg(test)]
mod kek_helpers_tests {
    use super::{compute_kek_fingerprint, unwrap_dek, wrap_dek};

    #[test]
    fn fingerprint_is_deterministic() {
        let key = [7u8; 32];
        assert_eq!(compute_kek_fingerprint(&key), compute_kek_fingerprint(&key));
    }

    #[test]
    fn fingerprint_is_32_lowercase_hex() {
        let fp = compute_kek_fingerprint(&[0u8; 32]);
        assert_eq!(fp.len(), 32);
        assert!(
            fp.chars()
                .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
        );
    }

    #[test]
    fn fingerprint_distinguishes_keys() {
        assert_ne!(
            compute_kek_fingerprint(&[1u8; 32]),
            compute_kek_fingerprint(&[2u8; 32])
        );
    }

    #[test]
    fn wrap_unwrap_round_trip() {
        let kek = [9u8; 32];
        let dek = [3u8; 32];
        let wrapped = wrap_dek(&dek, &kek).unwrap();
        let recovered = unwrap_dek(&wrapped, &kek).unwrap();
        assert_eq!(recovered, dek);
    }

    #[test]
    fn unwrap_rejects_wrong_kek() {
        let wrapped = wrap_dek(&[3u8; 32], &[9u8; 32]).unwrap();
        assert!(unwrap_dek(&wrapped, &[10u8; 32]).is_err());
    }
}
