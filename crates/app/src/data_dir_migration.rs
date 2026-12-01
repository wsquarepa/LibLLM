//! One-time move of the default data directory from its 3.x name to its 4.x name.
//!
//! [`decide`] is the pure policy over which of the two directories exist;
//! [`migrate_default_data_dir`] performs the move for both binaries. Only the platform default
//! directory is ever migrated, never a `--data` path.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use adamantine_core::text::error_chain;
use thiserror::Error;

use crate::writer_lock::{WriterLock, WriterLockError};

const STAGING_SUFFIX: &str = ".migrating";

#[derive(Debug, Error)]
pub enum DataDirMigrationError {
    /// Both the legacy and the current directory exist; neither was touched.
    #[error("both {} and {} exist; move or remove one of them", .old.display(), .new.display())]
    BothExist { old: PathBuf, new: PathBuf },
    #[error("failed to {action} {}", .path.display())]
    Io {
        action: &'static str,
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("failed to rename {} to {}", .from.display(), .to.display())]
    Rename {
        from: PathBuf,
        to: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("failed to lock the legacy data directory {}", .old.display())]
    LockOld {
        old: PathBuf,
        #[source]
        source: WriterLockError,
    },
    /// The copy differs from its source at `path` (relative to both roots).
    #[error(
        "copy of {} at {} differs from the original at {}; the original was left intact",
        .from.display(), .to.display(), .path.display()
    )]
    Verify {
        from: PathBuf,
        to: PathBuf,
        path: PathBuf,
    },
    /// The data was copied to `new` successfully but the original could not be deleted.
    #[error(
        "moved {} to {} but could not delete the original; remove {} manually",
        .old.display(), .new.display(), .old.display()
    )]
    RemoveOld {
        old: PathBuf,
        new: PathBuf,
        #[source]
        source: io::Error,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub enum Plan {
    Skip,
    Move,
    Conflict,
}

#[derive(Debug, PartialEq, Eq)]
enum MigrationOutcome {
    NotNeeded,
    Moved,
}

/// A default data directory that was moved, for the caller to report.
#[derive(Debug, PartialEq, Eq)]
pub struct DataDirMove {
    pub from: PathBuf,
    pub to: PathBuf,
}

/// Moves the 3.x default data directory to its current name when only the old one holds data,
/// and returns the move, or `None` when there was nothing to do. Call it before anything else
/// reads the default data directory.
///
/// Errors with [`DataDirMigrationError`] when both directories exist, which touches neither, or
/// when the data cannot be moved.
pub fn migrate_default_data_dir() -> Result<Option<DataDirMove>, DataDirMigrationError> {
    let from = adamantine_config::legacy_default_data_dir();
    let to = adamantine_config::default_data_dir();
    Ok(match migrate(&from, &to)? {
        MigrationOutcome::NotNeeded => None,
        MigrationOutcome::Moved => Some(DataDirMove { from, to }),
    })
}

pub fn decide(old_exists: bool, new_exists: bool) -> Plan {
    match (old_exists, new_exists) {
        (true, false) => Plan::Move,
        (true, true) => Plan::Conflict,
        (false, _) => Plan::Skip,
    }
}

/// Move `old` to `new` when only `old` exists.
///
/// A single rename handles the normal case, including concurrent first runs. When the
/// rename crosses filesystems or the source is busy, the legacy writer lock protects the
/// staging copy until it has been verified and installed. Only then is the old data removed.
/// An empty legacy directory holds no data and counts as absent, so a mount point that cannot
/// be removed after its contents moved is left empty and ignored from then on.
fn migrate(old: &Path, new: &Path) -> Result<MigrationOutcome, DataDirMigrationError> {
    match migration_plan(old, new)? {
        Plan::Skip => Ok(MigrationOutcome::NotNeeded),
        Plan::Conflict => Err(both_exist(old, new)),
        Plan::Move => match fs::rename(old, new) {
            Ok(()) => Ok(MigrationOutcome::Moved),
            Err(source) => after_failed_rename(old, new, source),
        },
    }
}

fn migration_plan(old: &Path, new: &Path) -> Result<Plan, DataDirMigrationError> {
    let old_holds_data = exists(old)? && !is_empty_dir(old)?;
    Ok(decide(old_holds_data, exists(new)?))
}

fn is_empty_dir(path: &Path) -> Result<bool, DataDirMigrationError> {
    Ok(fs::read_dir(path)
        .map_err(io_error("read", path))?
        .next()
        .is_none())
}

fn both_exist(old: &Path, new: &Path) -> DataDirMigrationError {
    DataDirMigrationError::BothExist {
        old: old.to_path_buf(),
        new: new.to_path_buf(),
    }
}

fn exists(path: &Path) -> Result<bool, DataDirMigrationError> {
    path.try_exists()
        .map_err(|source| DataDirMigrationError::Io {
            action: "inspect",
            path: path.to_path_buf(),
            source,
        })
}

fn after_failed_rename(
    old: &Path,
    new: &Path,
    source: io::Error,
) -> Result<MigrationOutcome, DataDirMigrationError> {
    match migration_plan(old, new)? {
        Plan::Skip => Ok(MigrationOutcome::NotNeeded),
        Plan::Conflict => Err(both_exist(old, new)),
        Plan::Move
            if matches!(
                source.kind(),
                io::ErrorKind::CrossesDevices | io::ErrorKind::ResourceBusy
            ) =>
        {
            move_across_devices(old, new)
        }
        Plan::Move => Err(DataDirMigrationError::Rename {
            from: old.to_path_buf(),
            to: new.to_path_buf(),
            source,
        }),
    }
}

fn staging_path(new: &Path) -> PathBuf {
    let mut name = new.file_name().map(OsString::from).unwrap_or_default();
    name.push(STAGING_SUFFIX);
    new.with_file_name(name)
}

fn io_error(action: &'static str, path: &Path) -> impl FnOnce(io::Error) -> DataDirMigrationError {
    let path = path.to_path_buf();
    move |source| DataDirMigrationError::Io {
        action,
        path,
        source,
    }
}

fn move_across_devices(old: &Path, new: &Path) -> Result<MigrationOutcome, DataDirMigrationError> {
    let lock = match WriterLock::acquire(old) {
        Ok(lock) => lock,
        Err(WriterLockError::Io { source, .. })
            if source.kind() == io::ErrorKind::NotFound && !exists(old)? =>
        {
            return Ok(MigrationOutcome::NotNeeded);
        }
        Err(source) => {
            return Err(DataDirMigrationError::LockOld {
                old: old.to_path_buf(),
                source,
            });
        }
    };
    match migration_plan(old, new)? {
        Plan::Skip => return Ok(MigrationOutcome::NotNeeded),
        Plan::Conflict => return Err(both_exist(old, new)),
        Plan::Move => {}
    }

    let staging = staging_path(new);
    if exists(&staging)? {
        fs::remove_dir_all(&staging)
            .map_err(io_error("remove stale staging directory", &staging))?;
    }
    copy_verified(old, &staging)
        .and_then(|()| {
            fs::rename(&staging, new).map_err(|source| DataDirMigrationError::Rename {
                from: staging.clone(),
                to: new.to_path_buf(),
                source,
            })
        })
        .inspect_err(|_| discard_staging(&staging))?;
    // Windows may prevent removal of the source while its lock file is open.
    drop(lock);
    finish_removal(old, new, fs::remove_dir_all(old))?;
    Ok(MigrationOutcome::Moved)
}

fn finish_removal(
    old: &Path,
    new: &Path,
    removal: io::Result<()>,
) -> Result<(), DataDirMigrationError> {
    match removal {
        Ok(()) => Ok(()),
        Err(source) => {
            if source.kind() == io::ErrorKind::ResourceBusy && is_empty_dir(old)? {
                return Ok(());
            }
            Err(DataDirMigrationError::RemoveOld {
                old: old.to_path_buf(),
                new: new.to_path_buf(),
                source,
            })
        }
    }
}

fn discard_staging(staging: &Path) {
    if let Err(error) = fs::remove_dir_all(staging)
        && error.kind() != io::ErrorKind::NotFound
    {
        tracing::warn!(path = %staging.display(), error = %error_chain(&error), "failed to remove partial data directory copy");
    }
}

fn copy_verified(from: &Path, to: &Path) -> Result<(), DataDirMigrationError> {
    copy_tree(from, to)?;
    verify_tree(from, to)
}

/// Recursively copy `from` to the not-yet-existing `to`. Only regular files and
/// directories are supported; anything else aborts the copy.
fn copy_tree(from: &Path, to: &Path) -> Result<(), DataDirMigrationError> {
    fs::create_dir(to).map_err(io_error("create", to))?;
    for entry in fs::read_dir(from).map_err(io_error("read", from))? {
        let entry = entry.map_err(io_error("read", from))?;
        let source = entry.path();
        let target = to.join(entry.file_name());
        let file_type = entry.file_type().map_err(io_error("inspect", &source))?;
        if file_type.is_dir() {
            copy_tree(&source, &target)?;
        } else if file_type.is_file() {
            fs::copy(&source, &target).map_err(io_error("copy", &source))?;
        } else {
            return Err(DataDirMigrationError::Io {
                action: "copy",
                path: source,
                source: io::Error::new(
                    io::ErrorKind::Unsupported,
                    "only regular files and directories can be moved across filesystems",
                ),
            });
        }
    }
    let permissions = fs::metadata(from)
        .map_err(io_error("inspect", from))?
        .permissions();
    fs::set_permissions(to, permissions).map_err(io_error("set permissions on", to))
}

#[derive(Debug, PartialEq, Eq)]
enum Node {
    Dir,
    File(blake3::Hash),
}

fn snapshot(root: &Path) -> Result<BTreeMap<PathBuf, Node>, DataDirMigrationError> {
    let mut nodes = BTreeMap::new();
    snapshot_into(root, Path::new(""), &mut nodes)?;
    Ok(nodes)
}

fn snapshot_into(
    root: &Path,
    relative: &Path,
    nodes: &mut BTreeMap<PathBuf, Node>,
) -> Result<(), DataDirMigrationError> {
    let dir = root.join(relative);
    for entry in fs::read_dir(&dir).map_err(io_error("read", &dir))? {
        let entry = entry.map_err(io_error("read", &dir))?;
        let path = entry.path();
        let relative = relative.join(entry.file_name());
        if entry
            .file_type()
            .map_err(io_error("inspect", &path))?
            .is_dir()
        {
            nodes.insert(relative.clone(), Node::Dir);
            snapshot_into(root, &relative, nodes)?;
        } else {
            let mut hasher = blake3::Hasher::new();
            let mut file = fs::File::open(&path).map_err(io_error("read", &path))?;
            io::copy(&mut file, &mut hasher).map_err(io_error("read", &path))?;
            nodes.insert(relative, Node::File(hasher.finalize()));
        }
    }
    Ok(())
}

/// Fails with `Verify` naming the first relative path whose presence, kind, or content
/// hash differs between the two trees.
fn verify_tree(from: &Path, to: &Path) -> Result<(), DataDirMigrationError> {
    let expected = snapshot(from)?;
    let actual = snapshot(to)?;
    let differing = expected
        .iter()
        .find(|(path, node)| actual.get(*path) != Some(node))
        .map(|(path, _)| path)
        .or_else(|| actual.keys().find(|path| !expected.contains_key(*path)));
    match differing {
        None => Ok(()),
        Some(path) => Err(DataDirMigrationError::Verify {
            from: from.to_path_buf(),
            to: to.to_path_buf(),
            path: path.clone(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io;
    use std::path::Path;

    use super::{
        DataDirMigrationError, MigrationOutcome, Plan, after_failed_rename, copy_verified, decide,
        finish_removal, migrate, move_across_devices, verify_tree,
    };
    fn seed(root: &Path) {
        fs::create_dir_all(root.join("presets/instruct")).unwrap();
        fs::create_dir_all(root.join("backups/empty")).unwrap();
        fs::write(root.join("config.toml"), "api_url = \"x\"\n").unwrap();
        fs::write(root.join("data.db"), [0u8, 1, 2, 255]).unwrap();
        fs::write(root.join("presets/instruct/a.json"), "{}").unwrap();
    }

    #[test]
    fn decide_covers_every_combination() {
        assert_eq!(decide(false, false), Plan::Skip);
        assert_eq!(decide(false, true), Plan::Skip);
        assert_eq!(decide(true, false), Plan::Move);
        assert_eq!(decide(true, true), Plan::Conflict);
    }

    #[test]
    fn neither_or_only_new_does_nothing() {
        let base = tempfile::tempdir().unwrap();
        let (old, new) = (base.path().join("libllm"), base.path().join("adamantine"));
        assert_eq!(migrate(&old, &new).unwrap(), MigrationOutcome::NotNeeded);
        assert!(!old.exists() && !new.exists());
        fs::create_dir(&new).unwrap();
        assert_eq!(migrate(&old, &new).unwrap(), MigrationOutcome::NotNeeded);
        assert!(!old.exists() && new.exists());
    }

    #[test]
    fn only_old_is_moved_with_all_contents() {
        let base = tempfile::tempdir().unwrap();
        let (old, new) = (base.path().join("libllm"), base.path().join("adamantine"));
        seed(&old);
        assert_eq!(migrate(&old, &new).unwrap(), MigrationOutcome::Moved);
        assert!(!old.exists());
        assert_eq!(fs::read(new.join("data.db")).unwrap(), [0u8, 1, 2, 255]);
        assert!(new.join("presets/instruct/a.json").is_file());
        assert!(new.join("backups/empty").is_dir());
    }

    #[test]
    fn both_existing_is_an_error_that_touches_neither() {
        let base = tempfile::tempdir().unwrap();
        let (old, new) = (base.path().join("libllm"), base.path().join("adamantine"));
        seed(&old);
        fs::create_dir(&new).unwrap();
        let error = migrate(&old, &new).unwrap_err();
        assert!(matches!(&error, DataDirMigrationError::BothExist { .. }));
        assert_eq!(
            error.to_string(),
            format!(
                "both {} and {} exist; move or remove one of them",
                old.display(),
                new.display()
            )
        );
        assert!(old.join("config.toml").is_file());
        assert_eq!(fs::read_dir(&new).unwrap().count(), 0);
        assert!(!old.join(".lock").exists());
    }

    #[test]
    fn lost_race_to_another_process_is_success() {
        let base = tempfile::tempdir().unwrap();
        let (old, new) = (base.path().join("libllm"), base.path().join("adamantine"));
        seed(&new);
        let outcome = after_failed_rename(&old, &new, io::Error::from(io::ErrorKind::NotFound));
        assert_eq!(outcome.unwrap(), MigrationOutcome::NotNeeded);
        assert!(new.join("config.toml").is_file());
    }

    #[test]
    fn failed_rename_with_both_present_reports_both_exist() {
        let base = tempfile::tempdir().unwrap();
        let (old, new) = (base.path().join("libllm"), base.path().join("adamantine"));
        seed(&old);
        seed(&new);
        let error = after_failed_rename(&old, &new, io::Error::other("boom")).unwrap_err();
        assert!(matches!(error, DataDirMigrationError::BothExist { .. }));
    }

    #[test]
    fn failed_rename_for_another_reason_reports_rename_error_and_keeps_old() {
        let base = tempfile::tempdir().unwrap();
        let (old, new) = (base.path().join("libllm"), base.path().join("adamantine"));
        seed(&old);
        let error = after_failed_rename(&old, &new, io::Error::other("boom")).unwrap_err();
        assert!(matches!(
            &error,
            DataDirMigrationError::Rename { from, to, .. } if from == &old && to == &new
        ));
        assert_eq!(
            std::error::Error::source(&error).unwrap().to_string(),
            "boom"
        );
        assert!(old.join("config.toml").is_file());
        assert!(!new.exists());
    }

    #[test]
    fn failed_rename_across_devices_falls_back_to_copy() {
        let base = tempfile::tempdir().unwrap();
        let (old, new) = (base.path().join("libllm"), base.path().join("adamantine"));
        seed(&old);
        let outcome =
            after_failed_rename(&old, &new, io::Error::from(io::ErrorKind::CrossesDevices));
        assert_eq!(outcome.unwrap(), MigrationOutcome::Moved);
        assert!(!old.exists());
        assert_eq!(fs::read(new.join("data.db")).unwrap(), [0u8, 1, 2, 255]);
    }

    #[test]
    fn busy_source_falls_back_to_copy() {
        let base = tempfile::tempdir().unwrap();
        let (old, new) = (base.path().join("libllm"), base.path().join("adamantine"));
        seed(&old);

        let outcome = after_failed_rename(&old, &new, io::Error::from(io::ErrorKind::ResourceBusy));

        assert_eq!(outcome.unwrap(), MigrationOutcome::Moved);
        assert!(!old.exists());
        assert_eq!(fs::read(new.join("data.db")).unwrap(), [0u8, 1, 2, 255]);
    }

    #[test]
    fn an_emptied_mount_point_does_not_conflict_unless_it_holds_data_again() {
        let base = tempfile::tempdir().unwrap();
        let (old, new) = (base.path().join("libllm"), base.path().join("adamantine"));
        fs::create_dir(&old).unwrap();
        seed(&new);
        finish_removal(&old, &new, Err(io::ErrorKind::ResourceBusy.into())).unwrap();

        assert_eq!(migrate(&old, &new).unwrap(), MigrationOutcome::NotNeeded);
        seed(&old);
        assert!(matches!(
            migrate(&old, &new),
            Err(DataDirMigrationError::BothExist { .. })
        ));
    }

    #[test]
    fn a_contending_copy_cannot_delete_the_lock_holders_staging_directory() {
        let base = tempfile::tempdir().unwrap();
        let (old, new) = (base.path().join("libllm"), base.path().join("adamantine"));
        seed(&old);
        let _lock = crate::writer_lock::WriterLock::acquire(&old).unwrap();
        let staging = base.path().join("adamantine.migrating");
        fs::create_dir(&staging).unwrap();
        fs::write(staging.join("copy-in-progress"), "preserve").unwrap();

        let result =
            after_failed_rename(&old, &new, io::Error::from(io::ErrorKind::CrossesDevices));

        assert!(matches!(
            result,
            Err(DataDirMigrationError::LockOld {
                source: crate::writer_lock::WriterLockError::Held { .. },
                ..
            })
        ));
        assert_eq!(
            fs::read(staging.join("copy-in-progress")).unwrap(),
            b"preserve"
        );
    }

    #[test]
    fn copy_verified_reproduces_the_tree() {
        let base = tempfile::tempdir().unwrap();
        let (src, dst) = (base.path().join("src"), base.path().join("dst"));
        seed(&src);
        copy_verified(&src, &dst).unwrap();
        verify_tree(&src, &dst).unwrap();
        assert_eq!(fs::read(dst.join("data.db")).unwrap(), [0u8, 1, 2, 255]);
        assert!(dst.join("backups/empty").is_dir());
    }

    #[test]
    fn verify_detects_changed_missing_and_extra_entries() {
        let base = tempfile::tempdir().unwrap();
        let (src, dst) = (base.path().join("src"), base.path().join("dst"));
        seed(&src);
        copy_verified(&src, &dst).unwrap();

        fs::write(dst.join("data.db"), [0u8, 1, 2, 254]).unwrap();
        assert!(matches!(
            verify_tree(&src, &dst),
            Err(DataDirMigrationError::Verify { path, .. }) if path == Path::new("data.db")
        ));
        fs::write(dst.join("data.db"), [0u8, 1, 2, 255]).unwrap();

        fs::remove_file(dst.join("config.toml")).unwrap();
        assert!(matches!(
            verify_tree(&src, &dst),
            Err(DataDirMigrationError::Verify { path, .. }) if path == Path::new("config.toml")
        ));
        fs::write(dst.join("config.toml"), "api_url = \"x\"\n").unwrap();

        fs::write(dst.join("extra"), "").unwrap();
        assert!(matches!(
            verify_tree(&src, &dst),
            Err(DataDirMigrationError::Verify { path, .. }) if path == Path::new("extra")
        ));
    }

    #[test]
    fn cross_device_move_installs_the_copy_and_removes_old() {
        let base = tempfile::tempdir().unwrap();
        let (old, new) = (base.path().join("libllm"), base.path().join("adamantine"));
        seed(&old);
        move_across_devices(&old, &new).unwrap();
        assert!(!old.exists());
        assert!(!base.path().join("adamantine.migrating").exists());
        assert_eq!(fs::read(new.join("data.db")).unwrap(), [0u8, 1, 2, 255]);
    }

    #[test]
    fn cross_device_move_discards_stale_staging_directory() {
        let base = tempfile::tempdir().unwrap();
        let (old, new) = (base.path().join("libllm"), base.path().join("adamantine"));
        seed(&old);
        let staging = base.path().join("adamantine.migrating");
        fs::create_dir(&staging).unwrap();
        fs::write(staging.join("leftover"), "").unwrap();
        move_across_devices(&old, &new).unwrap();
        assert!(!new.join("leftover").exists());
        assert!(new.join("config.toml").is_file());
    }

    #[cfg(unix)]
    #[test]
    fn failed_copy_removes_the_partial_copy_and_keeps_old() {
        let base = tempfile::tempdir().unwrap();
        let (old, new) = (base.path().join("libllm"), base.path().join("adamantine"));
        seed(&old);
        std::os::unix::fs::symlink("config.toml", old.join("link")).unwrap();
        let error = move_across_devices(&old, &new).unwrap_err();
        assert!(
            matches!(&error, DataDirMigrationError::Io { .. }),
            "{error}"
        );
        assert!(!new.exists());
        assert!(!base.path().join("adamantine.migrating").exists());
        assert_eq!(fs::read(old.join("data.db")).unwrap(), [0u8, 1, 2, 255]);
    }
}
