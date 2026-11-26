//! Exclusive writer ownership of a data directory.

use std::fs::{File, OpenOptions, TryLockError};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use thiserror::Error;

#[derive(Debug, Error)]
pub enum WriterLockError {
    #[error(
        "another process{} is writing to {}",
        .pid.map(|pid| format!(" (pid {pid})")).unwrap_or_default(),
        .data_dir.display()
    )]
    Held { data_dir: PathBuf, pid: Option<u32> },
    #[error("writer lock at {}: {source}", .path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

pub type Result<T> = std::result::Result<T, WriterLockError>;

/// Holds the OS lock until dropped. The lock file remains for subsequent writers.
#[derive(Debug)]
pub struct WriterLock {
    _file: File,
}

impl WriterLock {
    /// Acquire `<data_dir>/.lock` without waiting and record this process's pid.
    ///
    /// The data directory must exist. Returns `Held` when another handle owns the
    /// lock, or `Io` with the lock path when opening, locking, or writing fails.
    pub fn acquire(data_dir: &Path) -> Result<Self> {
        let path = data_dir.join(".lock");
        let io_error = |source| WriterLockError::Io {
            path: path.clone(),
            source,
        };
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(io_error)?;
        match file.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => {
                let mut contents = String::new();
                let pid = file
                    .read_to_string(&mut contents)
                    .ok()
                    .and_then(|_| contents.trim().parse().ok());
                return Err(WriterLockError::Held {
                    data_dir: data_dir.to_path_buf(),
                    pid,
                });
            }
            Err(TryLockError::Error(source)) => return Err(io_error(source)),
        }
        file.set_len(0).map_err(io_error)?;
        writeln!(file, "{}", std::process::id()).map_err(io_error)?;
        file.flush().map_err(io_error)?;
        Ok(Self { _file: file })
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;
    use std::process::Command;

    use super::{WriterLock, WriterLockError};

    #[test]
    fn acquire_records_holder_pid() {
        let dir = tempfile::tempdir().unwrap();
        let _guard = WriterLock::acquire(dir.path()).unwrap();
        assert_eq!(
            fs::read_to_string(dir.path().join(".lock")).unwrap(),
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
            fs::read_to_string(dir.path().join(".lock")).unwrap(),
            format!("{}\n", std::process::id())
        );
    }

    #[test]
    fn release_keeps_lock_file_and_allows_reacquisition() {
        let dir = tempfile::tempdir().unwrap();
        let guard = WriterLock::acquire(dir.path()).unwrap();
        drop(guard);
        assert!(dir.path().join(".lock").exists());
        let _guard = WriterLock::acquire(dir.path()).unwrap();
    }

    #[test]
    fn stale_pid_without_holder_does_not_block_acquisition() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(".lock"), "4294967295\n").unwrap();
        let _guard = WriterLock::acquire(dir.path()).unwrap();
        assert_eq!(
            fs::read_to_string(dir.path().join(".lock")).unwrap(),
            format!("{}\n", std::process::id())
        );
    }

    #[test]
    fn unreadable_or_invalid_holder_pid_is_unknown() {
        let dir = tempfile::tempdir().unwrap();
        let _guard = WriterLock::acquire(dir.path()).unwrap();
        for contents in [b"".as_slice(), b"invalid\n", b"\xff"] {
            fs::write(dir.path().join(".lock"), contents).unwrap();
            let error = WriterLock::acquire(dir.path()).unwrap_err();
            assert!(matches!(&error, WriterLockError::Held { pid: None, .. }));
            assert_eq!(
                error.to_string(),
                format!("another process is writing to {}", dir.path().display())
            );
        }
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
    fn process_exit_releases_writer_lock() {
        const CHILD_DATA_DIR: &str = "LIBLLM_WRITER_LOCK_TEST_CHILD_DATA_DIR";
        if let Some(data_dir) = std::env::var_os(CHILD_DATA_DIR) {
            let _guard = WriterLock::acquire(Path::new(&data_dir)).unwrap();
            std::process::exit(0);
        }

        let dir = tempfile::tempdir().unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "writer_lock::tests::process_exit_releases_writer_lock",
            ])
            .env(CHILD_DATA_DIR, dir.path())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let exited_pid: u32 = fs::read_to_string(dir.path().join(".lock"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert_ne!(exited_pid, std::process::id());
        let _guard = WriterLock::acquire(dir.path()).unwrap();
    }
}
