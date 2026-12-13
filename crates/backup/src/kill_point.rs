//! The moments a kill can separate. A passkey change, a restore and the migration of a format 1
//! index call [`reached`] after the changes they make on disk, and a test records the directory at every one
//! (`recording::states_during`) to check that each state recovers. Outside tests it does nothing.
//!
//! Four kinds of change have no call: the plaintext copy a backup point is read from, which
//! nothing else reads and the next backup replaces; the deletion of pruned backup files, which
//! leaves files the index does not list, like a backup point killed before the index; the writes
//! of the migration of a format 2 index; and the deletion of the remembered device, which is not
//! in the directory.

/// `change` has just been made on disk, and the next one has not.
pub fn reached(change: &'static str) {
    #[cfg(any(test, feature = "test-support"))]
    recording::record(change);
    #[cfg(not(any(test, feature = "test-support")))]
    let _ = change;
}

#[cfg(any(test, feature = "test-support"))]
pub mod recording {
    #![expect(
        clippy::expect_used,
        reason = "test support: a directory that cannot be copied fails the test"
    )]

    use std::cell::RefCell;
    use std::path::{Path, PathBuf};

    use tempfile::TempDir;

    /// What a kill right after `change` leaves on disk.
    pub struct State {
        pub change: &'static str,
        pub dir: TempDir,
    }

    struct Recording {
        dir: PathBuf,
        states: Vec<State>,
    }

    thread_local! {
        static RECORDING: RefCell<Option<Recording>> = const { RefCell::new(None) };
    }

    /// Runs `work` on this thread and copies `dir` at every [`super::reached`] it passes.
    pub fn states_during<T>(dir: &Path, work: impl FnOnce() -> T) -> (T, Vec<State>) {
        RECORDING.set(Some(Recording {
            dir: dir.to_owned(),
            states: Vec::new(),
        }));
        let result = work();
        let recording = RECORDING.take().expect("the recording is still running");
        (result, recording.states)
    }

    pub(super) fn record(change: &'static str) {
        RECORDING.with_borrow_mut(|recording| {
            if let Some(Recording { dir, states }) = recording {
                let copy = tempfile::tempdir().expect("a directory for the state");
                copy_tree(dir, copy.path());
                states.push(State { change, dir: copy });
            }
        });
    }

    fn copy_tree(from: &Path, to: &Path) {
        for entry in std::fs::read_dir(from).expect("the directory lists") {
            let entry = entry.expect("the directory entry reads");
            let target = to.join(entry.file_name());
            if entry.file_type().expect("the entry has a type").is_dir() {
                std::fs::create_dir(&target).expect("the copied directory is created");
                copy_tree(&entry.path(), &target);
            } else {
                std::fs::copy(entry.path(), target).expect("the file is copied");
            }
        }
    }
}
