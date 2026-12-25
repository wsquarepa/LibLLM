//! Validation of an explicitly chosen data directory (`--data`), shared by the CLI and the
//! desktop app so both refuse the same foreign directories.
//!
//! The marker rules depend on `no_encrypt`. Encrypted mode (`false`) needs both `.salt` and
//! `data.db`, so a lone marker cannot bless a random directory. Plaintext mode (`true`) takes
//! `data.db` alone. Populated legacy file-storage directories always qualify, so the migration
//! path stays reachable, and so do encrypted ones that lost their database and still have backups
//! ([`DatabaseLost`]), in either mode, so that opening them can name the way back. One whose
//! `.salt` is lost with the database ([`SaltLost`]) is refused in either mode. `.lock`, `.lock.pid`
//! and `.gui.sock` never make a directory non-empty.

use std::io;
use std::path::{Path, PathBuf};

use thiserror::Error;

use crate::data_dir::{DATABASE_FILE, DatabaseLost, SALT_FILE, SaltLost, data_flag};
use crate::writer_lock::{self, WriterLockError};

/// The desktop app's single-instance socket. It is a socket, not a regular file, and like the
/// lock files it exists only while the app runs.
pub const GUI_SOCKET: &str = ".gui.sock";

const LEGACY_DIRS: [&str; 5] = ["sessions", "characters", "worldinfo", "system", "personas"];

#[derive(Debug, Error)]
pub enum DataDirCheckError {
    #[error("--data path exists but is not a directory: {}", .path.display())]
    NotADirectory { path: PathBuf },
    #[error("failed to read --data directory: {}", .path.display())]
    Read {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("failed to create --data directory: {}", .path.display())]
    Create {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error(
        "the data directory has data.db but no .salt: {}\n\
         pass {} --no-encrypt to open it as plaintext, or restore the .salt file before proceeding",
        .path.display(), data_flag(.path)
    )]
    DatabaseWithoutSalt { path: PathBuf },
    #[error(
        "--data directory has .salt but no data.db and no backups: {}\n\
         put the data.db file back if you still have it, otherwise give an empty directory to start fresh",
        .path.display()
    )]
    SaltWithoutDatabase { path: PathBuf },
    #[error(
        "--data directory is not empty and does not appear to be an Adamantine Chat data directory: {}",
        .path.display()
    )]
    NotADataDirectory { path: PathBuf },
    #[error(transparent)]
    SaltLost(#[from] SaltLost),
    #[error(transparent)]
    Lock(#[from] WriterLockError),
}

fn legacy_dir_populated(data_dir: &Path, dir: &str) -> bool {
    let path = data_dir.join(dir);
    path.is_dir()
        && std::fs::read_dir(&path)
            .map(|mut entries| entries.next().is_some())
            .unwrap_or(false)
}

/// How many of the 3.x file-storage directories (`sessions`, `characters`, `worldinfo`,
/// `system`, `personas`) of `data_dir` hold files.
pub fn legacy_dir_count(data_dir: &Path) -> usize {
    LEGACY_DIRS
        .iter()
        .filter(|dir| legacy_dir_populated(data_dir, dir))
        .count()
}

/// Whether `data_dir` holds 3.x file-based storage that the migration utility must convert.
pub fn has_legacy_data(data_dir: &Path) -> bool {
    legacy_dir_count(data_dir) > 0
}

/// Whether a non-empty directory looks like an Adamantine Chat data directory under the marker
/// rules for `no_encrypt`.
pub fn is_adamantine_data_dir(path: &Path, no_encrypt: bool) -> bool {
    if has_legacy_data(path) {
        return true;
    }
    let has_db = path.join(DATABASE_FILE).exists();
    if no_encrypt {
        has_db
    } else {
        has_db && path.join(SALT_FILE).exists()
    }
}

/// Checks a candidate directory before its writer lock is taken, creating and writing nothing,
/// so a directory that [`validate_data_dir`] refuses never receives lock files.
///
/// The exception is a directory whose writer lock another process holds, which passes: its writer
/// may not have created the database yet, and a refused acquisition writes nothing, so acquiring
/// is left to report the holder. The caller runs the full check again once it holds the lock.
///
/// Errors as [`validate_data_dir`] does, and with [`DataDirCheckError::Lock`] when the lock of a
/// directory it would refuse cannot be probed.
pub fn validate_before_lock(data_path: &Path, no_encrypt: bool) -> Result<(), DataDirCheckError> {
    let Err(refusal) = inspect(data_path, no_encrypt) else {
        return Ok(());
    };
    if writer_lock::is_held(data_path)? {
        tracing::debug!(
            phase = "pre_lock",
            result = "deferred_to_holder",
            path = %data_path.display(),
            "validation.data_dir"
        );
        Ok(())
    } else {
        Err(refusal)
    }
}

/// Whether the directory already contains Adamantine Chat data.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DataDirContents {
    /// The directory is missing or has no data.
    Fresh,
    /// The directory already contains data.
    Existing,
}

