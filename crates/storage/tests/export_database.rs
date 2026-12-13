#![expect(
    clippy::unwrap_used,
    reason = "test helpers: a failed setup step should panic at its call site"
)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use adamantine_core::crypto::{DerivedKey, derive_key};
use adamantine_core::persona::PersonaFile;
use adamantine_storage::DbError;
use adamantine_storage::db::Database;
use adamantine_storage::db::export::hold::ExportHold;
use adamantine_storage::db::export::{ExportCancel, export_database};
use adamantine_storage::db::migrations::rewind::stamp_newer_schema;
use rusqlite::Connection;
use rusqlite::types::Value;
use tempfile::TempDir;

fn test_key() -> DerivedKey {
    derive_key("export-passkey", &[3; adamantine_core::crypto::SALT_LEN]).unwrap()
}

/// A current-schema database at `dir/data.db` holding one Persona.
fn seeded_source(dir: &Path, key: Option<&DerivedKey>) -> PathBuf {
    let path = dir.join("data.db");
    let db = Database::open(&path, key).unwrap();
    db.insert_persona(&PersonaFile {
        name: "Alice".to_owned(),
        persona: "curious".to_owned(),
    })
    .unwrap();
    path
}

fn open_raw(path: &Path, key: Option<&DerivedKey>) -> Connection {
    let conn = Connection::open(path).unwrap();
    if let Some(key) = key {
        conn.execute_batch(&key.key_pragma()).unwrap();
    }
    conn
}

/// Every table's rows by table name, in each table's scan order, which `sqlcipher_export`
/// keeps because it copies each table with one `INSERT ... SELECT *`.
fn contents(conn: &Connection) -> Vec<(String, Vec<Vec<Value>>)> {
    let mut tables = conn
        .prepare("SELECT name FROM sqlite_schema WHERE type = 'table' ORDER BY name")
        .unwrap();
    let names: Vec<String> = tables
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    names
        .into_iter()
        .map(|name| {
            let mut select = conn
                .prepare(&format!("SELECT * FROM \"{}\"", name.replace('"', "\"\"")))
                .unwrap();
            let width = select.column_count();
            let rows = select
                .query_map([], |row| (0..width).map(|index| row.get(index)).collect())
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap();
            (name, rows)
        })
        .collect()
}

fn assert_exports_identical_plaintext(key: Option<&DerivedKey>) {
    let source_dir = TempDir::new().unwrap();
    let source = seeded_source(source_dir.path(), key);
    let destination_dir = TempDir::new().unwrap();
    let destination = destination_dir.path().join("copy.sqlite");

    export_database(&source, key, &destination, &ExportCancel::default()).unwrap();

    let copy = Database::open_for_reading(&destination, None).unwrap();
    assert_eq!(copy.list_personas().unwrap().len(), 1);
    drop(copy);
    assert_eq!(
        contents(&open_raw(&destination, None)),
        contents(&open_raw(&source, key))
    );
}

#[test]
fn an_encrypted_source_exports_an_identical_plaintext_copy() {
    assert_exports_identical_plaintext(Some(&test_key()));
}

#[test]
fn a_plaintext_source_exports_an_identical_plaintext_copy() {
    assert_exports_identical_plaintext(None);
}

/// How long a test waits for another thread to reach a state before failing.
const WAIT_LIMIT: Duration = Duration::from_secs(30);

/// Spins until `reached` holds. Panics, naming `state`, if `worker` finishes first or
/// `WAIT_LIMIT` passes, so a run that never reaches it fails instead of hanging.
fn wait_until<T>(state: &str, worker: &JoinHandle<T>, reached: impl Fn() -> bool) {
    let deadline = Instant::now() + WAIT_LIMIT;
    while !reached() {
        assert!(!worker.is_finished(), "the worker finished before {state}");
        assert!(Instant::now() < deadline, "timed out waiting for {state}");
        std::thread::yield_now();
    }
}

