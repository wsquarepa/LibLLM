//! Export database: a decrypted SQLite copy of the whole database, read in one transaction.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use rusqlite::{Connection, InterruptHandle};
use zeroize::Zeroizing;

use adamantine_core::crypto::{DerivedKey, chmod_0600};
use adamantine_core::text::error_chain;

use super::migrations::schema_version_in;
use super::require_current_schema;
use crate::error::{DbError, Result};

/// Where a cancellable run stands. A cancel before the run starts or between its statements is
/// seen at its next check, and one during a statement interrupts it.
#[derive(Default)]
enum CancelState {
    #[default]
    Idle,
    Running(InterruptHandle),
    Cancelled,
}

/// Cancels an [`export_database`] run from any thread. Clones share one run.
///
/// A handle serves one run: create it before the run and pass it in, and give the next run a
/// new one, since a handle once cancelled refuses every run it is passed to. A cancel at any moment before the copy is renamed
/// into place makes the run fail with [`DbError::ExportCancelled`] and leave no file behind; a
/// cancel after that has no effect.
#[derive(Clone, Default)]
pub struct ExportCancel(Arc<Mutex<CancelState>>);

impl ExportCancel {
    /// Cancels the run, interrupting its running statement.
    pub fn cancel(&self) {
        let mut state = self.lock();
        if let CancelState::Running(handle) = &*state {
            handle.interrupt();
        }
        *state = CancelState::Cancelled;
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, CancelState> {
        // The state is replaced whole under the lock, so a panic elsewhere cannot leave it torn.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Hands the run's connection to later cancels, or refuses to start an already cancelled run.
    fn start(&self, handle: InterruptHandle) -> Result<()> {
        let mut state = self.lock();
        if matches!(*state, CancelState::Cancelled) {
            return Err(DbError::ExportCancelled);
        }
        *state = CancelState::Running(handle);
        Ok(())
    }

    fn is_cancelled(&self) -> bool {
        matches!(*self.lock(), CancelState::Cancelled)
    }
}

/// Writes a plaintext SQLite copy of the database at `source`, unlocked with `key` (none for a
/// plaintext database), to `destination`, replacing any file there.
///
/// The copy is written to `<destination>.tmp`, cleared first if a failed run left it, with
/// owner-only permissions, then renamed into place and restricted again. The source is attached
/// read-only and copied with `sqlcipher_export` inside one read transaction, so a write another
/// connection commits meanwhile is copied wholly or not at all. It takes no writer lock.
///
/// On any error or cancel, the run leaves neither its temporary file nor its copy, and a file
/// already at `destination` is left as it was unless the copy had replaced it. Errors:
/// - [`DbError::ExportOntoSource`] when `destination` is `source` or one of its WAL files
///   ([`refuse_source_as_destination`]), before anything is written;
/// - [`DbError::ExportCancelled`] when `cancel` was cancelled;
/// - [`DbError::SchemaOutdated`] when the source's schema is older than this build's, before
///   anything is copied;
/// - [`DbError::Query`] when the source cannot be attached (missing file, wrong key) or read, or
///   the copy cannot be written;
/// - [`DbError::Io`] when a file cannot be inspected, removed, restricted or renamed.
pub fn export_database(
    source: &Path,
    key: Option<&DerivedKey>,
    destination: &Path,
    cancel: &ExportCancel,
) -> Result<()> {
    super::suppress_sqlcipher_log();
    let source_str = source.display().to_string();
    let destination_str = destination.display().to_string();
    adamantine_core::timed_result!(
        tracing::Level::INFO,
        "db.export",
        source = source_str.as_str(),
        destination = destination_str.as_str(),
        encrypted = key.is_some()
        ; {
            refuse_source_as_destination(source, destination)?;
            let temp = temp_path(destination);
            remove_stale(&temp)?;
            let copied = copy_to(source, key, &temp, cancel).and_then(|()| {
                if cancel.is_cancelled() {
                    return Err(DbError::ExportCancelled);
                }
                rename_into_place(&temp, destination)
            });
            if copied.is_err() {
                discard(&temp);
            }
            copied
        }
    )
}

/// The files of the database at `source` that the copy, renamed into place, must not replace.
const SOURCE_FILE_SUFFIXES: [&str; 3] = ["", "-wal", "-shm"];

/// Refuses a `destination` that is the database at `source` or one of its WAL files, before
/// anything asks to overwrite it or anything is written.
///
/// Files are compared by identity (device and inode, or the platform's file index), never by
/// name: a hard link, a symlink or a differently cased name of the database on a file system
/// that ignores case is refused, and a distinct file whose name differs only in case is not. A
/// `destination` that is not a regular file cannot be the database, and one that does not exist
/// is refused only at the exact path of a WAL file SQLite would create beside it. When
/// `source` is a symlink, the WAL files beside the file it points to, where SQLite keeps them,
/// are checked too. Errors:
/// - [`DbError::ExportOntoSource`] when `destination` is the database or one of its WAL files;
/// - [`DbError::Io`] when `destination` or one of the database's files exists but cannot be
///   inspected.
pub fn refuse_source_as_destination(source: &Path, destination: &Path) -> Result<()> {
    let inspect_error = |path: &Path, error: std::io::Error| DbError::Io {
        context: format!("failed to inspect {}", path.display()),
        source: error,
    };
    let refusal = || DbError::ExportOntoSource {
        destination: destination.to_path_buf(),
    };
    let target = source.canonicalize().ok();
    let bases = || std::iter::once(source).chain(target.as_deref());
    match std::fs::metadata(destination) {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => return Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            for base in bases() {
                if is_absent_wal_slot(base, destination) {
                    return Err(refusal());
                }
            }
            return Ok(());
        }
        Err(error) => return Err(inspect_error(destination, error)),
    }
    for base in bases() {
        for suffix in SOURCE_FILE_SUFFIXES {
            let file = with_suffix(base, suffix);
            match same_file::is_same_file(&file, destination) {
                Ok(true) => return Err(refusal()),
                Ok(false) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(inspect_error(&file, error)),
            }
        }
    }
    Ok(())
}

fn with_suffix(base: &Path, suffix: &str) -> PathBuf {
    let mut file = OsString::from(base.as_os_str());
    file.push(suffix);
    PathBuf::from(file)
}

/// Whether a `destination` that does not exist is where SQLite would create a WAL file of the
/// database at `base`: the same directory, by identity, and exactly that file name. SQLite
/// discards a WAL or shared-memory file whose header it does not recognise, so a copy renamed
/// there would be lost.
fn is_absent_wal_slot(base: &Path, destination: &Path) -> bool {
    let directory = |path: &Path| match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.to_path_buf(),
        _ => PathBuf::from("."),
    };
    let same_directory =
        same_file::is_same_file(directory(base), directory(destination)).unwrap_or(false);
    same_directory
        && SOURCE_FILE_SUFFIXES[1..].iter().any(|suffix| {
            base.file_name()
                .map(|name| with_suffix(Path::new(name), suffix))
                == destination.file_name().map(PathBuf::from)
        })
}

