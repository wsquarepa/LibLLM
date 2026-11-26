//! Passkey consumption and key-set derivation for data-directory unlocking.

pub use adamantine_core::crypto::KeySet;
use adamantine_core::crypto::{CryptoError, SALT_LEN};
use zeroize::Zeroizing;

/// Derives database and backup keys, zeroizing the consumed passkey on return.
/// Returns `CryptoError::KeyDerivation` when Argon2id derivation fails.
pub fn derive_key_set(
    passkey: Zeroizing<String>,
    salt: &[u8; SALT_LEN],
) -> Result<KeySet, CryptoError> {
    adamantine_core::crypto::derive_key_set(passkey, salt)
}