/// Rows the table `bulk` holds before any write, enough to keep the export busy copying it.
const BULK_ROWS: i64 = 20_000;

/// The seeded source with the `AUTOINCREMENT` table `bulk` of `BULK_ROWS` rows of 1 KiB.
/// `sqlcipher_export` copies `sqlite_sequence` in a statement of its own after every table, so
/// a copy that mixes two states records a later sequence than its rows.
fn bulky_source(dir: &Path, key: &DerivedKey) -> PathBuf {
    let path = seeded_source(dir, Some(key));
    open_raw(&path, Some(key))
        .execute_batch(&format!(
            "CREATE TABLE bulk (id INTEGER PRIMARY KEY AUTOINCREMENT, payload BLOB NOT NULL);
             WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < {BULK_ROWS})
             INSERT INTO bulk (payload) SELECT randomblob(1024) FROM n;"
        ))
        .unwrap();
    path
}

#[test]
fn a_write_committed_during_the_export_is_copied_wholly_or_not_at_all() {
    let key = test_key();
    let source_dir = TempDir::new().unwrap();
    let source = bulky_source(source_dir.path(), &key);
    let destination_dir = TempDir::new().unwrap();
    let destination = destination_dir.path().join("copy.sqlite");
    let stop = Arc::new(AtomicBool::new(false));
    let commits = Arc::new(AtomicU64::new(0));

    let writer = std::thread::spawn({
        let (source, key, stop, commits) =
            (source.clone(), key.clone(), stop.clone(), commits.clone());
        move || {
            let conn = open_raw(&source, Some(&key));
            while !stop.load(Ordering::SeqCst) {
                conn.execute("INSERT INTO bulk (payload) VALUES (x'')", [])
                    .unwrap();
                commits.fetch_add(1, Ordering::SeqCst);
            }
        }
    });
    wait_until("the writer's first commit", &writer, || {
        commits.load(Ordering::SeqCst) > 0
    });

    let before = commits.load(Ordering::SeqCst);
    let exported = export_database(&source, Some(&key), &destination, &ExportCancel::default());
    let during = commits.load(Ordering::SeqCst) - before;
    stop.store(true, Ordering::SeqCst);
    writer.join().unwrap();
    exported.unwrap();

    assert!(during > 0, "no write was committed during the export");
    let copy = open_raw(&destination, None);
    let (rows_up_to, sequence): (i64, i64) = copy
        .query_row(
            "SELECT (SELECT MAX(id) FROM bulk), \
                    (SELECT seq FROM sqlite_sequence WHERE name = 'bulk')",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(rows_up_to, sequence);
}

fn temp_file_of(destination: &Path) -> PathBuf {
    let mut path = destination.as_os_str().to_owned();
    path.push(".tmp");
    PathBuf::from(path)
}

fn entries(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect()
}

#[test]
fn an_export_cancelled_while_under_way_leaves_neither_the_copy_nor_its_temporary_file() {
    let key = test_key();
    let source_dir = TempDir::new().unwrap();
    let source = seeded_source(source_dir.path(), Some(&key));
    let destination_dir = TempDir::new().unwrap();
    let destination = destination_dir.path().join("copy.sqlite");
    let hold = ExportHold::new(&destination);
    let cancel = ExportCancel::default();

    let run = std::thread::spawn({
        let (destination, cancel) = (destination.clone(), cancel.clone());
        move || export_database(&source, Some(&key), &destination, &cancel)
    });
    wait_until("the export reached its hold", &run, || hold.reached());
    assert!(temp_file_of(&destination).exists(), "the run is under way");
    cancel.cancel();
    hold.release();

    let exported = run.join().unwrap();
    assert!(
        matches!(exported, Err(DbError::ExportCancelled)),
        "{exported:?}"
    );
    assert_eq!(entries(destination_dir.path()), Vec::<PathBuf>::new());
}

#[test]
fn an_export_cancelled_before_it_starts_writes_nothing() {
    let source_dir = TempDir::new().unwrap();
    let source = seeded_source(source_dir.path(), None);
    let destination_dir = TempDir::new().unwrap();
    let destination = destination_dir.path().join("copy.sqlite");
    let cancel = ExportCancel::default();
    cancel.cancel();

    let exported = export_database(&source, None, &destination, &cancel);

    assert!(
        matches!(exported, Err(DbError::ExportCancelled)),
        "{exported:?}"
    );
    assert_eq!(entries(destination_dir.path()), Vec::<PathBuf>::new());
}

#[test]
fn a_stale_temporary_file_is_cleared() {
    let source_dir = TempDir::new().unwrap();
    let source = seeded_source(source_dir.path(), None);
    let destination_dir = TempDir::new().unwrap();
    let destination = destination_dir.path().join("copy.sqlite");
    std::fs::write(temp_file_of(&destination), b"left by a crashed run").unwrap();

    export_database(&source, None, &destination, &ExportCancel::default()).unwrap();

    assert_eq!(entries(destination_dir.path()), vec![destination.clone()]);
    let copy = Database::open_for_reading(&destination, None).unwrap();
    assert_eq!(copy.list_personas().unwrap().len(), 1);
}

#[test]
fn a_source_with_an_older_schema_is_refused_before_anything_is_copied() {
    let source_dir = TempDir::new().unwrap();
    let source = source_dir.path().join("data.db");
    Connection::open(&source)
        .unwrap()
        .execute_batch(
            "CREATE TABLE schema_version (version INTEGER NOT NULL);
             INSERT INTO schema_version (version) VALUES (1);",
        )
        .unwrap();
    let destination_dir = TempDir::new().unwrap();
    let destination = destination_dir.path().join("copy.sqlite");

    let exported = export_database(&source, None, &destination, &ExportCancel::default());

    assert!(
        matches!(exported, Err(DbError::SchemaOutdated { found: 1, .. })),
        "{exported:?}"
    );
    assert_eq!(entries(destination_dir.path()), Vec::<PathBuf>::new());
}

#[test]
fn a_source_with_a_newer_schema_is_refused_before_anything_is_copied() {
    let source_dir = TempDir::new().unwrap();
    let source = seeded_source(source_dir.path(), None);
    stamp_newer_schema(&Connection::open(&source).unwrap()).unwrap();
    let destination_dir = TempDir::new().unwrap();
    let destination = destination_dir.path().join("copy.sqlite");

    let error = export_database(&source, None, &destination, &ExportCancel::default())
        .expect_err("a newer schema is refused");

    assert!(error.to_string().contains("update the app"), "{error:?}");
    assert_eq!(entries(destination_dir.path()), Vec::<PathBuf>::new());
}

#[cfg(unix)]
#[test]
fn the_copy_is_private_to_its_owner() {
    use std::os::unix::fs::PermissionsExt;

    let source_dir = TempDir::new().unwrap();
    let source = seeded_source(source_dir.path(), None);
    let destination_dir = TempDir::new().unwrap();
    let destination = destination_dir.path().join("copy.sqlite");

    export_database(&source, None, &destination, &ExportCancel::default()).unwrap();

    let mode = std::fs::metadata(&destination)
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600, "{mode:o}");
}

