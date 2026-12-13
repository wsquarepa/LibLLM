#![expect(
    clippy::unwrap_used,
    reason = "test helpers: a failed setup step should panic at its call site"
)]

mod common;

use common::key_set;

use adamantine_backup::crypto::unwrap_dek;
use adamantine_backup::index::{BackupType, FingerprintField, open_index};
use adamantine_backup::snapshot::create_snapshot;
use adamantine_core::config::BackupConfig;
use tempfile::TempDir;

fn dummy_config() -> BackupConfig {
    BackupConfig {
        enabled: true,
        keep_all_days: 7,
        keep_daily_days: 30,
        keep_weekly_days: 90,
        rebase_threshold_percent: 50,
        rebase_hard_ceiling: 10,
    }
}

fn setup_encrypted_db(data_dir: &std::path::Path, passkey: &str) {
    let db_path = data_dir.join("data.db");
    let conn = common::open_encrypted_conn(&db_path, &data_dir.join(".salt"), passkey);
    conn.execute_batch("PRAGMA journal_mode = WAL;").unwrap();
    conn.execute_batch("CREATE TABLE kv (k TEXT, v TEXT);")
        .unwrap();
}

fn insert_encrypted(data_dir: &std::path::Path, passkey: &str, k: &str, v: &str) {
    let db_path = data_dir.join("data.db");
    let conn = common::open_encrypted_conn(&db_path, &data_dir.join(".salt"), passkey);
    conn.execute(
        "INSERT INTO kv (k, v) VALUES (?1, ?2)",
        rusqlite::params![k, v],
    )
    .unwrap();
}

fn count_kv_encrypted(data_dir: &std::path::Path, passkey: &str) -> i64 {
    let db_path = data_dir.join("data.db");
    let conn = common::open_encrypted_conn(&db_path, &data_dir.join(".salt"), passkey);
    conn.query_row("SELECT COUNT(*) FROM kv", [], |row| row.get(0))
        .unwrap()
}

#[test]
fn new_base_backup_stamps_wrapped_dek_and_fingerprint() {
    let tmp = TempDir::new().unwrap();
    let data_dir = tmp.path();
    let passkey = "pw";
    let kek = *key_set(data_dir, passkey).backup_key();
    setup_encrypted_db(data_dir, passkey);

    create_snapshot(data_dir, Some(&key_set(data_dir, passkey)), &dummy_config()).unwrap();

    let idx_path = data_dir.join("backups/index.json");
    let index = open_index(&idx_path, Some(&key_set(data_dir, passkey))).unwrap();
    let base = index
        .entries
        .iter()
        .find(|e| e.entry_type == BackupType::Base)
        .expect("base exists");
    let wrapped = base.wrapped_dek.as_ref().expect("wrapped DEK on base");
    let _dek = unwrap_dek(wrapped, &kek).expect("DEK unwraps under current KEK");
    assert!(matches!(
        base.kek_fingerprint,
        Some(FingerprintField::Known(ref fp)) if fp.len() == 32
    ));
}

#[test]
fn diff_backup_reuses_chain_dek_and_restore_succeeds() {
    let tmp = TempDir::new().unwrap();
    let data_dir = tmp.path();
    let passkey = "pw";

    setup_encrypted_db(data_dir, passkey);
    insert_encrypted(data_dir, passkey, "a", "1");
    create_snapshot(data_dir, Some(&key_set(data_dir, passkey)), &dummy_config()).unwrap();

    insert_encrypted(data_dir, passkey, "b", "2");
    create_snapshot(data_dir, Some(&key_set(data_dir, passkey)), &dummy_config()).unwrap();

    let idx = open_index(
        &data_dir.join("backups/index.json"),
        Some(&key_set(data_dir, passkey)),
    )
    .unwrap();
    let diff = idx
        .entries
        .iter()
        .find(|e| e.entry_type == BackupType::Diff)
        .expect("diff present");
    assert!(
        diff.wrapped_dek.is_none(),
        "diff must not carry its own DEK"
    );

    let last_id = idx.entries.last().unwrap().id.clone();
    adamantine_backup::restore::restore_to_point(
        data_dir,
        &last_id,
        Some(&key_set(data_dir, passkey)),
        None,
    )
    .unwrap();
    assert_eq!(count_kv_encrypted(data_dir, passkey), 2);
}