fn temp_path(destination: &Path) -> PathBuf {
    let mut path = OsString::from(destination.as_os_str());
    path.push(".tmp");
    PathBuf::from(path)
}

fn remove_stale(temp: &Path) -> Result<()> {
    match std::fs::remove_file(temp) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(DbError::Io {
            context: format!("failed to remove stale temporary file: {}", temp.display()),
            source: error,
        }),
        _ => Ok(()),
    }
}

/// Removes the file a failed run wrote. The run's own error is the one returned, so a failed
/// removal is logged.
fn discard(path: &Path) {
    if let Err(error) = std::fs::remove_file(path)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(
            phase = "cleanup",
            path = %path.display(),
            error = %error_chain(&error),
            "db.export",
        );
    }
}

/// Copies the source into a new plaintext database at `temp`. The connection is closed on
/// return, so the file can then be renamed or removed on every platform.
fn copy_to(
    source: &Path,
    key: Option<&DerivedKey>,
    temp: &Path,
    cancel: &ExportCancel,
) -> Result<()> {
    // SQLCipher gives an attached database the main connection's open flags, so the copy is the
    // main database and the source the attached one, which can then be opened read-only.
    let mut conn = Connection::open(temp).map_err(|source| DbError::Query {
        context: format!("failed to create the copy: {}", temp.display()),
        source,
    })?;
    restrict(temp)?;
    cancel.start(conn.get_interrupt_handle())?;
    #[cfg(feature = "test-support")]
    hold::pause_if_held(temp);
    let copied =
        attach_source(&conn, source, key).and_then(|()| export_in_one_read(&mut conn, source));
    match copied {
        Err(error) if cancel.is_cancelled() => {
            tracing::debug!(
                phase = "copy",
                result = "cancelled",
                error = %error_chain(&error),
                "db.export",
            );
            Err(DbError::ExportCancelled)
        }
        other => other,
    }
}

fn attach_source(conn: &Connection, source: &Path, key: Option<&DerivedKey>) -> Result<()> {
    let uri = read_only_uri(source)?;
    let key = key.map_or_else(
        || Zeroizing::new(String::new()),
        |key| Zeroizing::new(format!("x'{}'", *key.hex())),
    );
    conn.execute(
        "ATTACH DATABASE ?1 AS source KEY ?2",
        (uri.as_str(), key.as_str()),
    )
    .map_err(|error| DbError::Query {
        context: format!(
            "failed to attach the database to export: {}",
            source.display()
        ),
        source: error,
    })?;
    Ok(())
}