#[cfg(unix)]
#[test]
fn paths_that_are_not_utf8_are_exported() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let not_utf8 = OsStr::from_bytes(b"caf\xe9 %3F?#");
    let source_root = TempDir::new().unwrap();
    let source_dir = source_root.path().join(not_utf8);
    std::fs::create_dir(&source_dir).unwrap();
    let key = test_key();
    let source = seeded_source(&source_dir, Some(&key));
    let destination_dir = TempDir::new().unwrap();
    let destination = destination_dir.path().join(not_utf8);

    export_database(&source, Some(&key), &destination, &ExportCancel::default()).unwrap();

    let copy = Database::open_for_reading(&destination, None).unwrap();
    assert_eq!(copy.list_personas().unwrap().len(), 1);
}

/// A connection to `path` kept open, so SQLite keeps its `-wal` and `-shm` files on disk as it
/// does for the live database.
fn hold_open(path: &Path) -> Database {
    let db = Database::open(path, None).unwrap();
    db.list_personas().unwrap();
    db
}

#[test]
fn a_destination_that_is_the_source_or_its_wal_files_is_refused_and_nothing_is_written() {
    let source_dir = TempDir::new().unwrap();
    let source = seeded_source(source_dir.path(), None);
    let _open = hold_open(&source);
    let before = std::fs::read(&source).unwrap();
    std::fs::create_dir(source_dir.path().join("sub")).unwrap();
    let hard_link = source_dir.path().join("sub").join("linked.db");
    std::fs::hard_link(&source, &hard_link).unwrap();
    let listed = entries(source_dir.path());

    for destination in [
        source.clone(),
        source_dir.path().join("data.db-wal"),
        source_dir.path().join("data.db-shm"),
        source_dir.path().join("sub").join("..").join("data.db"),
        hard_link,
    ] {
        let exported = export_database(&source, None, &destination, &ExportCancel::default());

        assert!(
            matches!(&exported, Err(DbError::ExportOntoSource { destination: refused }) if *refused == destination),
            "{}: {exported:?}",
            destination.display()
        );
    }
    assert_eq!(std::fs::read(&source).unwrap(), before);
    assert_eq!(entries(source_dir.path()), listed);
}

