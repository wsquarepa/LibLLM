//! Validation of an explicitly chosen data directory (`--data`), shared by the CLI and the
//! desktop app so both refuse the same foreign directories.
//!
//! The marker rules depend on `no_encrypt`. Encrypted mode (`false`) needs both `.salt` and
//! `data.db`, so a lone marker cannot bless a random directory. Plaintext mode (`true`) takes
//! `data.db` alone. Populated legacy file-storage directories always qualify, so the migration
//! path stays reachable. `.lock`, `.lock.pid` and `.gui.sock` never make a directory non-empty.

use std::io;
use std::path::{Path, PathBuf};

use thiserror::Error;

use crate::data_dir::DATABASE_FILE;

const SALT_FILE: &str = ".salt";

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
        "--data directory has data.db but no .salt: {}\n\
         pass --no-encrypt to open it as plaintext, or restore the .salt file before proceeding",
        .path.display()
    )]
    DatabaseWithoutSalt { path: PathBuf },
    #[error(
        "--data directory has .salt but no data.db: {}\n\
         restore the data.db file or remove the .salt to start fresh",
        .path.display()
    )]
    SaltWithoutDatabase { path: PathBuf },
    #[error(
        "--data directory is not empty and does not appear to be an Adamantine Chat data directory: {}",
        .path.display()
    )]
    NotADataDirectory { path: PathBuf },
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

/// Checks a candidate directory without creating files or directories.
///
/// A directory that holds only a lock file and initialization markers is accepted: a competing
/// writer may not have created its database yet. That includes the UUID-named staging file used by
/// atomic PID publication. The full check runs again once the lock is held.
pub fn validate_before_lock(data_path: &Path, no_encrypt: bool) -> Result<(), DataDirCheckError> {
    if data_path.is_dir() && data_path.join(".lock").is_file() {
        let initializing = std::fs::read_dir(data_path)
            .and_then(|mut entries| {
                entries.try_fold(true, |initializing, entry| {
                    let entry = entry?;
                    let name = entry.file_name();
                    let name = name.to_str();
                    let staging_pid = name
                        .and_then(|name| name.strip_prefix("..lock.pid."))
                        .and_then(|name| name.strip_suffix(".tmp"))
                        .is_some_and(|id| uuid::Uuid::try_parse(id).is_ok());
                    Ok(initializing
                        && (name == Some(GUI_SOCKET)
                            || (matches!(
                                name,
                                Some(".lock" | ".lock.pid" | ".salt" | "config.toml")
                            ) || staging_pid)
                                && entry.file_type()?.is_file()))
                })
            })
            .map_err(|source| DataDirCheckError::Read {
                path: data_path.to_path_buf(),
                source,
            })?;
        if initializing {
            return Ok(());
        }
    }
    inspect(data_path, no_encrypt).map(|_| ())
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
            .map_err(|source| DataDirCheckError::Read { path: data_path.to_path_buf(), source })?;
        let is_adamantine = is_adamantine_data_dir(data_path, no_encrypt);
        if !is_empty && !is_adamantine {
            let has_db = data_path.join(DATABASE_FILE).exists();
            let has_salt = data_path.join(SALT_FILE).exists();
            let path = data_path.to_path_buf();
            if !no_encrypt && has_db && !has_salt {
                tracing::warn!(phase = "summary", result = "error", reason = "db_without_salt", path = %data_path.display(), "validation.data_dir");
                return Err(DataDirCheckError::DatabaseWithoutSalt { path });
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
