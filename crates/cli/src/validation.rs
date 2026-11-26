//! Input validation rules for user content and data-directory key resolution.

use std::path::Path;

use adamantine_app::unlock::{KeySet, derive_key_set};
use adamantine_core::crypto;
use anyhow::{Context, Result};
use zeroize::Zeroizing;

/// The desktop app's single-instance socket. It is a socket, not a regular file, and like the
/// lock files it exists only while the app runs, so it never makes a directory non-empty.
const GUI_SOCKET: &str = ".gui.sock";

/// Check whether a non-empty directory looks like an Adamantine Chat data directory.
///
/// In encrypted mode (`no_encrypt=false`), both `.salt` and `data.db` must be
/// present. A lone `.salt` or a lone `data.db` is refused so a stray marker
/// cannot bless a random directory and a mismatched pair is surfaced to the
/// user via [`validate_data_dir`].
///
/// In plaintext mode (`no_encrypt=true`), `data.db` is the sole marker.
/// `.salt` is encrypted-mode only and irrelevant here.
///
/// A directory containing legacy file-based storage always qualifies so the
/// migration path remains reachable.
pub fn is_adamantine_data_dir(path: &Path, no_encrypt: bool) -> bool {
    if crate::legacy_migration::has_legacy_data(path) {
        return true;
    }
    let has_db = path.join("data.db").exists();
    if no_encrypt {
        has_db
    } else {
        has_db && path.join(".salt").exists()
    }
}

/// Check a candidate directory without creating files or directories.
///
/// Initialization markers beside an existing lock are checked again after
/// acquisition, because a competing writer may not have created its database yet.
/// This includes the UUID-named staging file used by atomic PID publication.
pub(crate) fn validate_data_dir_before_lock(data_path: &Path, no_encrypt: bool) -> Result<()> {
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
            .with_context(|| format!("failed to read --data directory: {}", data_path.display()))?;
        if initializing {
            return Ok(());
        }
    }
    inspect_data_dir(data_path, no_encrypt).map(|_| ())
}

/// Validate and prepare a `--data` directory.
///
/// On success returns whether the directory already contained data
/// (`true`) or was freshly created / empty (`false`). Regular `.lock`,
/// `.lock.pid` and `.gui.sock` files do not count as data, so released locks cannot prevent initialization.
/// `no_encrypt` selects the marker rules applied by [`is_adamantine_data_dir`].
pub fn validate_data_dir(data_path: &Path, no_encrypt: bool) -> Result<bool> {
    let is_existing = inspect_data_dir(data_path, no_encrypt)?;
    if !data_path.exists() {
        std::fs::create_dir_all(data_path).with_context(|| {
            format!("failed to create --data directory: {}", data_path.display())
        })?;
    }
    Ok(is_existing)
}

fn inspect_data_dir(data_path: &Path, no_encrypt: bool) -> Result<bool> {
    let path_str = data_path.display().to_string();
    adamantine_core::timed_result!(tracing::Level::INFO, "validation.data_dir", path = path_str.as_str(), no_encrypt = no_encrypt ; {
        if data_path.exists() {
            if !data_path.is_dir() {
                tracing::warn!(phase = "summary", result = "error", reason = "not_a_dir", path = %data_path.display(), "validation.data_dir");
                anyhow::bail!(
                    "--data path exists but is not a directory: {}",
                    data_path.display()
                );
            }
            let is_empty = std::fs::read_dir(data_path)
                .and_then(|mut entries| {
                    entries.try_fold(true, |is_empty, entry| {
                        let entry = entry?;
                        let name = entry.file_name();
                        let name = name.to_str();
                        Ok(is_empty && (name == Some(GUI_SOCKET) || matches!(name, Some(".lock" | ".lock.pid")) && entry.file_type()?.is_file()))
                    })
                })
                .with_context(|| {
                    format!("failed to read --data directory: {}", data_path.display())
                })?;
            let is_adamantine = is_adamantine_data_dir(data_path, no_encrypt);
            if !is_empty && !is_adamantine {
                let has_db = data_path.join("data.db").exists();
                let has_salt = data_path.join(".salt").exists();
                if !no_encrypt && has_db && !has_salt {
                    tracing::warn!(phase = "summary", result = "error", reason = "db_without_salt", path = %data_path.display(), "validation.data_dir");
                    anyhow::bail!(
                        "--data directory has data.db but no .salt: {}\n\
                         pass --no-encrypt to open it as plaintext, or restore the .salt file before proceeding",
                        data_path.display()
                    );
                }
                if !no_encrypt && has_salt && !has_db {
                    tracing::warn!(phase = "summary", result = "error", reason = "salt_without_db", path = %data_path.display(), "validation.data_dir");
                    anyhow::bail!(
                        "--data directory has .salt but no data.db: {}\n\
                         restore the data.db file or remove the .salt to start fresh",
                        data_path.display()
                    );
                }
                tracing::warn!(phase = "summary", result = "error", reason = "not_adamantine_dir", path = %data_path.display(), no_encrypt = no_encrypt, "validation.data_dir");
                anyhow::bail!(
                    "--data directory is not empty and does not appear to be an Adamantine Chat data directory: {}",
                    data_path.display()
                );
            }
            tracing::info!(phase = "summary", result = "ok", existed = true, is_empty = is_empty, is_adamantine_dir = is_adamantine, created = false, "validation.data_dir");
            Ok(!is_empty)
        } else {
            tracing::info!(phase = "summary", result = "ok", existed = false, created = false, "validation.data_dir");
            Ok(false)
        }
    })
}

/// Consumes a supplied passkey or prompts on stderr, then derives both data-directory keys.
/// Errors when the prompt cannot be read, the salt cannot be loaded, or derivation fails.
pub(crate) fn resolve_derived_key(
    data_dir: &Path,
    passkey: Option<Zeroizing<String>>,
) -> Result<KeySet> {
    let passkey = match passkey {
        Some(passkey) => passkey,
        None => {
            eprint!("Passkey: ");
            Zeroizing::new(
                rpassword::read_password().context("failed to read interactive passkey")?,
            )
        }
    };
    let salt = crypto::load_or_create_salt(&data_dir.join(".salt"))?;
    Ok(derive_key_set(passkey, &salt)?)
}

#[cfg(test)]
mod tests {
    use super::{validate_data_dir, validate_data_dir_before_lock};

    #[test]
    fn pre_lock_validation_does_not_create_a_missing_directory() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("data");
        validate_data_dir_before_lock(&path, true).unwrap();
        assert!(!path.exists());
    }

    #[cfg(unix)]
    #[test]
    fn the_gui_socket_does_not_make_a_directory_non_empty() {
        let dir = tempfile::tempdir().unwrap();
        let _socket = std::os::unix::net::UnixListener::bind(dir.path().join(".gui.sock")).unwrap();
        std::fs::write(dir.path().join(".lock"), "").unwrap();

        validate_data_dir_before_lock(dir.path(), false).unwrap();
        assert!(!validate_data_dir(dir.path(), false).unwrap());
    }
}
