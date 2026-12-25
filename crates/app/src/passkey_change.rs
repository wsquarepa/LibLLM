//! Changing the passkey of an encrypted data directory: re-keys the database, re-wraps the backup
//! chain and deletes the remembered device, in an order that keeps the directory openable.
//!
//! The directory's salt is not replaced (3.x kept it too): keys are derived from the new
//! passkey and the existing salt, so `.salt` is never written here. Because the salt stays, a
//! remembered entry (bound to the salt's hash) is not recognised as stale by itself, which is why
//! [`change_passkey`] deletes it.
//!
//! Steps, and what a kill or a power cut after each one leaves:
//!
//! 1. Derive the new key set. Nothing is written; the old passkey opens everything.
//! 2. Take a backup point with the old key set, as `backup` asks (ADR-0024). If it fails the
//!    change stops there and the error is returned; nothing else was written.
//! 3. Write a journal naming both backup keys, then re-wrap each chain's key under the new one in
//!    its base file's header (the backup crate's [`prepare_rekey`]). The index keeps every key
//!    as it was. The old passkey opens the database, and the next backup operation puts the old
//!    wraps back from the index.
//! 4. Re-key the database (`PRAGMA rekey`, one SQLCipher write transaction). It either commits
//!    or leaves the old key in place, so the old passkey opens the directory until it commits,
//!    and only the new one from then on. If it fails the headers are put back and the error is
//!    returned. SQLCipher does not report every failure itself; `Database::rekey` confirms the
//!    new key and, when it cannot, reopens the lent connection with the old one.
//! 5. Take the new wraps from the headers into the index and remove the journal (the backup
//!    crate's [`settle_rekey`]). Until that is done, the next backup operation does it.
//! 6. Delete the remembered device. A kill before this leaves an entry holding the old keys,
//!    which no longer open the database; the next launch reports it as stale and asks for the
//!    passkey.
//!
//! Failures after step 4 are returned as [`CleanupFailure`]s beside the new keys, because the
//! passkey has changed by then and the caller needs the new key set to keep working.
//!
//! "The next backup operation" is any that opens the backup index for writing: the desktop app's
//! (right after unlock, on close, hourly, Back up now, or before the next passkey change) as well
//! as the command line's. It settles the change whichever of the steps it was stopped at, and a
//! kill while it does leaves it to the next one.
//!
//! The caller must hold the writer lock, must have no other connection to the database open
//! (a connection opened with the old key stops working at step 4, and one that is writing makes
//! step 4 fail), and must clear
//! `[unlock] remember_device` itself with [`crate::remembered_device::set_enabled`].

use std::path::Path;

use adamantine_backup::BackupError;
use adamantine_backup::kill_point;
use adamantine_backup::rekey::{prepare_rekey, settle_rekey};
use adamantine_backup::snapshot::{Snapshot, create_snapshot};
use adamantine_core::config::BackupConfig;
use adamantine_core::crypto::{CryptoError, KeySet};
use adamantine_core::text::error_chain;
use adamantine_storage::DbError;
use adamantine_storage::db::Database;
use thiserror::Error;
use zeroize::Zeroizing;

use crate::data_dir::{self, DataDirError, DataDirState};
use crate::remembered_device::{self, CredentialStore, RememberedDeviceError};
use adamantine_core::crypto::derive_key_set;

