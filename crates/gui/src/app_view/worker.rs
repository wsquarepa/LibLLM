//! Fallible work off the foreground: one outcome that carries the work's own error or why the
//! worker did not return, and reads of the open database on a connection of the worker's own.

use std::future::Future;
use std::path::PathBuf;

use adamantine_core::crypto::DerivedKey;
use adamantine_storage::db::Database;
use adamantine_storage::error::DbError;
use gpui::App;

use super::AppView;
use crate::tokio_bridge;

/// Where a worker thread opens its own connection, with the key of an encrypted directory.
pub(super) type DatabaseLocation = (PathBuf, Option<DerivedKey>);

impl AppView {
    /// Where a worker opens the database the session has open, if it has one open.
    pub(super) fn database_location(&self) -> Option<DatabaseLocation> {
        let directory = self.session.directory()?;
        let key = self.keys().map(|keys| keys.db_key().clone());
        Some((directory.database_path(), key))
    }
}

/// Runs `work` on the tokio runtime's blocking pool and resolves to its outcome. Fails with the
/// error `work` returned, or with why the worker did not return.
pub(super) fn run_blocking<T, E, F>(
    cx: &App,
    work: F,
) -> impl Future<Output = anyhow::Result<T>> + use<T, E, F>
where
    F: FnOnce() -> Result<T, E> + Send + 'static,
    T: Send + 'static,
    E: Into<anyhow::Error>,
{
    let working = tokio_bridge::spawn_blocking(cx, move || work().map_err(Into::into));
    async move { working.await? }
}

/// Runs `read` through [`run_blocking`] against a connection that only reads the database at
/// `location`. Fails as `run_blocking` does; why the database could not be opened is an `E`, as
/// though `read` had failed to open it.
pub(super) fn read_database<T, E, F>(
    cx: &App,
    (path, key): DatabaseLocation,
    read: F,
) -> impl Future<Output = anyhow::Result<T>> + use<T, E, F>
where
    F: FnOnce(&Database) -> Result<T, E> + Send + 'static,
    T: Send + 'static,
    E: From<DbError> + Into<anyhow::Error>,
{
    run_blocking(cx, move || {
        let db = Database::open_for_reading(&path, key.as_ref())?;
        read(&db)
    })
}
