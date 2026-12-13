#![expect(
    clippy::unwrap_used,
    reason = "test helpers: a failed setup step should panic at its call site"
)]

use std::path::Path;

use adamantine_backup::BackupConfig;
use adamantine_backup::index::load_index;
use adamantine_backup::kill_point::recording::{State, states_during};
use adamantine_backup::rekey::{
    JOURNAL_FILENAME, PRE_REKEY_SIDECAR, prepare_rekey, settle_rekey, sidecar_path,
};
use adamantine_backup::restore::restore_to_point;
use adamantine_backup::snapshot::create_snapshot;
use adamantine_backup::verify::verify_chain;
use adamantine_core::crypto::{KeySet, derive_key_set, load_or_create_salt};
use zeroize::Zeroizing;

fn keys(dir: &Path, passkey: &str) -> KeySet {
    let salt = load_or_create_salt(&dir.join(".salt")).unwrap();
    derive_key_set(Zeroizing::new(passkey.to_owned()), &salt).unwrap()
}

#[test]
fn rewrap_with_key_sets_preserves_chain_content() {
    let dir = tempfile::tempdir().unwrap();
    let old_keys = keys(dir.path(), "old-passkey");
    let new_keys = keys(dir.path(), "new-passkey");
    let conn = rusqlite::Connection::open(dir.path().join("data.db")).unwrap();
    conn.execute_batch(&old_keys.db_key().key_pragma()).unwrap();
    conn.execute_batch("CREATE TABLE notes (value TEXT); INSERT INTO notes VALUES ('preserved');")
        .unwrap();
    drop(conn);
    create_snapshot(dir.path(), Some(&old_keys), &BackupConfig::default()).unwrap();
    let before = load_index(&dir.path().join("backups/index.json")).unwrap();
    prepare_rekey(dir.path(), &old_keys, &new_keys).unwrap();
    settle_rekey(dir.path(), Some(new_keys.backup_key())).unwrap();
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

// `fixtures/interrupted-rekey` was written by the code of commit a14e0292, the last one that copied
// the index aside and saved the new one before the database changed, with its test-support
// Argon2 parameters (8 KiB, one iteration). A throwaway test in this directory made an encrypted
// database with `CREATE TABLE notes (value TEXT)` under "fixture-old"; inserted 'one', 'two' and
// 'three', calling `create_snapshot` after each with `rebase_hard_ceiling: 1` (a base, its diff and
// a second base); called `prepare_rekey` to "fixture-new" and copied the database to
// `data.db.old-passkey`; then ran `PRAGMA rekey` on it and moved it to `data.db.new-passkey`.
const FIXTURE: &str = "tests/fixtures/interrupted-rekey";
const FIXTURE_OLD: &str = "fixture-old";
const FIXTURE_NEW: &str = "fixture-new";

/// Where an older build's passkey change was killed, by what it left.
struct OlderStop {
    after: &'static str,
    database: &'static str,
    opens_with: &'static str,
    journal: bool,
    index_saved: bool,
}

const OLDER_STOPS: [OlderStop; 5] = [
    OlderStop {
        after: "sidecar",
        database: "data.db.old-passkey",
        opens_with: FIXTURE_OLD,
        journal: false,
        index_saved: false,
    },
    OlderStop {
        after: "journal",
        database: "data.db.old-passkey",
        opens_with: FIXTURE_OLD,
        journal: true,
        index_saved: false,
    },
    OlderStop {
        after: "index",
        database: "data.db.old-passkey",
        opens_with: FIXTURE_OLD,
        journal: true,
        index_saved: true,
    },
    OlderStop {
        after: "database",
        database: "data.db.new-passkey",
        opens_with: FIXTURE_NEW,
        journal: true,
        index_saved: true,
    },
    OlderStop {
        after: "journal removed",
        database: "data.db.new-passkey",
        opens_with: FIXTURE_NEW,
        journal: false,
        index_saved: true,
    },
];

fn older_directory(stop: &OlderStop) -> tempfile::TempDir {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join(FIXTURE);
    let dir = tempfile::tempdir().unwrap();
    let backups = dir.path().join("backups");
    std::fs::create_dir(&backups).unwrap();
    std::fs::copy(fixture.join(".salt"), dir.path().join(".salt")).unwrap();
    std::fs::copy(fixture.join(stop.database), dir.path().join("data.db")).unwrap();
    for entry in std::fs::read_dir(fixture.join("backups")).unwrap() {
        let entry = entry.unwrap();
        std::fs::copy(entry.path(), backups.join(entry.file_name())).unwrap();
    }
    if !stop.journal {
        std::fs::remove_file(backups.join(JOURNAL_FILENAME)).unwrap();
    }
    if !stop.index_saved {
        std::fs::copy(backups.join(PRE_REKEY_SIDECAR), backups.join("index.json")).unwrap();
    }
    dir
}

/// Checks that the database of `dir` opens with `keys` and that all three points verify and
/// restore with them, and returns what a kill after each step of settling the change leaves.
fn assert_settles(dir: &Path, keys: &KeySet, state: &str) -> Vec<State> {
    let rows = || -> rusqlite::Result<i64> {
        let conn = rusqlite::Connection::open(dir.join("data.db"))?;
        conn.execute_batch(&keys.db_key().key_pragma())?;
        conn.query_row("SELECT count(*) FROM notes", [], |row| row.get(0))
    };
    assert_eq!(rows(), Ok(3), "{state}");

    let (settled, states) = states_during(dir, || settle_rekey(dir, Some(keys.backup_key())));

    settled.unwrap_or_else(|error| panic!("{state}: {error:?}"));
    let backups = dir.join("backups");
    assert!(!backups.join(JOURNAL_FILENAME).exists(), "{state}");
    assert!(!backups.join(PRE_REKEY_SIDECAR).exists(), "{state}");
    let verified = verify_chain(dir, Some(keys), None, true).unwrap();
    assert_eq!(verified.errors, Vec::<String>::new(), "{state}");
    let index = load_index(&backups.join("index.json")).unwrap();
    assert_eq!(index.entries.len(), 3, "{state}");
    for (entry, expected) in index.entries.iter().zip(1..) {
        restore_to_point(dir, &entry.id, Some(keys), None)
            .unwrap_or_else(|error| panic!("{state}: {error:?}"));
        assert_eq!(rows(), Ok(expected), "{state}");
    }
    states
}

#[test]
fn a_change_an_older_build_was_killed_in_settles_to_the_passkey_that_opens_the_database() {
    for stop in &OLDER_STOPS {
        let dir = older_directory(stop);
        let opening = keys(dir.path(), stop.opens_with);

        let states = assert_settles(dir.path(), &opening, stop.after);

        assert!(!states.is_empty());
        for again in states {
            let state = format!("{}, then settling up to {}", stop.after, again.change);
            assert_settles(again.dir.path(), &opening, &state);
        }
    }
}

#[test]
fn a_copy_of_the_index_that_a_power_cut_shortened_is_not_put_in_its_place() {
    let dir = older_directory(&OLDER_STOPS[2]);
    let backups = dir.path().join("backups");
    let index = std::fs::read(backups.join("index.json")).unwrap();
    let copy = sidecar_path(&backups);
    let whole = std::fs::read(&copy).unwrap();
    std::fs::write(&copy, &whole[..whole.len() / 2]).unwrap();

    let settled = settle_rekey(dir.path(), Some(keys(dir.path(), FIXTURE_OLD).backup_key()));

    assert!(settled.is_err());
    assert_eq!(std::fs::read(backups.join("index.json")).unwrap(), index);
    assert!(backups.join(JOURNAL_FILENAME).exists());
}
