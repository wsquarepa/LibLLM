//! Fallible work off the foreground: one outcome that carries the work's own error or why the
//! worker did not return, and reads of the open database on a connection of the worker's own.

use std::future::Future;
use std::path::PathBuf;

use adamantine_core::crypto::DerivedKey;
use adamantine_storage::db::Database;
use adamantine_storage::error::DbError;
use gpui::{App, Context, Window};

use super::AppView;
use crate::tokio_bridge;

pub(super) const DATABASE_CLOSED: &str = "The data directory is not open.";

/// Where a worker thread opens its own connection, with the key of an encrypted directory.
pub(super) type DatabaseLocation = (PathBuf, Option<DerivedKey>);

/// Where the one piece of work of a kind under way is kept, and what a request made meanwhile
/// is told.
pub(super) struct WorkSlot<W: 'static> {
    pub(super) running: fn(&mut AppView) -> &mut Option<W>,
    pub(super) busy: &'static str,
}

impl AppView {
    /// Where a worker opens the database the session has open, if it has one open.
    pub(super) fn database_location(&self) -> Option<DatabaseLocation> {
        let directory = self.session.directory()?;
        let key = self.keys().map(|keys| keys.db_key().clone());
        Some((directory.database_path(), key))
    }

    /// Runs `work`, which `asked` names, off the foreground on a connection of its own, then
    /// gives `done` what came of it. The work under way is kept in `slot`, one at a time: a
    /// request equal to the one running is dropped, since the running one answers it, so a
    /// repeated key stores one change and asks one question. Any other request made meanwhile
    /// gets the slot's `busy` at once.
    pub(super) fn request_work<
        W: PartialEq + 'static,
        T: Send + 'static,
        E: Into<anyhow::Error>,
    >(
        &mut self,
        slot: &'static WorkSlot<W>,
        asked: W,
        work: impl FnOnce(&mut Database) -> Result<T, E> + Send + 'static,
        done: impl FnOnce(&mut Self, anyhow::Result<T>, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let running = slot.running;
        if let Some(under_way) = running(self) {
            if *under_way != asked {
                done(self, Err(anyhow::Error::msg(slot.busy)), window, cx);
            }
            return;
        }
        let Some((path, key)) = self.database_location() else {
            done(self, Err(anyhow::Error::msg(DATABASE_CLOSED)), window, cx);
            return;
        };
        *running(self) = Some(asked);
        let working = run_blocking(cx, move || -> anyhow::Result<T> {
            let mut db = Database::open_current(&path, key.as_ref())?;
            work(&mut db).map_err(Into::into)
        });
        cx.spawn_in(window, async move |this, cx| {
            let outcome = working.await;
            this.update_in(cx, |view, window, cx| {
                *running(view) = None;
                done(view, outcome, window, cx);
            })
            .ok();
        })
        .detach();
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
