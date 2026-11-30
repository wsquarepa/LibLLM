//! The import flow: where a file drop goes, Import… in the Library, and the commit behind
//! "Import N". The Import view shows it all in the Library.

use std::path::PathBuf;

use adamantine_app::data_dir::Database;
use adamantine_app::data_operation::DataOperation;
use adamantine_app::import::{self, ImportKind, StoredNames};
use gpui::{AppContext as _, Context, Entity, ExternalPaths, PathPromptOptions, Window};
use gpui_component::WindowExt as _;

use super::{AppView, Screen, feedback};
use crate::import_view::{CommitItem, ImportView, ImportViewEvent};
use crate::tokio_bridge;

impl AppView {
    /// Whether files dropped on the window outside the composer import now: the layout shows,
    /// no data operation runs, and no dialog is open, since a dialog takes its own drops.
    fn window_accepts_drop(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        matches!(self.screen, Screen::Main)
            && self.data_operations.running().is_none()
            && !window.has_active_dialog(cx)
    }

    /// Whether the "Drop to import" overlay covers the window: files dragged from the platform
    /// are over it, outside the composer, and a drop there would import them.
    pub(super) fn shows_drop_overlay(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !cx.has_active_drag() {
            self.file_drag = None;
        }
        self.file_drag.is_some()
            && !self.chat.read(cx).file_drag_over_composer()
            && self.window_accepts_drop(window, cx)
    }

    /// Keeps the files dragged from the platform for the drop.
    pub(super) fn file_dragged(&mut self, paths: ExternalPaths, cx: &mut Context<Self>) {
        if self.file_drag.as_ref() != Some(&paths) {
            self.file_drag = Some(paths);
            cx.notify();
        }
    }

    /// Imports files dropped on the window outside the composer, in the Library it opens. A
    /// drop on the composer attaches instead, so it imports nothing.
    pub(super) fn files_dropped(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(paths) = self.file_drag.take() else {
            return;
        };
        cx.notify();
        if self.chat.read(cx).file_drag_over_composer() || !self.window_accepts_drop(window, cx) {
            tracing::info!(
                files = paths.paths().len(),
                result = "ignored",
                "app_view.drop"
            );
            return;
        }
        self.import_files(paths.paths().to_vec(), None, true, window, cx);
    }

