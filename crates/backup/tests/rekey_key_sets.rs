#![expect(
    clippy::unwrap_used,
    reason = "test helpers: a failed setup step should panic at its call site"
)]

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::Path;

use adamantine_backup::crypto::wrap_dek;
use adamantine_backup::error::BackupError;
use adamantine_backup::format::decode_base_blob;
use adamantine_backup::index::{BackupIndex, BackupType, load_index, open_index, save_index};
use adamantine_backup::kill_point::recording::{State, states_during};
use adamantine_backup::rekey::{JOURNAL_FILENAME, PRE_REKEY_SIDECAR, prepare_rekey, settle_rekey};
use adamantine_backup::restore::restore_to_point;
use adamantine_backup::snapshot::{
    Snapshot, create_snapshot, create_snapshot_if_changed, rebuild_index,
};
use adamantine_backup::verify::verify_chain;
use adamantine_core::config::BackupConfig;
use adamantine_core::crypto::{KeySet, derive_key_set, load_or_create_salt};
use zeroize::Zeroizing;

fn keys(dir: &Path, passkey: &str) -> KeySet {
    let salt = load_or_create_salt(&dir.join(".salt")).unwrap();
    derive_key_set(Zeroizing::new(passkey.to_owned()), &salt).unwrap()
}

/// A directory with one backup point, a base, and the keys of its passkey "old-passkey".
fn directory_with_a_base() -> (tempfile::TempDir, KeySet) {
    let dir = tempfile::tempdir().unwrap();
    let old_keys = keys(dir.path(), "old-passkey");
    let conn = rusqlite::Connection::open(dir.path().join("data.db")).unwrap();
    conn.execute_batch(&old_keys.db_key().key_pragma()).unwrap();
    conn.execute_batch("CREATE TABLE notes (value TEXT); INSERT INTO notes VALUES ('preserved');")
        .unwrap();
    drop(conn);
    create_snapshot(dir.path(), Some(&old_keys), &BackupConfig::default()).unwrap();
    (dir, old_keys)
}

fn change_passkey(dir: &Path, old: &KeySet, new: &KeySet) {
    prepare_rekey(dir, old, new).unwrap();
    rekey_database(dir, old, new);
    settle_rekey(dir, Some(new)).unwrap();
}

