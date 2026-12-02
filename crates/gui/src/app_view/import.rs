//! The import flow: where a file drop goes, Import… in the Library, the confirmation behind
//! Replace, and the commit behind "Import N". The Import view shows it all in the Library.

use std::path::PathBuf;

use adamantine_app::data_operation::DataOperation;
use adamantine_app::import::{self, CommitError, ImportError, ImportKind, StoredNames};
use adamantine_core::config::BackupConfig;
use adamantine_core::text::error_chain;
use adamantine_storage::db::Database;
use gpui::{
    App, AppContext as _, Context, Entity, ExternalPaths, PathPromptOptions, SharedString, Window,
};
use gpui_component::WindowExt as _;

use super::worker::read_database;
use super::{AppView, Screen, feedback};
use crate::confirm;
use crate::import_view::{CommitItem, ImportView, ImportViewEvent, ItemId};
use crate::library::{Arrival, usage_label};
use crate::tokio_bridge::{self, TokioBridgeError};

/// What the Replace confirmation says: the stored item and the sessions that use it.
fn replace_consequence(kind: ImportKind, name: &str, sessions: usize) -> String {
    let used = usage_label(sessions);
    format!(
        "Replace the {} \"{name}\" with the imported one? {used}. Every field is overwritten, \
         and a backup is taken before the import.",
        kind.to_string().to_lowercase()
    )
}