#[test]
fn the_absent_wal_files_of_a_closed_source_are_refused_and_nothing_is_written() {
    let source_dir = TempDir::new().unwrap();
    let source = seeded_source(source_dir.path(), None);
    std::fs::create_dir(source_dir.path().join("sub")).unwrap();
    let listed = entries(source_dir.path());

    for destination in [
        source_dir.path().join("data.db-wal"),
        source_dir.path().join("sub").join("..").join("data.db-shm"),
    ] {
        assert!(!destination.exists(), "{}", destination.display());

        let exported = export_database(&source, None, &destination, &ExportCancel::default());

        assert!(
            matches!(&exported, Err(DbError::ExportOntoSource { destination: refused }) if *refused == destination),
            "{}: {exported:?}",
            destination.display()
        );
    }
    assert_eq!(entries(source_dir.path()), listed);
}

/// Linux file systems tell names apart by case, so a name differing from the database's only
/// in case is another file.
#[cfg(target_os = "linux")]
#[test]
fn a_distinct_file_whose_name_differs_from_the_source_only_in_case_is_written() {
    let source_dir = TempDir::new().unwrap();
    let source = seeded_source(source_dir.path(), None);
    let before = std::fs::read(&source).unwrap();
    let destination = source_dir.path().join("DATA.db");
    std::fs::write(&destination, b"an earlier copy").unwrap();

    export_database(&source, None, &destination, &ExportCancel::default()).unwrap();

    let copy = Database::open_for_reading(&destination, None).unwrap();
    assert_eq!(copy.list_personas().unwrap().len(), 1);
    assert_eq!(std::fs::read(&source).unwrap(), before);
}

#[cfg(unix)]
#[test]
fn a_destination_at_the_target_of_a_symlinked_source_is_refused() {
    let real_dir = TempDir::new().unwrap();
    let real = seeded_source(real_dir.path(), None);
    let _open = hold_open(&real);
    let before = std::fs::read(&real).unwrap();
    let link_dir = TempDir::new().unwrap();
    let link = link_dir.path().join("data.db");
    std::os::unix::fs::symlink(&real, &link).unwrap();

    for destination in [real.clone(), real_dir.path().join("data.db-wal")] {
        let exported = export_database(&link, None, &destination, &ExportCancel::default());

        assert!(
            matches!(&exported, Err(DbError::ExportOntoSource { .. })),
            "{}: {exported:?}",
            destination.display()
        );
    }
    assert_eq!(std::fs::read(&real).unwrap(), before);
}
