//! A database written by a newer build: refused by every way of opening it, and left as it was.

#![expect(
    clippy::unwrap_used,
    reason = "test helpers: a failed setup step should panic at its call site"
)]

use std::path::{Path, PathBuf};

use adamantine_core::crypto::{DerivedKey, SALT_LEN, derive_key};
use adamantine_storage::db::migrations::rewind::stamp_newer_schema;
use adamantine_storage::db::{CURRENT_VERSION, Database};
use adamantine_storage::error::Result;
use rusqlite::Connection;

type Opener = fn(&Path, Option<&DerivedKey>) -> Result<()>;

const OPENERS: [(&str, Opener); 5] = [
    ("open", |path, key| Database::open(path, key).map(drop)),
    ("open_current", |path, key| {
        Database::open_current(path, key).map(drop)
    }),
    ("open_for_reading", |path, key| {
        Database::open_for_reading(path, key).map(drop)
    }),
    ("open_read_only", |path, key| {
        Database::open_read_only(path, key).map(drop)
    }),
    ("open_read_only_at_any_version", |path, key| {
        Database::open_read_only_at_any_version(path, key).map(drop)
    }),
];

fn write_ahead_log(database: &Path) -> PathBuf {
    database.with_extension("db-wal")
}

/// A database in `dir` whose newer version is still in its write-ahead log, as a newer build
/// that was killed leaves it.
fn killed_newer_build(dir: &Path, key: Option<&DerivedKey>) -> PathBuf {
    let running_dir = tempfile::tempdir().unwrap();
    let running = running_dir.path().join("data.db");
    drop(Database::open(&running, key).unwrap());
    let connection = Connection::open(&running).unwrap();
    if let Some(key) = key {
        connection.execute_batch(&key.key_pragma()).unwrap();
    }
    stamp_newer_schema(&connection).unwrap();
    let killed = dir.join("data.db");
    std::fs::copy(&running, &killed).unwrap();
    std::fs::copy(write_ahead_log(&running), write_ahead_log(&killed)).unwrap();
    killed
}

#[test]
fn every_way_of_opening_a_newer_schema_is_refused_and_writes_nothing() {
    let key = derive_key("a passkey", &[3; SALT_LEN]).unwrap();
    for (opener, open) in OPENERS {
        for key in [None, Some(&key)] {
            let case = format!("{opener}, encrypted: {}", key.is_some());
            let dir = tempfile::tempdir().unwrap();
            let path = killed_newer_build(dir.path(), key);
            let files = [path.clone(), write_ahead_log(&path)];
            let before = files.clone().map(|file| std::fs::read(file).unwrap());

            let error = open(&path, key).expect_err(&case);

            assert_eq!(
                error.to_string(),
                format!(
                    "the database {} has schema version {}, newer than the {CURRENT_VERSION} this \
                     version of the app knows; update the app to open it",
                    path.display(),
                    CURRENT_VERSION + 1
                ),
                "{case}"
            );
            let after = files.map(|file| std::fs::read(file).unwrap_or_default());
            assert!(after == before, "{case}: the database was written to");
        }
    }
}
