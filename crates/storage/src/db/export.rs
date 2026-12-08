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
/// Create it before the run and pass it in. A cancel at any moment before the copy is renamed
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
/// - [`DbError::ExportOntoSource`] when `destination` names `source` or its `-wal` or `-shm`
///   file, before anything is written;
/// - [`DbError::ExportCancelled`] when `cancel` was cancelled;
/// - [`DbError::SchemaOutdated`] when the source's schema is older than this build's, before
///   anything is copied;
/// - [`DbError::Query`] when the source cannot be attached (missing file, wrong key) or read, or
///   the copy cannot be written;
/// - [`DbError::Io`] when a file cannot be removed, restricted or renamed.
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

/// Refuses a `destination` whose directory entry is that of `source` or of its WAL files.
///
/// Paths are compared by their canonical folder and their file name, which is the entry the
/// rename replaces, and the name without ASCII case, since the file systems of Windows and macOS
/// ignore it by default; on a case-sensitive one this also refuses a name differing from the
/// database's only in case, in the database's own folder. A path whose folder does not resolve
/// names no existing file, so it cannot be the source, and the run reports its own error for it.
fn refuse_source_as_destination(source: &Path, destination: &Path) -> Result<()> {
    let (Some((source_folder, source_name)), Some((folder, name))) =
        (resolved_entry(source), resolved_entry(destination))
    else {
        return Ok(());
    };
    let names_source = folder == source_folder
        && SOURCE_FILE_SUFFIXES.iter().any(|suffix| {
            let mut file = source_name.clone();
            file.push(suffix);
            file.to_string_lossy()
                .eq_ignore_ascii_case(&name.to_string_lossy())
        });
    if names_source {
        return Err(DbError::ExportOntoSource {
            destination: destination.to_path_buf(),
        });
    }
    Ok(())
}

/// The canonical folder of `path` and its file name, when the folder resolves.
fn resolved_entry(path: &Path) -> Option<(PathBuf, OsString)> {
    let name = path.file_name()?.to_os_string();
    let folder = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    Some((folder.canonicalize().ok()?, name))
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
    let copied =
        attach_source(&conn, source, key).and_then(|()| export_in_one_read(&mut conn, source));
    match copied {
        Err(_) if cancel.is_cancelled() => Err(DbError::ExportCancelled),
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
