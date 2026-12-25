//! Exclusive writer ownership of a data directory.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io;
use std::path::{Path, PathBuf};

use adamantine_core::crypto::write_atomic;
use adamantine_core::text::error_chain;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum WriterLockError {
    /// The lock is held; the pid may briefly name the previous holder.
    #[error(
        "another process{} is writing to {}",
        .pid.map(|pid| format!(" (pid {pid})")).unwrap_or_default(),
        .data_dir.display()
    )]
    Held { data_dir: PathBuf, pid: Option<u32> },
    #[error("writer lock at {}", .path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

pub type Result<T> = std::result::Result<T, WriterLockError>;

/// Unlocks the file when dropped. Closing it is not enough: a child process has a copy of every open
/// file until it runs its program, and the OS lock lasts until the last copy is closed.
#[derive(Debug)]
struct LockedFile(File);

impl Drop for LockedFile {
    fn drop(&mut self) {
        if let Err(error) = self.0.unlock() {
            tracing::warn!(error = %error_chain(&error), "writer_lock.unlock");
        }
    }
}

/// Holds the OS lock until dropped. The lock file remains for subsequent writers, unless the
/// holder refuses the directory with [`WriterLock::discard`].
#[derive(Debug)]
pub struct WriterLock {
    _file: LockedFile,
    /// The lock files that did not exist before this acquisition, in the order to remove them.
    created: Vec<PathBuf>,
}

impl WriterLock {
    /// Acquire `<data_dir>/.lock` without waiting and atomically publish this
    /// process's pid in `<data_dir>/.lock.pid`. The OS lock file stays empty.
    ///
    /// The data directory must exist. Returns `Held` when another handle owns the
    /// lock, or `Io` with the lock path when opening, locking, or writing fails.
    pub fn acquire(data_dir: &Path) -> Result<Self> {
        let path = data_dir.join(".lock");
        let pid_path = data_dir.join(".lock.pid");
        let io_error = |source| WriterLockError::Io {
            path: path.clone(),
            source,
        };
        let (file, created_lock) = loop {
            let (file, created) = open_lock_file(&path).map_err(io_error)?;
            let file = match file.try_lock() {
                Ok(()) => LockedFile(file),
                Err(TryLockError::WouldBlock) => return Err(held(data_dir, pid_path)),
                Err(TryLockError::Error(source)) => return Err(io_error(source)),
            };
            // A holder that refused the directory may have removed the file between the open
            // and the lock, which would leave this lock excluding nobody.
            if is_still_at(&file.0, &path).map_err(io_error)? {
                break (file, created);
            }
        };
        let pid_existed = pid_path
            .try_exists()
            .map_err(|source| WriterLockError::Io {
                path: pid_path.clone(),
                source,
            })?;
        file.0.set_len(0).map_err(io_error)?;
        write_atomic(&pid_path, format!("{}\n", std::process::id()).as_bytes()).map_err(
            |source| WriterLockError::Io {
                path: pid_path.clone(),
                source: io::Error::other(source),
            },
        )?;
        let created = [(!pid_existed, pid_path), (created_lock, path)]
            .into_iter()
            .filter_map(|(is_new, file)| is_new.then_some(file))
            .collect();
        Ok(Self {
            _file: file,
            created,
        })
    }

    /// Removes the lock files this acquisition created, then releases the lock: for a holder that
    /// refuses the directory and must leave it as it found it. A file that cannot be removed is
    /// logged and stays, where it does not stop a later writer.
    pub fn discard(self) {
        // Removed while the lock is still held, so no other writer can hold it meanwhile.
        for path in &self.created {
            if let Err(error) = fs::remove_file(path)
                && error.kind() != io::ErrorKind::NotFound
            {
                tracing::warn!(path = %path.display(), error = %error_chain(&error), "writer_lock.discard");
            }
        }
    }
}

