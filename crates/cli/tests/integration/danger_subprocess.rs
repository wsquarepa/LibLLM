//! Subprocess test for the debug Destroy All Data action.

#![cfg(all(debug_assertions, not(target_os = "windows")))]

use crate::common;

use std::process::Command;

use adamantine_app::writer_lock::WriterLock;
use adamantine_storage::db::Database;

#[test]
fn destroy_all_creates_snapshot_and_preserves_lock_files() {
    let data_dir = tempfile::TempDir::new().unwrap();
    let snapshot_dir = tempfile::TempDir::new().unwrap();

    // Seed a database so the data dir is recognized as a valid admc dir.
    Database::open(&data_dir.path().join("data.db"), None).expect("seed db");

    let output = Command::new(common::client_bin())
        .args([
            "-d",
            data_dir.path().to_str().unwrap(),
            "--no-encrypt",
            "--debug-trigger-destroy-all",
        ])
        .env("TMPDIR", snapshot_dir.path())
        .output()
        .expect("spawn client with debug flag");
    assert!(
        output.status.success(),
        "client exited nonzero: {:?}\nstderr: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );

    let snaps: Vec<_> = std::fs::read_dir(snapshot_dir.path())
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().starts_with("adamantine-"))
        .collect();
    assert_eq!(
        snaps.len(),
        1,
        "expected exactly one snapshot file, got {}",
        snaps.len()
    );

    let mut remaining: Vec<_> = std::fs::read_dir(data_dir.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    remaining.sort_unstable();
    assert_eq!(remaining, [".lock", ".lock.pid"]);
    let _lock =
        WriterLock::acquire(data_dir.path()).expect("the destroy process released its lock");
}