#[derive(Debug, Error)]
pub enum PasskeyChangeError {
    #[error("The data directory is not encrypted, so it has no passkey to change")]
    NotEncrypted,
    #[error("The current passkey is wrong")]
    WrongCurrentPasskey,
    #[error("The new passkey is empty")]
    EmptyNewPasskey,
    #[error("The new passkey is the same as the current one")]
    UnchangedPasskey,
    #[error(transparent)]
    Directory(#[from] DataDirError),
    #[error("Failed to derive the encryption keys")]
    KeyDerivation(#[source] CryptoError),
    #[error("The backup taken before changing the passkey failed, so nothing was changed")]
    Backup(#[source] Box<BackupError>),
    #[error("The backups could not be re-wrapped, so nothing was changed")]
    BackupRewrap(#[source] Box<BackupError>),
    #[error("The database could not be re-keyed, so the old passkey still applies")]
    DatabaseRekey {
        #[source]
        source: DbError,
    },
}

/// Something that could not be tidied up after the passkey had already changed.
#[derive(Debug, Error)]
pub enum CleanupFailure {
    #[error(
        "The backups could not be fully moved to the new passkey yet; the next backup will \
         finish it"
    )]
    BackupsUnsettled(#[source] BackupError),
    #[error("The remembered device could not be forgotten")]
    RememberedDevice(#[source] RememberedDeviceError),
}

/// A passkey that has been changed.
pub struct PasskeyChange {
    /// The key set derived from the new passkey; the open session must use it from now on.
    pub keys: KeySet,
    /// The backup taken before the change.
    pub backup: Snapshot,
    pub cleanup_failures: Vec<CleanupFailure>,
}

/// Checks that `typed` is the passkey the open directory was unlocked with, by deriving its keys
/// from the directory's salt and comparing them with `current`. Slow (Argon2): call it off the
/// UI thread.
///
/// Errors with [`PasskeyChangeError::NotEncrypted`] for a directory without a passkey and
/// [`PasskeyChangeError::WrongCurrentPasskey`] when the keys differ.
pub fn verify_current_passkey(
    path: &Path,
    current: &KeySet,
    typed: Zeroizing<String>,
) -> Result<(), PasskeyChangeError> {
    let derived = derive_for_directory(path, typed)?;
    if derived.to_bytes() == current.to_bytes() {
        Ok(())
    } else {
        Err(PasskeyChangeError::WrongCurrentPasskey)
    }
}

fn derive_for_directory(
    path: &Path,
    passkey: Zeroizing<String>,
) -> Result<KeySet, PasskeyChangeError> {
    if data_dir::classify(path)? != DataDirState::Encrypted {
        return Err(PasskeyChangeError::NotEncrypted);
    }
    let salt = data_dir::read_salt(path)?;
    derive_key_set(passkey, &salt).map_err(PasskeyChangeError::KeyDerivation)
}

/// Changes the passkey of the encrypted directory `path`, whose open database is `db` and whose
/// keys are `current`, to `new_passkey`, in the order described in the module documentation.
/// The backup point taken first, whatever `backup.enabled` says, thins the points as the
/// retention settings of `backup` ask. `store` is where the remembered device lives, when the app
/// has one. Slow (Argon2, and a read of the whole database): call it off the UI thread.
///
/// Errors with [`PasskeyChangeError::NotEncrypted`], [`PasskeyChangeError::EmptyNewPasskey`],
/// [`PasskeyChangeError::UnchangedPasskey`], [`PasskeyChangeError::Backup`],
/// [`PasskeyChangeError::BackupRewrap`] and
/// [`PasskeyChangeError::DatabaseRekey`]; in each case the old passkey still opens the
/// directory.
pub fn change_passkey(
    path: &Path,
    db: &mut Database,
    current: &KeySet,
    new_passkey: Zeroizing<String>,
    backup: &BackupConfig,
    store: Option<&dyn CredentialStore>,
) -> Result<PasskeyChange, PasskeyChangeError> {
    if new_passkey.is_empty() {
        return Err(PasskeyChangeError::EmptyNewPasskey);
    }
    let new_keys = derive_for_directory(path, new_passkey)?;
    if new_keys.to_bytes() == current.to_bytes() {
        return Err(PasskeyChangeError::UnchangedPasskey);
    }

    let backup = create_snapshot(path, Some(current), backup)
        .map_err(|source| PasskeyChangeError::Backup(Box::new(source)))?;
    if let Err(source) = prepare_rekey(path, current, &new_keys) {
        undo_rewrap(path, current);
        return Err(PasskeyChangeError::BackupRewrap(Box::new(source)));
    }
    if let Err(source) = db.rekey(current.db_key(), new_keys.db_key()) {
        undo_rewrap(path, current);
        return Err(PasskeyChangeError::DatabaseRekey { source });
    }
    kill_point::reached("database");

    let mut cleanup_failures = Vec::new();
    if let Err(error) = settle_rekey(path, Some(&new_keys)) {
        cleanup_failures.push(CleanupFailure::BackupsUnsettled(error));
    }
    if let Some(store) = store
        && let Err(error) = remembered_device::forget(store, path)
    {
        cleanup_failures.push(CleanupFailure::RememberedDevice(error));
    }
    Ok(PasskeyChange {
        keys: new_keys,
        backup,
        cleanup_failures,
    })
}

/// Puts the backup chains back under `current`, unless the database does not open with it. A
/// failure is logged, not raised: the caller is already reporting why the change failed, and the
/// next backup operation finishes this from the journal, with whichever passkey opens the
/// database.
fn undo_rewrap(path: &Path, current: &KeySet) {
    if let Err(error) = settle_rekey(path, Some(current)) {
        tracing::error!(error = %error_chain(&error), path = %path.display(), "passkey_change.rollback");
    }
}

#[cfg(test)]
mod tests {
    use std::fs::File;
    use std::path::Path;

    use adamantine_backup::index::KeyStatus;
    use adamantine_backup::kill_point::recording::{State, states_during};
    use adamantine_backup::rekey::journal_path;
    use adamantine_backup::snapshot::create_snapshot;
    use adamantine_backup::verify::verify_chain;
    use adamantine_core::config::BackupConfig;
    use adamantine_core::crypto::KeySet;
    use adamantine_core::text::error_chain;

    use super::{CleanupFailure, PasskeyChangeError, change_passkey, verify_current_passkey};
    use crate::backup_points::list_backup_points;
    use crate::backup_restore::{NewerDataLoss, restore_backup};
    use crate::data_dir::{self, UnlockError, set_up_passkey, set_up_plaintext};
    use crate::remembered_device::{self, CredentialStore, Gate, InMemoryCredentialStore};
    use adamantine_storage::db::Database;

    const OLD: &str = "correct horse battery staple";
    const NEW: &str = "a different passkey entirely";
    const BACKUP: BackupConfig = BackupConfig {
        enabled: true,
        keep_all_days: 7,
        keep_daily_days: 30,
        keep_weekly_days: 90,
        rebase_threshold_percent: 50,
        rebase_hard_ceiling: 10,
    };

    fn passkey(text: &str) -> zeroize::Zeroizing<String> {
        zeroize::Zeroizing::new(text.to_owned())
    }

    fn encrypted_dir() -> (tempfile::TempDir, Database, super::KeySet) {
        let dir = tempfile::tempdir().unwrap();
        let (opened, keys) = set_up_passkey(dir.path(), passkey(OLD)).unwrap();
        (dir, opened.database, keys)
    }

    #[test]
    fn the_new_passkey_unlocks_the_directory_and_the_old_one_does_not() {
        let (dir, mut db, keys) = encrypted_dir();

        let changed =
            change_passkey(dir.path(), &mut db, &keys, passkey(NEW), &BACKUP, None).unwrap();
        drop(db);

        assert!(changed.cleanup_failures.is_empty());
        assert!(data_dir::unlock(dir.path(), passkey(NEW)).is_ok());
        assert!(matches!(
            data_dir::unlock(dir.path(), passkey(OLD)),
            Err(UnlockError::WrongPasskey)
        ));
        assert!(data_dir::unlock_with_keys(dir.path(), changed.keys).is_ok());
    }

    #[test]
    fn existing_backups_open_with_the_new_keys_and_no_longer_with_the_old() {
        let (dir, mut db, keys) = encrypted_dir();
        create_snapshot(dir.path(), Some(&keys), &BackupConfig::default()).unwrap();

        let changed =
            change_passkey(dir.path(), &mut db, &keys, passkey(NEW), &BACKUP, None).unwrap();

        let with_new = verify_chain(dir.path(), Some(&changed.keys), None, true).unwrap();
        // The earlier point and the one taken before the change.
        assert_eq!(with_new.checked_count, 2);
        assert!(with_new.errors.is_empty(), "{:?}", with_new.errors);
        let with_old = verify_chain(dir.path(), Some(&keys), None, true).unwrap();
        assert!(!with_old.errors.is_empty());
    }

    #[test]
    fn the_remembered_entry_is_deleted() {
        let (dir, mut db, keys) = encrypted_dir();
        let store = InMemoryCredentialStore::new();
        remembered_device::remember_directory(&store, dir.path(), &keys, Gate::Ungated).unwrap();
        let account = remembered_device::account(dir.path()).unwrap();
        assert!(store.get(&account).unwrap().is_some());

        let changed = change_passkey(
            dir.path(),
            &mut db,
            &keys,
            passkey(NEW),
            &BACKUP,
            Some(&store),
        )
        .unwrap();

        assert!(changed.cleanup_failures.is_empty());
        assert!(store.get(&account).unwrap().is_none());
    }

    #[test]
    fn an_unreachable_credential_store_is_reported_beside_the_new_keys() {
        let (dir, mut db, keys) = encrypted_dir();
        let store = InMemoryCredentialStore::unavailable("locked");

        let changed = change_passkey(
            dir.path(),
            &mut db,
            &keys,
            passkey(NEW),
            &BACKUP,
            Some(&store),
        )
        .unwrap();

        assert!(matches!(
            changed.cleanup_failures.as_slice(),
            [CleanupFailure::RememberedDevice(_)]
        ));
        drop(db);
        assert!(data_dir::unlock_with_keys(dir.path(), changed.keys).is_ok());
    }

    #[test]
    fn an_empty_or_unchanged_new_passkey_is_refused_and_the_old_one_still_works() {
        let (dir, mut db, keys) = encrypted_dir();

        assert!(matches!(
            change_passkey(dir.path(), &mut db, &keys, passkey(""), &BACKUP, None),
            Err(PasskeyChangeError::EmptyNewPasskey)
        ));
        assert!(matches!(
            change_passkey(dir.path(), &mut db, &keys, passkey(OLD), &BACKUP, None),
            Err(PasskeyChangeError::UnchangedPasskey)
        ));
        drop(db);
        assert!(data_dir::unlock(dir.path(), passkey(OLD)).is_ok());
    }

    #[test]
    fn a_failed_rekey_leaves_the_old_passkey_opening_the_database_and_the_backups() {
        let (dir, mut db, keys) = encrypted_dir();
        create_snapshot(dir.path(), Some(&keys), &BackupConfig::default()).unwrap();
        db.execute_batch("PRAGMA busy_timeout = 0").unwrap();
        let writer =
            Database::open_current(&dir.path().join("data.db"), Some(keys.db_key())).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();

        let error = change_passkey(dir.path(), &mut db, &keys, passkey(NEW), &BACKUP, None)
            .err()
            .expect("a database another connection is writing cannot be re-keyed");

        assert!(
            matches!(error, PasskeyChangeError::DatabaseRekey { .. }),
            "{error}"
        );
        drop(writer);
        // The lent connection is still usable, and what it writes is under the old key.
        db.execute_batch("CREATE TABLE written_after(x)").unwrap();
        drop(db);
        assert!(data_dir::unlock(dir.path(), passkey(OLD)).is_ok());
        assert!(matches!(
            data_dir::unlock(dir.path(), passkey(NEW)),
            Err(UnlockError::WrongPasskey)
        ));
        let backups = verify_chain(dir.path(), Some(&keys), None, true).unwrap();
        // The earlier point and the one taken before the change.
        assert_eq!(backups.checked_count, 2);
        assert!(backups.errors.is_empty(), "{:?}", backups.errors);
    }

    /// What a kill leaves, after the change it is named for, of a passkey change over two chains
    /// with a diff each, the last of which is the point taken before the change.
    struct Stop {
        after: &'static str,
        opens_with: &'static str,
        points: usize,
        /// The changes the next backup operation makes on disk to settle it.
        recovery: &'static [&'static str],
    }

    const STOPS: [Stop; 8] = {
        const fn stop(
            after: &'static str,
            opens_with: &'static str,
            points: usize,
            recovery: &'static [&'static str],
        ) -> Stop {
            Stop {
                after,
                opens_with,
                points,
                recovery,
            }
        }
        const HEADER: &str = "base header";
        const DONE: &str = "journal removed";
        [
            stop("backup point file", OLD, 3, &[]),
            stop("backup point index", OLD, 4, &[]),
            stop("journal", OLD, 4, &[DONE]),
            stop(HEADER, OLD, 4, &[HEADER, DONE]),
            stop(HEADER, OLD, 4, &[HEADER, HEADER, DONE]),
            stop("database", NEW, 4, &["index", DONE]),
            stop("index", NEW, 4, &[DONE]),
            stop(DONE, NEW, 4, &[]),
        ]
    };

    /// Checks that only the passkey `stop` names opens `dir`, and that every backup point is
    /// listed, verifies and restores with it. Returns the changes made on disk to get there,
    /// with what a kill after each of them would leave.
    fn assert_recovers(dir: &Path, stop: &Stop, state: &str) -> Vec<State> {
        // A kill in the middle of an atomic write leaves its temporary file.
        let torn_write = dir.join("backups/.index.json.00000000.tmp");
        std::fs::write(torn_write, "{ \"version\": 3, \"ent").unwrap();
        let other = if stop.opens_with == OLD { NEW } else { OLD };
        assert!(
            matches!(
                data_dir::unlock(dir, passkey(other)),
                Err(UnlockError::WrongPasskey)
            ),
            "{state}: the other passkey opens the database"
        );
        let (_, keys) = data_dir::unlock(dir, passkey(stop.opens_with))
            .unwrap_or_else(|error| panic!("{state}: {error:?}"));

        let (points, recovery) =
            states_during(dir, || list_backup_points(dir, Some(&keys)).unwrap());

        assert_eq!(points.len(), stop.points, "{state}");
        assert!(
            points
                .iter()
                .all(|point| point.key_status == KeyStatus::Current),
            "{state}: {points:?}"
        );
        assert!(!journal_path(&dir.join("backups")).exists(), "{state}");
        // The hash of each file, and the content each chain replays to.
        let verified = verify_chain(dir, Some(&keys), None, true).unwrap();
        assert_eq!(verified.errors, Vec::<String>::new(), "{state}");
        for point in &points {
            restore_backup(dir, &point.id, Some(&keys), None, NewerDataLoss::Accept)
                .unwrap_or_else(|error| panic!("{state}: {error:?}"));
            assert!(
                data_dir::unlock_with_keys(dir, keys.clone()).is_ok(),
                "{state}: {point:?}"
            );
        }
        assert_not_locked_out(dir, &keys, state);
        recovery
    }

    /// Checks that the passkey of `keys` can take a backup, restore it and change the passkey.
    fn assert_not_locked_out(dir: &Path, keys: &KeySet, state: &str) {
        let back_up_and_restore = |keys: &KeySet| {
            create_snapshot(dir, Some(keys), &BACKUP)
                .unwrap_or_else(|error| panic!("{state}: no backup: {error:?}"));
            let newest = &list_backup_points(dir, Some(keys)).unwrap()[0];
            restore_backup(dir, &newest.id, Some(keys), None, NewerDataLoss::Accept)
                .unwrap_or_else(|error| panic!("{state}: no restore: {error:?}"));
        };
        back_up_and_restore(keys);
        let mut db = Database::open(&dir.join("data.db"), Some(keys.db_key())).unwrap();
        let next = change_passkey(dir, &mut db, keys, passkey("the next one"), &BACKUP, None)
            .unwrap_or_else(|error| panic!("{state}: no passkey change: {error:?}"));
        assert!(next.cleanup_failures.is_empty(), "{state}");
        drop(db);
        back_up_and_restore(&next.keys);
    }

    fn changes(states: &[State]) -> Vec<&'static str> {
        states.iter().map(|state| state.change).collect()
    }

    #[test]
    fn a_kill_after_any_step_leaves_one_passkey_that_opens_the_database_and_every_backup() {
        let (dir, mut db, old) = encrypted_dir();
        let config = BackupConfig {
            rebase_hard_ceiling: 1,
            ..BACKUP
        };
        for table in ["one", "two", "three"] {
            db.execute_batch(&format!("CREATE TABLE {table}(x)"))
                .unwrap();
            create_snapshot(dir.path(), Some(&old), &config).unwrap();
        }

        let (changed, states) = states_during(dir.path(), || {
            change_passkey(dir.path(), &mut db, &old, passkey(NEW), &config, None)
        });

        assert!(changed.unwrap().cleanup_failures.is_empty());
        assert_eq!(changes(&states), STOPS.map(|stop| stop.after));
        for (stop, state) in STOPS.iter().zip(&states) {
            let recovery = assert_recovers(state.dir.path(), stop, stop.after);
            assert_eq!(changes(&recovery), stop.recovery, "after {}", stop.after);
            for again in recovery {
                let state = format!("{}, then recovery up to {}", stop.after, again.change);
                assert_recovers(again.dir.path(), stop, &state);
            }
        }
    }

    #[test]
    fn a_kill_in_the_middle_of_the_database_rekey_leaves_the_old_passkey() {
        let (dir, mut db, old) = encrypted_dir();
        let (_, states) = states_during(dir.path(), || {
            change_passkey(dir.path(), &mut db, &old, passkey(NEW), &BACKUP, None).unwrap()
        });
        let rekeyed = states
            .iter()
            .find(|state| state.change == "database")
            .unwrap();
        // The rekey is one transaction, which counts only once its last frame is whole.
        let wal = File::options()
            .write(true)
            .open(rekeyed.dir.path().join("data.db-wal"))
            .unwrap();
        wal.set_len(wal.metadata().unwrap().len() - 1).unwrap();
        drop(wal);

        let stop = Stop {
            after: "database",
            opens_with: OLD,
            points: 1,
            recovery: &["base header", "journal removed"],
        };
        let recovery = assert_recovers(rekeyed.dir.path(), &stop, "torn rekey");
        assert_eq!(changes(&recovery), stop.recovery);
    }

    #[test]
    fn a_backup_point_of_the_old_database_is_taken_before_the_change() {
        let (dir, mut db, keys) = encrypted_dir();

        let changed =
            change_passkey(dir.path(), &mut db, &keys, passkey(NEW), &BACKUP, None).unwrap();

        let backups = verify_chain(dir.path(), Some(&changed.keys), None, true).unwrap();
        assert_eq!(backups.checked_count, 1);
        assert!(backups.errors.is_empty(), "{:?}", backups.errors);
    }

    #[test]
    fn a_failed_backup_aborts_the_change_and_the_old_passkey_still_applies() {
        let (dir, mut db, keys) = encrypted_dir();
        // A file where the backups directory belongs cannot hold backup points.
        std::fs::write(dir.path().join("backups"), "").unwrap();

        let error = change_passkey(dir.path(), &mut db, &keys, passkey(NEW), &BACKUP, None)
            .err()
            .expect("the change is aborted");

        assert!(matches!(error, PasskeyChangeError::Backup(_)), "{error}");
        assert!(
            error_chain(&error).starts_with(
                "The backup taken before changing the passkey failed, so nothing was changed: "
            ),
            "{error}"
        );
        drop(db);
        assert!(data_dir::unlock(dir.path(), passkey(OLD)).is_ok());
    }

    #[test]
    fn messages_shown_to_the_user_start_with_a_capital_like_the_form_messages() {
        for message in [
            PasskeyChangeError::NotEncrypted.to_string(),
            PasskeyChangeError::WrongCurrentPasskey.to_string(),
            PasskeyChangeError::EmptyNewPasskey.to_string(),
            PasskeyChangeError::UnchangedPasskey.to_string(),
        ] {
            assert!(message.starts_with(char::is_uppercase), "{message}");
        }
    }

    #[test]
    fn a_plaintext_directory_has_no_passkey_to_change() {
        let dir = tempfile::tempdir().unwrap();
        let mut db = set_up_plaintext(dir.path()).unwrap().database;
        let (_other, _db, keys) = encrypted_dir();

        let error = change_passkey(dir.path(), &mut db, &keys, passkey(NEW), &BACKUP, None)
            .err()
            .expect("a plaintext directory refuses");

        assert!(matches!(error, PasskeyChangeError::NotEncrypted), "{error}");
    }

    #[test]
    fn the_typed_current_passkey_is_checked_against_the_open_keys() {
        let (dir, _db, keys) = encrypted_dir();

        assert!(verify_current_passkey(dir.path(), &keys, passkey(OLD)).is_ok());
        assert!(matches!(
            verify_current_passkey(dir.path(), &keys, passkey(NEW)),
            Err(PasskeyChangeError::WrongCurrentPasskey)
        ));
    }
}