/// Opens the lock file, creating it when missing, and says whether this call created it.
fn open_lock_file(path: &Path) -> io::Result<(File, bool)> {
    let mut options = OpenOptions::new();
    options.read(true).write(true);
    match options.clone().create_new(true).open(path) {
        Ok(file) => Ok((file, true)),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => options
            .create(true)
            .truncate(false)
            .open(path)
            .map(|file| (file, false)),
        Err(error) => Err(error),
    }
}

/// Whether `path` still names the open `file`.
#[cfg(unix)]
fn is_still_at(file: &File, path: &Path) -> io::Result<bool> {
    use std::os::unix::fs::MetadataExt as _;

    let locked = file.metadata()?;
    match fs::metadata(path) {
        Ok(current) => Ok((current.dev(), current.ino()) == (locked.dev(), locked.ino())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

/// Always true: stable `std` exposes no file identity here. The ceiling is a writer that opens
/// the lock file just before a refusing holder removes it, in a directory being refused; compare
/// file identities here too once `std` or a dependency offers them.
#[cfg(not(unix))]
fn is_still_at(_file: &File, _path: &Path) -> io::Result<bool> {
    Ok(true)
}

/// The refusal for a lock another handle holds, naming the pid its holder published.
fn held(data_dir: &Path, pid_path: PathBuf) -> WriterLockError {
    let pid = match fs::read_to_string(&pid_path) {
        Ok(contents) => contents.trim().parse().ok(),
        Err(source)
            if matches!(
                source.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::InvalidData
            ) =>
        {
            None
        }
        Err(source) => {
            return WriterLockError::Io {
                path: pid_path,
                source,
            };
        }
    };
    WriterLockError::Held {
        data_dir: data_dir.to_path_buf(),
        pid,
    }
}

/// Whether another handle holds the writer lock of `data_dir`. Creates and writes nothing, so a
/// directory without a regular lock file is not held. Errors with [`WriterLockError::Io`] when
/// the lock file cannot be opened or probed.
pub(crate) fn is_held(data_dir: &Path) -> Result<bool> {
    let path = data_dir.join(".lock");
    if !path.is_file() {
        return Ok(false);
    }
    let io_error = |source| WriterLockError::Io {
        path: path.clone(),
        source,
    };
    let file = match File::open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(io_error(error)),
    };
    // A shared probe, so that two probes never take each other for a writer.
    match file.try_lock_shared() {
        Ok(()) => {
            drop(LockedFile(file));
            Ok(false)
        }
        Err(TryLockError::WouldBlock) => Ok(true),
        Err(TryLockError::Error(source)) => Err(io_error(source)),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::{WriterLock, WriterLockError};

    #[test]
    fn discarding_removes_the_lock_files_the_acquisition_created() {
        let dir = tempfile::tempdir().unwrap();

        WriterLock::acquire(dir.path()).unwrap().discard();

        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
        let _guard = WriterLock::acquire(dir.path()).unwrap();
    }

    #[test]
    fn discarding_keeps_the_lock_files_that_were_already_there() {
        let dir = tempfile::tempdir().unwrap();
        drop(WriterLock::acquire(dir.path()).unwrap());

        WriterLock::acquire(dir.path()).unwrap().discard();

        assert!(dir.path().join(".lock").is_file());
        assert!(dir.path().join(".lock.pid").is_file());
    }

    #[cfg(unix)]
    #[test]
    fn a_removed_or_replaced_lock_file_no_longer_names_the_open_one() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".lock");
        let open = fs::File::create(&path).unwrap();
        assert!(super::is_still_at(&open, &path).unwrap());

        fs::remove_file(&path).unwrap();
        assert!(!super::is_still_at(&open, &path).unwrap());
        fs::File::create(&path).unwrap();
        assert!(!super::is_still_at(&open, &path).unwrap());
    }

    #[test]
    fn probing_reports_a_held_lock_and_creates_nothing() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!super::is_held(dir.path()).unwrap());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);

        let guard = WriterLock::acquire(dir.path()).unwrap();
        assert!(super::is_held(dir.path()).unwrap());
        drop(guard);
        assert!(!super::is_held(dir.path()).unwrap());
    }

    #[test]
    fn releasing_frees_the_lock_while_a_copy_of_its_file_is_open() {
        let dir = tempfile::tempdir().unwrap();
        let guard = WriterLock::acquire(dir.path()).unwrap();
        let _copy = guard._file.0.try_clone().unwrap();

        drop(guard);

        let _next = WriterLock::acquire(dir.path()).unwrap();
    }

    #[test]
    fn acquire_records_holder_pid() {
        let dir = tempfile::tempdir().unwrap();
        let _guard = WriterLock::acquire(dir.path()).unwrap();
        assert_eq!(
            fs::read_to_string(dir.path().join(".lock.pid")).unwrap(),
            format!("{}\n", std::process::id())
        );
    }

    #[test]
    fn separate_handle_cannot_acquire_held_lock_or_overwrite_pid() {
        let dir = tempfile::tempdir().unwrap();
        let _guard = WriterLock::acquire(dir.path()).unwrap();
        let error = WriterLock::acquire(dir.path()).unwrap_err();
        assert!(matches!(
            &error,
            WriterLockError::Held { data_dir, pid: Some(pid) }
                if data_dir == dir.path() && *pid == std::process::id()
        ));
        assert_eq!(
            error.to_string(),
            format!(
                "another process (pid {}) is writing to {}",
                std::process::id(),
                dir.path().display()
            )
        );
        assert_eq!(
            fs::read_to_string(dir.path().join(".lock.pid")).unwrap(),
            format!("{}\n", std::process::id())
        );
    }

    #[test]
    fn stale_pid_without_holder_does_not_block_acquisition() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(".lock.pid"), "4294967295\n").unwrap();
        let _guard = WriterLock::acquire(dir.path()).unwrap();
        assert_eq!(
            fs::read_to_string(dir.path().join(".lock.pid")).unwrap(),
            format!("{}\n", std::process::id())
        );
    }

    #[test]
    fn unreadable_or_invalid_holder_pid_is_unknown() {
        let dir = tempfile::tempdir().unwrap();
        let _guard = WriterLock::acquire(dir.path()).unwrap();
        for contents in [b"".as_slice(), b"invalid\n", b"\xff"] {
            fs::write(dir.path().join(".lock.pid"), contents).unwrap();
            let error = WriterLock::acquire(dir.path()).unwrap_err();
            assert!(matches!(&error, WriterLockError::Held { pid: None, .. }));
            assert_eq!(
                error.to_string(),
                format!("another process is writing to {}", dir.path().display())
            );
        }
    }

    #[test]
    fn missing_pid_is_unknown() {
        let dir = tempfile::tempdir().unwrap();
        let _guard = WriterLock::acquire(dir.path()).unwrap();
        fs::remove_file(dir.path().join(".lock.pid")).unwrap();
        assert!(matches!(
            WriterLock::acquire(dir.path()),
            Err(WriterLockError::Held { pid: None, .. })
        ));
    }

    #[test]
    fn pid_io_error_identifies_sidecar_path() {
        let dir = tempfile::tempdir().unwrap();
        let _guard = WriterLock::acquire(dir.path()).unwrap();
        let path = dir.path().join(".lock.pid");
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        assert!(
            matches!(WriterLock::acquire(dir.path()), Err(WriterLockError::Io { path: error_path, .. }) if error_path == path)
        );
    }

    #[test]
    fn io_error_identifies_lock_path() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".lock");
        fs::create_dir(&path).unwrap();
        let error = WriterLock::acquire(dir.path()).unwrap_err();
        assert!(
            matches!(&error, WriterLockError::Io { path: error_path, .. } if error_path == &path)
        );
        assert!(error.to_string().contains(&path.display().to_string()));
    }

    #[test]
    fn failed_pid_publication_releases_lock() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".lock.pid");
        fs::create_dir(&path).unwrap();
        assert!(
            matches!(WriterLock::acquire(dir.path()), Err(WriterLockError::Io { path: error_path, .. }) if error_path == path)
        );
        fs::remove_dir(path).unwrap();
        let _guard = WriterLock::acquire(dir.path()).unwrap();
    }
}
