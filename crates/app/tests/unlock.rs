use adamantine_app::unlock::{KeySet, derive_key_set};
use adamantine_core::crypto::derive_key;
use zeroize::Zeroizing;

#[test]
fn unlock_returns_separate_database_and_backup_keys() {
    let salt = *b"0123456789abcdef";
    let keys: KeySet = derive_key_set(Zeroizing::new("test-passkey-12345".into()), &salt).unwrap();
    let database_key = derive_key("test-passkey-12345", &salt).unwrap();
    assert_eq!(keys.db_key().as_bytes(), database_key.as_bytes());
    assert_ne!(keys.backup_key(), keys.db_key().as_bytes());
    let repeated = derive_key_set(Zeroizing::new("test-passkey-12345".into()), &salt).unwrap();
    assert_eq!(keys.backup_key(), repeated.backup_key());
    let different = derive_key_set(Zeroizing::new("different-passkey".into()), &salt).unwrap();
    assert_ne!(keys.backup_key(), different.backup_key());
}
