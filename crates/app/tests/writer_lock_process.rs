//! Releasing the writer lock, by dropping the guard and by exiting the process.
//!
//! Lives in its own test binary on purpose. Spawning a child forks the whole process, and until
//! the child execs it holds a copy of every open file description, including the flocks that
//! other tests hold at that moment. A test that drops its guard and re-acquires could then be
//! refused by a child that is not even using its directory. This binary runs a single test, which
//! owns the only child, so no lock is held while it spawns and the child is gone before it
//! re-acquires.

use std::fs;
use std::path::Path;
use std::process::Command;

use adamantine_app::writer_lock::WriterLock;

const CHILD_DATA_DIR: &str = "ADAMANTINE_WRITER_LOCK_TEST_CHILD_DATA_DIR";

#[test]
fn dropping_the_guard_or_exiting_the_process_releases_the_writer_lock() {
    if let Some(data_dir) = std::env::var_os(CHILD_DATA_DIR) {
        let _guard = WriterLock::acquire(Path::new(&data_dir)).unwrap();
        std::process::exit(0);
    }

    let dir = tempfile::tempdir().unwrap();
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "dropping_the_guard_or_exiting_the_process_releases_the_writer_lock",
        ])
        .env(CHILD_DATA_DIR, dir.path())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let exited_pid: u32 = fs::read_to_string(dir.path().join(".lock.pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert_ne!(exited_pid, std::process::id());
    let guard = WriterLock::acquire(dir.path()).unwrap();

    drop(guard);
    assert_eq!(fs::metadata(dir.path().join(".lock")).unwrap().len(), 0);
    let _guard = WriterLock::acquire(dir.path()).unwrap();
}