/// How a commit ended.
enum CommitEnd {
    /// Every row was tried.
    Finished,
    /// Nothing was stored, for this reason.
    Aborted(anyhow::Error),
    /// The commit stopped partway, because its worker did not return.
    Stopped(TokioBridgeError),
}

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

    /// Takes the files dropped on the window: onto the composer they attach, anywhere else they
    /// import, in the Library it opens.
    pub(super) fn files_dropped(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(paths) = self.file_drag.take() else {
            return;
        };
        cx.notify();
        if !self.window_accepts_drop(window, cx) {
            tracing::info!(
                files = paths.paths().len(),
                result = "ignored",
                "app_view.drop"
            );
            return;
        }
        if self.chat.read(cx).file_drag_over_composer() {
            self.chat
                .update(cx, |chat, cx| chat.attach_paths(paths.paths().to_vec(), cx));
            return;
        }
        self.import_files(
            paths.paths().to_vec(),
            None,
            Arrival::FromOutside,
            window,
            cx,
        );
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
            let answer = match chosen.await {
                Ok(Ok(Some(paths))) => Ok(paths),
                Ok(Ok(None)) => return,
                Ok(Err(error)) => Err(error),
                Err(error) => Err(anyhow::Error::new(error)),
            };
            let paths = match answer {
                Ok(paths) => paths,
                Err(error) => {
                    tracing::error!(error = %error_chain(error.as_ref()), "app_view.import_dialog");
                    this.update_in(cx, |_, window, cx| {
                        feedback::failure(
                            "Could not open the file dialog",
                            format!("{error:#}"),
                            window,
                            cx,
                        );
                    })
                    .ok();
                    return;
                }
            };
            this.update_in(cx, |view, window, cx| {
                let arrival = match view.library {
                    Some(_) => Arrival::FromList,
                    None => Arrival::FromOutside,
                };
                view.import_files(paths, Some(kind), arrival, window, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Opens the Library at a new Import view of `paths`, read as `forced` when it is set.
    /// Nothing happens while a data operation runs or the Library shows a commit still running.
    pub(super) fn import_files(
        &mut self,
        paths: Vec<PathBuf>,
        forced: Option<ImportKind>,
        arrival: Arrival,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(running) = self.data_operations.running() {
            tracing::info!(running = %running, result = "ignored", "app_view.import");
            return;
        }
        let Some(location) = self.database_location() else {
            return;
        };
        if self.library.is_none() {
            self.open_library(window, cx);
        }
        let Some(library) = self.library.clone() else {
            return;
        };
        if library.read(cx).import_committing(cx) {
            tracing::info!(result = "ignored", "app_view.import");
            return;
        }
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
                ImportViewEvent::ConfirmReplace { id, kind, name } => {
                    view.confirm_import_replace(
                        import.clone(),
                        *id,
                        *kind,
                        name.clone(),
                        window,
                        cx,
                    );
                }
            },
        ));
        // The open failure has no `ImportError` of its own, so it is shown as it is.
        let themes = self.theme_store.clone();
        let reading = read_database(cx, location, move |db| {
            Ok::<_, anyhow::Error>(StoredNames::read(db, &themes)?)
        });
        let showing = import.downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let stored = reading.await;
            if let Err(error) = &stored {
                tracing::error!(error = %error_chain(error.as_ref()), "app_view.import_names");
            }
            showing
                .update_in(cx, |import, window, cx| {
                    import.show_stored_names(stored, window, cx);
                })
                .ok();
        })
        .detach();
        library.update(cx, |library, cx| {
            library.show_import(import, arrival, window, cx);
        });
    }

    /// Asks before the item `id` of the Import view is set to Replace, naming the stored `kind`
    /// named `name` it would overwrite and how many sessions use it, both read off the
    /// foreground. Focus starts on Cancel, which leaves the item's choice as it was.
    fn confirm_import_replace(
        &mut self,
        import: Entity<ImportView>,
        id: ItemId,
        kind: ImportKind,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(location) = self.database_location() else {
            return;
        };
        let reading = read_database(cx, location, move |db| {
            let stored = import::find_by_name(db, kind, &name)?
                .ok_or(ImportError::ReplacedItemGone { kind, name })?;
            let sessions = import::session_count(db, &stored)?;
            Ok::<_, anyhow::Error>((stored.name().to_owned(), sessions))
        });
        cx.spawn_in(window, async move |_, cx| {
            let read = reading.await;
            cx.update(|window, cx| match read {
                Ok((stored, sessions)) => {
                    tracing::info!(kind = %kind, sessions, "app_view.import_replace");
                    confirm::destructive(
                        "Replace item",
                        replace_consequence(kind, &stored, sessions),
                        "Replace",
                        window,
                        cx,
                        move |window, cx| {
                            import.update(cx, |import, cx| import.confirm_replace(id, window, cx));
                        },
                    );
                }
                Err(error) => {
                    tracing::warn!(error = %error_chain(error.as_ref()), "app_view.import_replace");
                    feedback::failure("Could not choose Replace", format!("{error:#}"), window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Stores the Import view's ready rows as the import data operation on a worker thread,
    /// and shows each row's outcome as it comes. When any row replaces a stored item, a backup is
    /// taken first under the same operation, with the `[backup]` settings `config.toml` holds
    /// now; if it fails, nothing is stored and the view says why.
    fn commit_import(
        &mut self,
        import: Entity<ImportView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some((path, key)), Some(directory)) =
            (self.database_location(), self.session.directory().cloned())
        else {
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
        let replaces = items.iter().filter(|item| item.row.replaces).count();
        tracing::info!(items = items.len(), replaces, "app_view.import_commit");
        // `config.toml` is read only when a backup will be taken, so an unreadable one never
        // blocks an import that replaces nothing.
        let backup = if replaces > 0 {
            match adamantine_config::load() {
                Ok(config) => config.backup,
                Err(error) => {
                    drop(operation);
                    let reason = anyhow::Error::new(error)
                        .context("The backup settings could not be read, so nothing was imported");
                    self.finish_import_commit(import, CommitEnd::Aborted(reason), window, cx);
                    return;
                }
            }
        } else {
            BackupConfig::default()
        };
        let keys = self.keys().cloned();
        let themes = self.theme_store.clone();
        let (ids, rows): (Vec<ItemId>, Vec<_>) = items
            .into_iter()
            .map(|CommitItem { id, row }| (id, row))
            .unzip();
        let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
        let work = tokio_bridge::spawn_blocking(cx, move || {
            let committed = match Database::open(&path, key.as_ref()) {
                Ok(mut db) => import::commit(
                    directory.path(),
                    keys.as_ref(),
                    &backup,
                    &mut db,
                    &themes,
                    rows,
                    |position, stored| {
                        // The view may be gone; the remaining rows are stored all the same.
                        sender.send((ids[position], stored)).ok();
                    },
                )
                .map_err(anyhow::Error::from),
                Err(error) => {
                    Err(anyhow::Error::new(error).context("The database could not be opened"))
                }
            };
            // The operation ends with the work, whether or not anything waits for its outcome.
            drop(operation);
            committed
        });
        cx.spawn_in(window, async move |this, cx| {
            while let Some((id, outcome)) = receiver.recv().await {
                import.update(cx, |import, cx| import.item_committed(id, outcome, cx));
            }
            let end = match work.await {
                Ok(Ok(())) => CommitEnd::Finished,
                Ok(Err(reason)) => CommitEnd::Aborted(reason),
                Err(error) => CommitEnd::Stopped(error),
            };
            this.update_in(cx, |view, window, cx| {
                view.finish_import_commit(import, end, window, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Shows what the commit stored: the Library's lists, the composer's choices and the theme
    /// selects take the new items, a replaced theme that is applied shows at once, and the open
    /// chat's prompt is counted again. When the Library no longer shows the
    /// Import view, because it was closed during the commit, a toast reports the result, or why
    /// the commit was aborted, and reopens it.
    fn finish_import_commit(
        &mut self,
        import: Entity<ImportView>,
        end: CommitEnd,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let aborted = match &end {
            CommitEnd::Aborted(reason) => Some(SharedString::from(format!("{reason:#}"))),
            CommitEnd::Finished | CommitEnd::Stopped(_) => None,
        };
        if let CommitEnd::Aborted(reason) = &end
            && let Some(CommitError::IndexUnavailable(unavailable)) = reason.downcast_ref()
        {
            self.set_backup_index_unavailable(Some(unavailable.clone()), cx);
        }
        import.update(cx, |import, cx| match end {
            CommitEnd::Finished => import.finish_commit(None, cx),
            CommitEnd::Aborted(reason) => {
                tracing::error!(
                    error = %error_chain(reason.as_ref()),
                    result = "aborted",
                    "app_view.import_commit"
                );
                import.abort_commit(&reason, cx);
            }
            CommitEnd::Stopped(error) => {
                tracing::error!(error = %error_chain(&error), "app_view.import_commit");
                import.finish_commit(Some(error), cx);
            }
        });
        let (imported, _, total) = import.read(cx).commit_counts();
        tracing::info!(imported, total, "app_view.import_commit");
        self.reload_themes(window, cx);
        self.apply_theme(window, cx);
        self.publish_roles(cx);
        self.publish_world_book_chip(cx);
        // A replaced persona or world book can be one the open chat's prompt reads.
        self.chat.update(cx, |chat, cx| chat.recount_prompt(cx));
        let library = self.library.clone();
        if let Some(library) = &library {
            self.reload_library_entries(library, cx);
            self.show_library_world_books(library, window, cx);
            self.show_library_themes(library, cx);
        }
        let shown = library.is_some_and(|library| library.read(cx).import_view() == Some(&import));
        if !shown {
            let this = cx.weak_entity();
            let reopen = move |window: &mut Window, cx: &mut App| {
                this.update(cx, |view, cx| {
                    view.reopen_import(import.clone(), window, cx);
                })
                .ok();
            };
            match aborted {
                Some(reason) => feedback::import_aborted(reason, reopen, window, cx),
                None => feedback::import_finished(imported, total, reopen, window, cx),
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
                library.show_import(import, Arrival::FromOutside, window, cx)
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use adamantine_app::import::ImportKind;

    use super::replace_consequence;

    #[test]
    fn a_replace_confirmation_names_the_item_and_the_sessions_that_use_it() {
        let used = |sessions| replace_consequence(ImportKind::WorldBook, "Lore", sessions);
        assert_eq!(
            used(0),
            "Replace the world book \"Lore\" with the imported one? Used by no sessions. Every \
             field is overwritten, and a backup is taken before the import."
        );
        assert!(used(1).contains("? Used by 1 session. "), "{}", used(1));
        assert!(used(2).contains("? Used by 2 sessions. "), "{}", used(2));
    }
}