/// A `mode=ro` file URI for `path`. Its bytes are percent-encoded, so a path that is not UTF-8
/// still names the file.
fn read_only_uri(path: &Path) -> Result<url::Url> {
    let absolute = std::path::absolute(path).map_err(|source| DbError::Io {
        context: format!(
            "failed to resolve the database to export: {}",
            path.display()
        ),
        source,
    })?;
    let mut uri = url::Url::from_file_path(&absolute).map_err(|()| DbError::Io {
        context: format!("cannot express {} as a file URI", absolute.display()),
        source: std::io::Error::from(std::io::ErrorKind::InvalidInput),
    })?;
    uri.set_query(Some("mode=ro"));
    Ok(uri)
}

/// Checks the source's schema and copies it, both in one read transaction.
fn export_in_one_read(conn: &mut Connection, source: &Path) -> Result<()> {
    let transaction = conn.transaction().map_err(|error| DbError::Query {
        context: "failed to begin the export's read transaction".to_owned(),
        source: error,
    })?;
    require_current_schema(schema_version_in(&transaction, "source")?, source)?;
    transaction
        .execute_batch("SELECT sqlcipher_export('main', 'source');")
        .map_err(|error| DbError::Query {
            context: format!("failed to export the database: {}", source.display()),
            source: error,
        })?;
    transaction.commit().map_err(|error| DbError::Query {
        context: "failed to commit the exported copy".to_owned(),
        source: error,
    })
}

fn rename_into_place(temp: &Path, destination: &Path) -> Result<()> {
    std::fs::rename(temp, destination).map_err(|source| DbError::Io {
        context: format!(
            "failed to rename {} to {}",
            temp.display(),
            destination.display()
        ),
        source,
    })?;
    restrict(destination).inspect_err(|_| discard(destination))
}

fn restrict(path: &Path) -> Result<()> {
    chmod_0600(path).map_err(|source| DbError::Io {
        context: format!("failed to restrict permissions: {}", path.display()),
        source,
    })
}

/// Test support: holding a run once it is under way, so a test acting on it (Cancel, closing a
/// view) does not race the copy.
#[cfg(feature = "test-support")]
pub mod hold {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
    use std::time::Duration;

    /// How long a held run waits for its release before it goes on regardless, long enough for
    /// a loaded machine to reach the release.
    const HOLD_LIMIT: Duration = Duration::from_secs(60);

    #[derive(Default)]
    struct HoldState {
        reached: AtomicBool,
        released: Mutex<bool>,
        wake: Condvar,
    }

    /// The holds in place, by the temporary file of the run they hold. The run happens on a
    /// worker thread the test cannot hand anything to, so the holds are process-wide; keying
    /// them by path keeps tests that run as threads of one process apart.
    static HOLDS: Mutex<Vec<(PathBuf, Arc<HoldState>)>> = Mutex::new(Vec::new());

    fn holds() -> MutexGuard<'static, Vec<(PathBuf, Arc<HoldState>)>> {
        HOLDS.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Holds every [`super::export_database`] run to a destination once it has created its
    /// temporary file and started its connection, before it reads the database, until
    /// [`ExportHold::release`] or the drop. A run held past [`HOLD_LIMIT`] goes on, so a test
    /// that never releases it fails on its own assertions instead of hanging.
    pub struct ExportHold {
        temp: PathBuf,
        state: Arc<HoldState>,
    }

    impl ExportHold {
        pub fn new(destination: &Path) -> Self {
            let temp = super::temp_path(destination);
            let state = Arc::new(HoldState::default());
            holds().push((temp.clone(), state.clone()));
            Self { temp, state }
        }

        /// Whether a run has reached the hold.
        pub fn reached(&self) -> bool {
            self.state.reached.load(Ordering::SeqCst)
        }

        /// Lets a held run, and every later one, go on.
        pub fn release(&self) {
            *self
                .state
                .released
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = true;
            self.state.wake.notify_all();
        }
    }

    impl Drop for ExportHold {
        fn drop(&mut self) {
            self.release();
            holds().retain(|(temp, _)| *temp != self.temp);
        }
    }

    /// Waits at the hold on `temp`, if there is one.
    pub(super) fn pause_if_held(temp: &Path) {
        let Some(state) = holds()
            .iter()
            .find(|(held, _)| held == temp)
            .map(|(_, state)| state.clone())
        else {
            return;
        };
        state.reached.store(true, Ordering::SeqCst);
        let released = state
            .released
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let (_released, _timeout) = state
            .wake
            .wait_timeout_while(released, HOLD_LIMIT, |released| !*released)
            .unwrap_or_else(PoisonError::into_inner);
    }
}