/// Validates and prepares a `--data` directory, creating it when missing.
///
pub fn validate_data_dir(
    data_path: &Path,
    no_encrypt: bool,
) -> Result<DataDirContents, DataDirCheckError> {
    let contents = inspect(data_path, no_encrypt)?;
    if !data_path.exists() {
        std::fs::create_dir_all(data_path).map_err(|source| DataDirCheckError::Create {
            path: data_path.to_path_buf(),
            source,
        })?;
    }
    Ok(contents)
}

/// Refuses a directory whose keys are asked for when nothing in it is encrypted, or its `.salt` is
/// lost. Errors with [`DataDirCheckError::DatabaseWithoutSalt`].
pub fn require_salt(data_path: &Path) -> Result<(), DataDirCheckError> {
    if data_path.join(DATABASE_FILE).exists() && !data_path.join(SALT_FILE).exists() {
        tracing::warn!(result = "error", reason = "db_without_salt", path = %data_path.display(), "validation.data_dir");
        return Err(DataDirCheckError::DatabaseWithoutSalt {
            path: data_path.to_path_buf(),
        });
    }
    Ok(())
}

fn inspect(data_path: &Path, no_encrypt: bool) -> Result<DataDirContents, DataDirCheckError> {
    let path_str = data_path.display().to_string();
    adamantine_core::timed_result!(tracing::Level::INFO, "validation.data_dir", path = path_str.as_str(), no_encrypt = no_encrypt ; {
        if !data_path.exists() {
            tracing::info!(phase = "summary", result = "ok", existed = false, created = false, "validation.data_dir");
            return Ok(DataDirContents::Fresh);
        }
        if !data_path.is_dir() {
            tracing::warn!(phase = "summary", result = "error", reason = "not_a_dir", path = %data_path.display(), "validation.data_dir");
            return Err(DataDirCheckError::NotADirectory { path: data_path.to_path_buf() });
        }
        let read_error = |source| DataDirCheckError::Read { path: data_path.to_path_buf(), source };
        if let Some(lost) = SaltLost::find(data_path).map_err(read_error)? {
            tracing::warn!(phase = "summary", result = "error", reason = "salt_lost", path = %data_path.display(), "validation.data_dir");
            return Err(lost.into());
        }
        let is_empty = std::fs::read_dir(data_path)
            .and_then(|mut entries| {
                entries.try_fold(true, |is_empty, entry| {
                    let entry = entry?;
                    let name = entry.file_name();
                    let name = name.to_str();
                    Ok(is_empty
                        && (name == Some(GUI_SOCKET)
                            || matches!(name, Some(".lock" | ".lock.pid")) && entry.file_type()?.is_file()))
                })
            })
            .map_err(read_error)?;
        let is_adamantine = is_adamantine_data_dir(data_path, no_encrypt)
            || DatabaseLost::find(data_path)
                .map_err(read_error)?
                .is_some();
        if !is_empty && !is_adamantine {
            let has_db = data_path.join(DATABASE_FILE).exists();
            let has_salt = data_path.join(SALT_FILE).exists();
            let path = data_path.to_path_buf();
            if !no_encrypt {
                require_salt(data_path)?;
            }
            if !no_encrypt && has_salt && !has_db {
                tracing::warn!(phase = "summary", result = "error", reason = "salt_without_db", path = %data_path.display(), "validation.data_dir");
                return Err(DataDirCheckError::SaltWithoutDatabase { path });
            }
            tracing::warn!(phase = "summary", result = "error", reason = "not_adamantine_dir", path = %data_path.display(), no_encrypt = no_encrypt, "validation.data_dir");
            return Err(DataDirCheckError::NotADataDirectory { path });
        }
        tracing::info!(phase = "summary", result = "ok", existed = true, is_empty = is_empty, is_adamantine_dir = is_adamantine, created = false, "validation.data_dir");
        Ok(if is_empty { DataDirContents::Fresh } else { DataDirContents::Existing })
    })
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::{DataDirCheckError, DataDirContents, validate_before_lock, validate_data_dir};
    use crate::writer_lock::WriterLock;

    #[test]
    fn pre_lock_validation_does_not_create_a_missing_directory() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("data");
        validate_before_lock(&path, true).unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn a_foreign_non_empty_directory_is_refused_in_both_modes() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("notes.txt"), "mine").unwrap();
        for no_encrypt in [false, true] {
            assert!(matches!(
                validate_data_dir(dir.path(), no_encrypt),
                Err(DataDirCheckError::NotADataDirectory { .. })
            ));
            assert!(matches!(
                validate_before_lock(dir.path(), no_encrypt),
                Err(DataDirCheckError::NotADataDirectory { .. })
            ));
        }
    }

    #[test]
    fn an_unheld_lock_file_does_not_excuse_a_foreign_directory_before_locking() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(".lock"), "").unwrap();
        fs::write(dir.path().join("config.toml"), "").unwrap();

        for no_encrypt in [false, true] {
            assert!(matches!(
                validate_before_lock(dir.path(), no_encrypt),
                Err(DataDirCheckError::NotADataDirectory { .. })
            ));
        }
        assert!(!dir.path().join(".lock.pid").exists());
    }

    #[test]
    fn a_directory_still_being_initialised_by_its_lock_holder_passes_before_locking() {
        let dir = tempfile::tempdir().unwrap();
        let holder = WriterLock::acquire(dir.path()).unwrap();
        for name in [".salt", "config.toml", "any-staging-name"] {
            fs::write(dir.path().join(name), "").unwrap();
        }

        validate_before_lock(dir.path(), false).unwrap();
        validate_before_lock(dir.path(), true).unwrap();

        drop(holder);
        assert!(validate_before_lock(dir.path(), false).is_err());
        assert!(validate_before_lock(dir.path(), true).is_err());
    }

    #[test]
    fn housekeeping_files_alone_leave_a_directory_empty() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(".lock"), "").unwrap();
        fs::write(dir.path().join(".lock.pid"), "1\n").unwrap();
        assert_eq!(
            validate_data_dir(dir.path(), true).unwrap(),
            DataDirContents::Fresh
        );
    }

    #[test]
    fn a_database_alone_is_plaintext_data_only_when_plaintext_is_allowed() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("data.db"), "").unwrap();
        assert_eq!(
            validate_data_dir(dir.path(), true).unwrap(),
            DataDirContents::Existing
        );
        assert!(matches!(
            validate_data_dir(dir.path(), false),
            Err(DataDirCheckError::DatabaseWithoutSalt { .. })
        ));
    }

    #[cfg(unix)]
    #[test]
    fn the_gui_socket_does_not_make_a_directory_non_empty() {
        let dir = tempfile::tempdir().unwrap();
        let _socket = std::os::unix::net::UnixListener::bind(dir.path().join(".gui.sock")).unwrap();
        fs::write(dir.path().join(".lock"), "").unwrap();

        validate_before_lock(dir.path(), false).unwrap();
        assert_eq!(
            validate_data_dir(dir.path(), false).unwrap(),
            DataDirContents::Fresh
        );
    }
}