    /// Asks for files with the platform's dialog and imports them as `kind`, which is never
    /// detected again.
    pub(super) fn choose_import_files(
        &mut self,
        kind: ImportKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Import".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let paths = match chosen.await {
                Ok(Ok(Some(paths))) => paths,
                Ok(Ok(None)) => return,
                Ok(Err(error)) => {
                    tracing::error!(error = %error, "app_view.import_dialog");
                    return;
                }
                Err(error) => {
                    tracing::error!(error = %error, "app_view.import_dialog");
                    return;
                }
            };
            this.update_in(cx, |view, window, cx| {
                let from_outside = view.library.is_none();
                view.import_files(paths, Some(kind), from_outside, window, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Opens the Library at a new Import view of `paths`, read as `forced` when it is set.
    /// Nothing happens while a data operation runs.
    pub(super) fn import_files(
        &mut self,
        paths: Vec<PathBuf>,
        forced: Option<ImportKind>,
        from_outside: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(running) = self.data_operations.running() {
            tracing::info!(running = %running, result = "ignored", "app_view.import");
            return;
        }
        let Some((path, key)) = self.database_location() else {
            return;
        };
        if self.library.is_none() {
            self.open_library(window, cx);
        }
        let Some(library) = self.library.clone() else {
            return;
        };
        tracing::info!(
            files = paths.len(),
            forced = forced.is_some(),
            "app_view.import"
        );
        let operations = self.data_operations.clone();
        let import = cx.new(|cx| ImportView::new(paths, forced, operations, window, cx));
        self._import_subscription = Some(cx.subscribe_in(
            &import,
            window,
            |view, import, event: &ImportViewEvent, window, cx| match event {
                ImportViewEvent::Commit => view.commit_import(import.clone(), window, cx),
            },
        ));
        let reading = tokio_bridge::spawn_blocking(cx, move || {
            let db = Database::open_for_reading(&path, key.as_ref()).map_err(|e| e.to_string())?;
            StoredNames::read(&db).map_err(|error| error.to_string())
        });
        let showing = import.downgrade();
        cx.spawn(async move |_, cx| {
            let stored = reading
                .await
                .map_err(|error| error.to_string())
                .and_then(|stored| stored);
            if let Err(error) = &stored {
                tracing::error!(error = %error, "app_view.import_names");
            }
            showing
                .update(cx, |import, cx| import.show_stored_names(stored, cx))
                .ok();
        })
        .detach();
        library.update(cx, |library, cx| {
            library.show_import(import, from_outside, window, cx);
        });
    }

    /// Stores the Import view's ready rows as the import data operation, each in its own
    /// transaction on a worker thread, and shows each row's outcome as it comes.
    fn commit_import(
        &mut self,
        import: Entity<ImportView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((path, key)) = self.database_location() else {
            return;
        };
        let operation = match self.data_operations.begin(DataOperation::ImportCommit) {
            Ok(operation) => operation,
            Err(busy) => {
                tracing::info!(running = %busy.running, result = "refused", "app_view.import_commit");
                import.update(cx, |import, cx| import.refuse_commit(busy.to_string(), cx));
                return;
            }
        };
        let items = import.update(cx, |import, cx| import.begin_commit(cx));
        if items.is_empty() {
            return;
        }
        tracing::info!(items = items.len(), "app_view.import_commit");
        let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
        let work = tokio_bridge::spawn_blocking(cx, move || {
            let outcome = Database::open(&path, key.as_ref()).map(|db| {
                for CommitItem { id, item } in items {
                    let stored = import::insert(&db, &item);
                    tracing::debug!(kind = %item.kind(), result = if stored.is_ok() { "ok" } else { "error" }, "app_view.import_item");
                    // The view may be gone; the remaining rows are stored all the same.
                    sender
                        .send((id, stored.map(|_| ()).map_err(|error| error.to_string())))
                        .ok();
                }
            });
            // The operation ends with the work, whether or not anything waits for its outcome.
            drop(operation);
            outcome.map_err(|error| format!("The database could not be opened: {error}"))
        });
        cx.spawn_in(window, async move |this, cx| {
            while let Some((id, outcome)) = receiver.recv().await {
                import.update(cx, |import, cx| import.item_committed(id, outcome, cx));
            }
            let stopped = match work.await {
                Ok(outcome) => outcome.err(),
                Err(error) => Some(error.to_string()),
            };
            this.update_in(cx, |view, window, cx| {
                view.finish_import_commit(import, stopped, window, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Shows what the commit stored: the Library's lists and the composer's choices take the new
    /// items. When the Library no longer shows the Import view, because it was closed during the
    /// commit, a toast reports the result and reopens it.
    fn finish_import_commit(
        &mut self,
        import: Entity<ImportView>,
        stopped: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(error) = &stopped {
            tracing::error!(error = %error, "app_view.import_commit");
        }
        import.update(cx, |import, cx| import.finish_commit(stopped, cx));
        let (imported, _, total) = import.read(cx).commit_counts();
        tracing::info!(imported, total, "app_view.import_commit");
        self.publish_roles(cx);
        let library = self.library.clone();
        if let Some(library) = &library {
            self.reload_library_entries(library, cx);
        }
        let shown = library.is_some_and(|library| library.read(cx).import_view() == Some(&import));
        if !shown {
            {
                let this = cx.weak_entity();
                feedback::import_finished(
                    imported,
                    total,
                    move |window, cx| {
                        this.update(cx, |view, cx| {
                            view.reopen_import(import.clone(), window, cx);
                        })
                        .ok();
                    },
                    window,
                    cx,
                );
            }
        }
    }

    /// Opens the Library at the Import view of a finished commit.
    fn reopen_import(
        &mut self,
        import: Entity<ImportView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.library.is_none() {
            self.open_library(window, cx);
        }
        if let Some(library) = self.library.clone() {
            library.update(cx, |library, cx| {
                library.show_import(import, true, window, cx)
            });
        }
    }
}
