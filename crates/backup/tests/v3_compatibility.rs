use adamantine_backup::index::{BackupType, load_index};
use adamantine_backup::restore::restore_to_point;
use adamantine_backup::verify::verify_chain;
use adamantine_core::crypto::{derive_key_set, load_or_create_salt};
use zeroize::Zeroizing;

#[test]
fn key_sets_verify_and_restore_a_3x_base_and_diff() {
    // Captured with the pre-key-set API and its test-support Argon2 parameters
    // (8 KiB, one iteration). Fixture passkey: v3-fixture-passkey.
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/v3-chain");
    for archived in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        std::fs::copy(fixture.join(".salt"), dir.path().join(".salt")).unwrap();
        let backups = dir.path().join("backups");
        std::fs::create_dir(&backups).unwrap();
        for entry in std::fs::read_dir(fixture.join("backups")).unwrap() {
            let entry = entry.unwrap();
            std::fs::copy(entry.path(), backups.join(entry.file_name())).unwrap();
        }
        let salt = load_or_create_salt(&dir.path().join(".salt")).unwrap();
        let fixture_keys =
            derive_key_set(Zeroizing::new("v3-fixture-passkey".into()), &salt).unwrap();
        let current_keys = if archived {
            let current_salt = [42; adamantine_core::crypto::SALT_LEN];
            std::fs::write(dir.path().join(".salt"), current_salt).unwrap();
            Some(derive_key_set(Zeroizing::new("current-passkey".into()), &current_salt).unwrap())
        } else {
            None
        };
        let keys = current_keys.as_ref().unwrap_or(&fixture_keys);
        let archived_keys = archived.then_some(&fixture_keys);
        if archived {
            let missing = verify_chain(dir.path(), Some(keys), None, true).unwrap();
            assert!(!missing.errors.is_empty());
        }
        let result = verify_chain(dir.path(), Some(keys), archived_keys, true).unwrap();
        assert_eq!(result.checked_count, 2);
        assert!(result.errors.is_empty(), "{:?}", result.errors);
        let index = load_index(&backups.join("index.json")).unwrap();
        assert_eq!(index.entries[0].entry_type, BackupType::Base);
        assert_eq!(index.entries[1].entry_type, BackupType::Diff);
        for (entry, expected) in [
            (&index.entries[0], vec!["base from 3.x"]),
            (&index.entries[1], vec!["base from 3.x", "diff from 3.x"]),
        ] {
            restore_to_point(dir.path(), &entry.id, Some(keys), archived_keys).unwrap();
            let conn = rusqlite::Connection::open(dir.path().join("data.db")).unwrap();
            conn.execute_batch(&keys.db_key().key_pragma()).unwrap();
            let mut stmt = conn
                .prepare("SELECT value FROM fixture ORDER BY rowid")
                .unwrap();
            let rows: Vec<String> = stmt
                .query_map([], |row| row.get(0))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap();
            assert_eq!(rows, expected);
        }
    }
}