#[test]
fn rewrap_with_key_sets_preserves_chain_content() {
    let (dir, old_keys) = directory_with_a_base();
    let new_keys = keys(dir.path(), "new-passkey");
    let before = load_index(&dir.path().join("backups/index.json")).unwrap();
    change_passkey(dir.path(), &old_keys, &new_keys);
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

/// What the plain check, and then the full one, find wrong.
fn check_errors(dir: &Path, keys: &KeySet) -> [Vec<String>; 2] {
    [false, true].map(|full| verify_chain(dir, Some(keys), None, full).unwrap().errors)
}

#[test]
fn a_passkey_change_leaves_a_damaged_base_named_until_a_good_copy_is_back() {
    type Damage = fn(&mut Vec<u8>);
    let damages: [(&str, Damage); 2] = [
        ("a flipped byte", |file| *file.last_mut().unwrap() ^= 1),
        ("overwritten", |file| *file = b"damaged".to_vec()),
    ];
    for (case, damage) in damages {
        let (dir, old) = directory_with_a_base();
        let dir = dir.path();
        let [new, third] = ["new-passkey", "third-passkey"].map(|passkey| keys(dir, passkey));
        let base = load_index(&dir.join("backups/index.json")).unwrap().entries[0].clone();
        let file = dir.join("backups").join(&base.filename);
        let good = std::fs::read(&file).unwrap();
        let mut damaged = good.clone();
        damage(&mut damaged);
        std::fs::write(&file, damaged).unwrap();

        change_passkey(dir, &old, &new);

        assert_eq!(note_count(dir, &new).unwrap(), 1, "{case}");
        for errors in check_errors(dir, &new) {
            assert!(
                matches!(errors.as_slice(), [error] if error.contains(&base.filename)),
                "{case}: {errors:?}"
            );
        }

        std::fs::write(&file, good).unwrap();
        let assert_whole = |keys: &KeySet, state: &str| {
            let state = format!("{case}, {state}");
            assert_eq!(
                check_errors(dir, keys),
                [const { Vec::<String>::new() }; 2],
                "{state}"
            );
            restore_to_point(dir, &base.id, Some(keys), None)
                .unwrap_or_else(|error| panic!("{state}: {error:?}"));
        };
        assert_whole(&new, "put back");
        prepare_rekey(dir, &new, &third).unwrap();
        settle_rekey(dir, Some(&new)).unwrap();
        assert_whole(&new, "after a change that was undone");
        change_passkey(dir, &new, &third);
        assert_whole(&third, "after another change");
    }
}

#[test]
fn a_passkey_change_repairs_a_base_with_only_a_damaged_header_key() {
    let (dir, old) = directory_with_a_base();
    let dir = dir.path();
    let new = keys(dir, "new-passkey");
    let base = load_index(&dir.join("backups/index.json")).unwrap().entries[0].clone();
    let file = dir.join("backups").join(&base.filename);
    let mut bytes = std::fs::read(&file).unwrap();
    let key_end = bytes.len() - decode_base_blob(&bytes).unwrap().1.len() - 1;
    bytes[key_end] ^= 1;
    std::fs::write(&file, bytes).unwrap();
    assert_eq!(check_errors(dir, &old).map(|errors| errors.len()), [1, 1]);

    change_passkey(dir, &old, &new);

    assert_eq!(check_errors(dir, &new), [const { Vec::<String>::new() }; 2]);
    restore_to_point(dir, &base.id, Some(&new), None).unwrap();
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

const OLDER_STOPS: [OlderStop; 7] = [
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
    // The older build flushed the database but not the directory of the backups, so a power cut
    // may have lost the journal and not the index after it, or both and not the database.
    OlderStop {
        after: "index, without the journal",
        database: "data.db.old-passkey",
        opens_with: FIXTURE_OLD,
        journal: false,
        index_saved: true,
    },
    OlderStop {
        after: "database, without the journal and the index",
        database: "data.db.new-passkey",
        opens_with: FIXTURE_NEW,
        journal: false,
        index_saved: false,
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

fn note_count(dir: &Path, keys: &KeySet) -> rusqlite::Result<i64> {
    let conn = rusqlite::Connection::open(dir.join("data.db"))?;
    conn.execute_batch(&keys.db_key().key_pragma())?;
    conn.query_row("SELECT count(*) FROM notes", [], |row| row.get(0))
}

fn open_index_as(dir: &Path, keys: &KeySet) -> Result<BackupIndex, BackupError> {
    open_index(&dir.join("backups/index.json"), Some(keys))
}

/// Checks that the database of `dir` opens with `keys` and that all three points verify and
/// restore with them, and returns what a kill after each step of settling the change leaves.
fn assert_settles(dir: &Path, keys: &KeySet, state: &str) -> Vec<State> {
    assert_eq!(note_count(dir, keys), Ok(3), "{state}");

    let (settled, states) = states_during(dir, || settle_rekey(dir, Some(keys)));

    settled.unwrap_or_else(|error| panic!("{state}: {error:?}"));
    let backups = dir.join("backups");
    assert!(!backups.join(JOURNAL_FILENAME).exists(), "{state}");
    assert!(!backups.join(PRE_REKEY_SIDECAR).exists(), "{state}");
    let verified = verify_chain(dir, Some(keys), None, true).unwrap();
    assert_eq!(verified.errors, Vec::<String>::new(), "{state}");
    assert_points_restore(dir, keys, None, state);
    assert_not_locked_out(dir, keys, state);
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

/// The copy of the index is the only place with the keys under the old passkey here, and without a
/// database nothing but the backups tells a typo from the right passkey.
#[test]
fn a_mistyped_passkey_keeps_the_copy_of_the_index_while_the_database_is_lost() {
    for emptied in [false, true] {
        let dir = older_directory(&OLDER_STOPS[5]);
        let (dir, state) = (dir.path(), format!("emptied: {emptied}"));
        let database = dir.join("data.db");
        if emptied {
            std::fs::write(&database, "").unwrap();
        } else {
            std::fs::remove_file(&database).unwrap();
        }
        let copy = dir.join("backups").join(PRE_REKEY_SIDECAR);

        settle_rekey(dir, Some(&keys(dir, "typo"))).unwrap();

        assert!(copy.exists(), "{state}");
        let old = keys(dir, FIXTURE_OLD);
        settle_rekey(dir, Some(&old)).unwrap();
        assert!(!copy.exists(), "{state}");
        assert_points_restore(dir, &old, None, &state);
    }
}

/// Re-keys the database of `dir` the way the app does, after `prepare_rekey`.
fn rekey_database(dir: &Path, old: &KeySet, new: &KeySet) {
    let conn = rusqlite::Connection::open(dir.join("data.db")).unwrap();
    conn.execute_batch(&old.db_key().key_pragma()).unwrap();
    conn.execute_batch(&new.db_key().rekey_pragma()).unwrap();
}

/// Checks that `opening`, the keys of the passkey that opens the database of `dir`, can take a
/// backup, restore it and change the passkey, after which the next passkey can do so too.
fn assert_not_locked_out(dir: &Path, opening: &KeySet, state: &str) {
    // Continues the newest chain however small the database is, unless the chain is not usable.
    let continuing = BackupConfig {
        rebase_threshold_percent: u32::MAX,
        ..BackupConfig::default()
    };
    let back_up_and_restore = |keys: &KeySet| {
        create_snapshot(dir, Some(keys), &continuing)
            .unwrap_or_else(|error| panic!("{state}: no backup: {error:?}"));
        let index = load_index(&dir.join("backups/index.json")).unwrap();
        restore_to_point(dir, &index.entries.last().unwrap().id, Some(keys), None)
            .unwrap_or_else(|error| panic!("{state}: no restore: {error:?}"));
    };
    let next = keys(dir, "the next passkey");
    back_up_and_restore(opening);
    prepare_rekey(dir, opening, &next)
        .unwrap_or_else(|error| panic!("{state}: no passkey change: {error:?}"));
    rekey_database(dir, opening, &next);
    back_up_and_restore(&next);
}

fn rebuild_and_save(dir: &Path, keys: &KeySet) -> Result<(), BackupError> {
    let backups = dir.join("backups");
    let (index, warnings) = rebuild_index(&backups, Some(keys))?;
    assert_eq!(warnings, Vec::<String>::new());
    save_index(&backups.join("index.json"), &index)
}

/// Restores the three points of the fixture in turn, with `archived` for a chain `keys` does not
/// open.
fn assert_points_restore(dir: &Path, keys: &KeySet, archived: Option<&KeySet>, state: &str) {
    let index = load_index(&dir.join("backups/index.json")).unwrap();
    assert_eq!(index.entries.len(), 3, "{state}");
    for (entry, rows) in index.entries.iter().zip(1..) {
        restore_to_point(dir, &entry.id, Some(keys), archived)
            .unwrap_or_else(|error| panic!("{state}: {error:?}"));
        assert_eq!(note_count(dir, keys), Ok(rows), "{state}");
    }
}

#[test]
fn a_copy_of_the_index_that_a_power_cut_shortened_locks_nobody_out() {
    // Whether the older build had saved its new index, after which only the new passkey opens the
    // chains, though the database is still under the old one.
    for (stop, only_new_opens) in [(&OLDER_STOPS[1], false), (&OLDER_STOPS[2], true)] {
        for (length, rebuild) in [(0, false), (900, false), (0, true), (900, true)] {
            let state = format!("{}, copy of {length} bytes, rebuild {rebuild}", stop.after);
            let dir = older_directory(stop);
            let old = keys(dir.path(), FIXTURE_OLD);
            let new = keys(dir.path(), FIXTURE_NEW);
            let backups = dir.path().join("backups");
            let copy = backups.join(PRE_REKEY_SIDECAR);
            let whole = std::fs::read(&copy).unwrap();
            std::fs::write(&copy, &whole[..length]).unwrap();

            if rebuild {
                rebuild_and_save(dir.path(), &old).unwrap();
            } else {
                open_index_as(dir.path(), &old).unwrap_or_else(|e| panic!("{state}: {e:?}"));
            }

            assert!(!copy.exists(), "{state}");
            assert!(!backups.join(JOURNAL_FILENAME).exists(), "{state}");
            let archived = only_new_opens.then_some(&new);
            assert_points_restore(dir.path(), &old, archived, &state);
            if only_new_opens {
                // The same data is in a point, but in none that this passkey opens.
                let taken =
                    create_snapshot_if_changed(dir.path(), Some(&old), &BackupConfig::default());
                assert_eq!(
                    taken.unwrap(),
                    Snapshot::Taken {
                        base_unreadable: false
                    },
                    "{state}"
                );
            }
            assert_not_locked_out(dir.path(), &old, &state);
        }
    }
}

#[test]
fn new_headers_without_a_journal_lock_nobody_out() {
    // Without the old index is also what the older build's Rebuild index left: the chains are
    // under a key it could not name, and the new passkey opens them.
    for lost_index in [false, true] {
        let state = format!("index lost: {lost_index}");
        let dir = older_directory(&OLDER_STOPS[0]);
        let backups = dir.path().join("backups");
        std::fs::remove_file(backups.join(PRE_REKEY_SIDECAR)).unwrap();
        if lost_index {
            std::fs::remove_file(backups.join("index.json")).unwrap();
        }
        let old = keys(dir.path(), FIXTURE_OLD);
        let new = keys(dir.path(), FIXTURE_NEW);

        let (rebuilt, states) = states_during(dir.path(), || rebuild_and_save(dir.path(), &old));

        rebuilt.unwrap();
        let archived = lost_index.then_some(&new);
        for killed in states {
            let state = format!("{state}, killed after {}", killed.change);
            assert_points_restore(killed.dir.path(), &old, archived, &state);
            assert_not_locked_out(killed.dir.path(), &old, &state);
        }
        // The rebuild has put every key that the old passkey opens in the headers too.
        std::fs::remove_file(backups.join("index.json")).unwrap();
        rebuild_and_save(dir.path(), &old).unwrap();
        assert_points_restore(dir.path(), &old, archived, &state);
        assert_not_locked_out(dir.path(), &old, &state);
    }
}

/// Every file of `dir/backups` with its bytes.
fn backup_files(dir: &Path) -> BTreeMap<OsString, Vec<u8>> {
    std::fs::read_dir(dir.join("backups"))
        .unwrap()
        .map(|entry| entry.unwrap())
        .map(|entry| (entry.file_name(), std::fs::read(entry.path()).unwrap()))
        .collect()
}

#[test]
fn a_pending_change_is_settled_only_with_the_passkey_that_opens_the_database() {
    for rekeyed in [false, true] {
        let state = format!("database changed: {rekeyed}");
        let dir = older_directory(&OLDER_STOPS[0]);
        let old = keys(dir.path(), FIXTURE_OLD);
        let new = keys(dir.path(), FIXTURE_NEW);
        let before = backup_files(dir.path());
        open_index_as(dir.path(), &new).unwrap();
        assert_eq!(backup_files(dir.path()), before, "only a copy of the index");
        assert_points_restore(dir.path(), &old, None, &state);
        prepare_rekey(dir.path(), &old, &new).unwrap();
        if rekeyed {
            rekey_database(dir.path(), &old, &new);
        }
        let (opening, other) = if rekeyed { (&new, &old) } else { (&old, &new) };
        let before = backup_files(dir.path());

        let opened = open_index_as(dir.path(), other).map(drop);
        let rebuilt = rebuild_and_save(dir.path(), other);

        assert!(opened.is_err(), "{state}");
        assert!(rebuilt.is_err(), "{state}");
        assert_eq!(backup_files(dir.path()), before, "{state}");
        open_index_as(dir.path(), opening).unwrap();
        assert_points_restore(dir.path(), opening, None, &state);
        assert_not_locked_out(dir.path(), opening, &state);
    }
}

#[test]
fn a_damaged_database_settles_a_pending_change_only_while_it_shows_its_passkey() {
    let pending = || {
        let dir = older_directory(&OLDER_STOPS[0]);
        let old = keys(dir.path(), FIXTURE_OLD);
        let new = keys(dir.path(), FIXTURE_NEW);
        open_index_as(dir.path(), &old).unwrap();
        prepare_rekey(dir.path(), &old, &new).unwrap();
        (dir, old, new)
    };
    const PAGE: usize = 4096;

    let (dir, old, new) = pending();
    let database = dir.path().join("data.db");
    let mut bytes = std::fs::read(&database).unwrap();
    bytes[PAGE..].fill(0);
    std::fs::write(&database, bytes).unwrap();
    assert!(open_index_as(dir.path(), &new).is_err());
    assert_points_restore(dir.path(), &old, None, "second page damaged");
    assert_not_locked_out(dir.path(), &old, "second page damaged");

    let (dir, old, new) = pending();
    let database = std::fs::File::options()
        .write(true)
        .open(dir.path().join("data.db"))
        .unwrap();
    database.set_len(PAGE as u64).unwrap();
    let refusal = open_index_as(dir.path(), &new).unwrap_err();
    assert!(
        matches!(refusal, BackupError::RekeyWrongPasskey { .. }),
        "{refusal:?}"
    );
    assert_points_restore(dir.path(), &old, None, "cut short");
    assert_not_locked_out(dir.path(), &old, "cut short");

    // An empty file shows no passkey, as no file does.
    for passkey in [FIXTURE_OLD, FIXTURE_NEW] {
        let (dir, ..) = pending();
        std::fs::write(dir.path().join("data.db"), "").unwrap();
        let given = keys(dir.path(), passkey);
        assert_points_restore(dir.path(), &given, None, passkey);
        assert_not_locked_out(dir.path(), &given, passkey);
    }

    // Nothing left to tell the passkey by: the person has to say so by moving the file away.
    for passkey in [FIXTURE_OLD, FIXTURE_NEW] {
        let (dir, old, new) = pending();
        let database = dir.path().join("data.db");
        std::fs::write(&database, [1; 2 * PAGE]).unwrap();
        let before = backup_files(dir.path());
        for keys in [&old, &new] {
            let refusal = open_index_as(dir.path(), keys).unwrap_err();
            assert!(
                matches!(refusal, BackupError::RekeyWrongPasskey { .. }),
                "{refusal:?}"
            );
        }
        assert_eq!(backup_files(dir.path()), before);
        std::fs::remove_file(database).unwrap();

        let given = keys(dir.path(), passkey);
        assert_points_restore(dir.path(), &given, None, passkey);
        assert_not_locked_out(dir.path(), &given, passkey);
    }
}

/// The fixture with another key in the index for the newest chain than the header of its base has,
/// and the passkey's keys.
fn directory_with_a_wrong_key_in_the_index() -> (tempfile::TempDir, KeySet) {
    let dir = older_directory(&OLDER_STOPS[0]);
    let old = keys(dir.path(), FIXTURE_OLD);
    let mut index = open_index_as(dir.path(), &old).unwrap();
    let newest = index.entries.last_mut().unwrap();
    newest.wrapped_dek = Some(wrap_dek(&[1; 32], old.backup_key()).unwrap());
    save_index(&dir.path().join("backups/index.json"), &index).unwrap();
    (dir, old)
}

#[test]
fn a_wrong_key_in_the_index_for_the_newest_chain_stops_no_backup() {
    let (dir, old) = directory_with_a_wrong_key_in_the_index();
    let continuing = BackupConfig {
        rebase_threshold_percent: u32::MAX,
        ..BackupConfig::default()
    };

    let taken = create_snapshot(dir.path(), Some(&old), &continuing).unwrap();

    assert_eq!(
        taken,
        Snapshot::Taken {
            base_unreadable: false
        }
    );
    let index = load_index(&dir.path().join("backups/index.json")).unwrap();
    let newest = index.entries.last().unwrap();
    assert_eq!(newest.entry_type, BackupType::Diff);
    restore_to_point(dir.path(), &newest.id, Some(&old), None).unwrap();
}

#[test]
fn a_rebuild_mends_a_wrong_key_in_the_index_for_the_newest_chain() {
    let (dir, old) = directory_with_a_wrong_key_in_the_index();

    rebuild_and_save(dir.path(), &old).unwrap();

    assert_points_restore(dir.path(), &old, None, "rebuilt");
    assert_not_locked_out(dir.path(), &old, "rebuilt");
}
