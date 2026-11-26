use adamantine_backup::BackupConfig;
use adamantine_backup::index::load_index;
use adamantine_backup::rekey::{finalize_rekey, prepare_rekey};
use adamantine_backup::snapshot::create_snapshot;
use adamantine_backup::verify::verify_chain;
use adamantine_core::crypto::{derive_key_set, load_or_create_salt};
use zeroize::Zeroizing;

#[test]
fn rewrap_with_key_sets_preserves_chain_content() {
    let dir = tempfile::tempdir().unwrap();
    let salt = load_or_create_salt(&dir.path().join(".salt")).unwrap();
    let old_keys = derive_key_set(Zeroizing::new("old-passkey".into()), &salt).unwrap();
    let new_keys = derive_key_set(Zeroizing::new("new-passkey".into()), &salt).unwrap();
    let conn = rusqlite::Connection::open(dir.path().join("data.db")).unwrap();
    conn.execute_batch(&old_keys.db_key().key_pragma()).unwrap();
    conn.execute_batch("CREATE TABLE notes (value TEXT); INSERT INTO notes VALUES ('preserved');")
        .unwrap();
    drop(conn);
    create_snapshot(dir.path(), Some(&old_keys), &BackupConfig::default()).unwrap();
    let before = load_index(&dir.path().join("backups/index.json")).unwrap();
    prepare_rekey(dir.path(), &old_keys, &new_keys).unwrap();
    finalize_rekey(dir.path()).unwrap();
    let result = verify_chain(dir.path(), Some(&new_keys), None, true).unwrap();
    assert_eq!(result.checked_count, 1);
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    let after = load_index(&dir.path().join("backups/index.json")).unwrap();
    assert_eq!(
        after.entries[0].plaintext_hash,
        before.entries[0].plaintext_hash
    );
    let old_result = verify_chain(dir.path(), Some(&old_keys), None, true).unwrap();
    assert!(!old_result.errors.is_empty());
}
