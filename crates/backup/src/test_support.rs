use std::path::Path;

/// Derives the key set for an encrypted test data directory.
pub fn key_set(data_dir: &Path, passkey: &str) -> libllm_core::crypto::KeySet {
    let salt = libllm_core::crypto::load_or_create_salt(&data_dir.join(".salt")).unwrap();
    libllm_core::crypto::derive_key_set(zeroize::Zeroizing::new(passkey.to_owned()), &salt).unwrap()
}
