//! The import flow: where a file drop goes, Import… in the Library, the confirmation behind
//! Replace, and the commit behind "Import N". The Import view shows it all in the Library.

use std::path::PathBuf;
use std::rc::Rc;

use adamantine_app::data_operation::DataOperation;
use adamantine_app::import::{self, CommitError, ImportError, ImportKind, ReadAs, StoredNames};
use adamantine_app::stored;
use adamantine_app::theme_store::{ThemeStore, same_theme_name};
use adamantine_core::config::BackupConfig;
use adamantine_core::text::error_chain;
use adamantine_storage::ObjectKind;
use adamantine_storage::db::Database;
use anyhow::Context as _;
use gpui::{
    AppContext as _, Context, Div, Entity, ExternalPaths, PathPromptOptions, Stateful, Window,
};
use gpui_component::WindowExt as _;

use super::work::Read;
use super::{AppView, Screen, feedback};
use crate::confirm;
use crate::edit_group::Next;
use crate::import_view::{self, CommitItem, DropAction, ImportView, ImportViewEvent, ItemId};
use crate::library::{Arrival, Library, usage_label};
use crate::tokio_bridge::{self, TokioBridgeError};

/// What the Replace confirmation says: the stored item and the sessions that use it.
fn replace_consequence(kind: ObjectKind, name: &str, sessions: usize) -> String {
    let used = usage_label(sessions);
    format!(
        "Replace the {} \"{name}\" with the imported one? {used}. Every field is overwritten, \
         and a backup is taken before the import.",
        kind_in_sentence(kind)
    )
}

/// `kind` as the question names it: a character as the card that replaces it.
fn kind_in_sentence(kind: ObjectKind) -> String {
    match kind {
        ObjectKind::Character => "character card".to_owned(),
        _ => kind.to_string(),
    }
}

/// What the Replace confirmation says for a custom theme, which no session uses and no backup
/// covers.
fn theme_replace_consequence(name: &str) -> String {
    format!(
        "Replace the theme \"{name}\" with the imported one? Every colour and setting it has is \
         overwritten, and backups do not cover themes."
    )
}

/// The name the custom theme called `name`, ignoring case, is stored under in `themes`.
fn stored_theme_name(themes: &ThemeStore, name: String) -> anyhow::Result<String> {
    themes
        .names()?
        .into_iter()
        .find(|stored| same_theme_name(stored, &name))
        .ok_or_else(|| {
            ImportError::ReplacedItemGone {
                kind: ImportKind::Theme,
                name,
            }
            .into()
        })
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
    /// Whether the window takes files dropped on it now: the layout shows, no data operation runs,
    /// and no dialog is open, since a dialog takes its own drops.
    fn window_accepts_drop(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        matches!(self.screen, Screen::Main)
            && self.data_operations.running().is_none()
            && !window.has_active_dialog(cx)
    }

    /// The overlay that says what a drop does, while files dragged from the platform are over the
    /// window and a drop does anything there. The composer says it itself.
    pub(super) fn drop_overlay(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        if !cx.has_active_drag() {
            self.file_drag = None;
        }
        let action = DropAction::beside_chat(self.file_drag.as_ref()?.paths());
        let chat = self.chat.read(cx);
        let taken = !chat.file_drag_over_composer()
            && (action == DropAction::Import || chat.attachments_enabled())
            && self.window_accepts_drop(window, cx);
        taken.then(|| import_view::drop_overlay(action, cx))
    }

    /// Keeps the files dragged from the platform for the drop.
    pub(super) fn file_dragged(&mut self, paths: ExternalPaths, cx: &mut Context<Self>) {
        if self.file_drag.as_ref() != Some(&paths) {
            self.file_drag = Some(paths);
            cx.notify();
        }
    }

    /// Takes the files dropped on the window: onto the composer they attach, and anywhere else
    /// [`DropAction::beside_chat`] says whether they import, in the Library it opens, or attach.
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
        let paths = paths.paths().to_vec();
        let action = if self.chat.read(cx).file_drag_over_composer() {
            DropAction::Attach
        } else {
            DropAction::beside_chat(&paths)
        };
        match action {
            DropAction::Attach => self
                .chat
                .update(cx, |chat, cx| chat.attach_paths(paths, cx)),
            DropAction::Import => self.import_files(paths, None, Arrival::Outside, window, cx),
        }
    }

    /// Asks for files with the platform's dialog and imports them, opened from the list of
    /// `list` when there is one.
    pub(super) fn choose_import_files(
        &mut self,
        list: Option<ImportKind>,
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
            let import: Next = Rc::new(move |view, window, cx| {
                let arrival = match view.library() {
                    Some(_) => Arrival::List,
                    None => Arrival::Outside,
                };
                view.import_files(paths.clone(), list, arrival, window, cx);
            });
            this.update_in(cx, |view, window, cx| {
                view.after_edit_group(import, window, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Opens the Library at a new Import view of `paths`, each read as what it holds, or as
    /// `list`, the kind of the list they were opened from, where its content does not say.
    /// Nothing happens while a data operation runs or the Library shows a commit still running.
    pub(super) fn import_files(
        &mut self,
        paths: Vec<PathBuf>,
        list: Option<ImportKind>,
        arrival: Arrival,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(running) = self.data_operations.running() {
            tracing::info!(running = %running, result = "ignored", "app_view.import");
            return;
        }
        if self.session.open.is_none() {
            return;
        }
        if self
            .library()
            .is_some_and(|library| library.read(cx).import_committing(cx))
        {
            tracing::info!(result = "ignored", "app_view.import");
            return;
        }
        tracing::info!(
            files = paths.len(),
            from_list = list.is_some(),
            "app_view.import"
        );
        let operations = self.data_operations.clone();
        let read_as = list.map_or(ReadAs::Detected, ReadAs::DetectedOr);
        let import = cx.new(|cx| ImportView::new(paths, read_as, operations, window, cx));
        cx.subscribe_in(
            &import,
            window,
            |view, import, event: &ImportViewEvent, window, cx| match event {
                ImportViewEvent::Commit => view.commit_import(import.clone(), window, cx),
                ImportViewEvent::ConfirmReplace { id, kind, name } => {
                    view.confirm_import_replace(import.clone(), *id, *kind, name.clone(), cx);
                }
                ImportViewEvent::Done => {
                    if let Some(library) = view.library().cloned() {
                        library.update(cx, |library, cx| library.dismiss_import(window, cx));
                    }
                }
            },
        )
        .detach();
        // The open failure has no `ImportError` of its own, so it is shown as it is.
        let themes = self.theme_store.clone();
        let showing = import.downgrade();
        self.read(
            Read::ImportNames,
            move |db| Ok::<_, anyhow::Error>(StoredNames::read(db, &themes)?),
            move |_, stored, window, cx| {
                if let Err(error) = &stored {
                    tracing::error!(error = %error_chain(error.as_ref()), "app_view.import_names");
                }
                showing
                    .update(cx, |import, cx| {
                        import.show_stored_names(stored, window, cx)
                    })
                    .ok();
            },
            cx,
        );
        self.show_import(import, arrival, window, cx);
    }

    /// Asks before the item `id` of the Import view is set to Replace, naming the stored `kind`
    /// named `name` it would overwrite and, for a kind in the database, how many sessions use
    /// it, both read off the foreground. Focus starts on Cancel, which leaves the item's choice as
    /// it was.
    fn confirm_import_replace(
        &mut self,
        import: Entity<ImportView>,
        id: ItemId,
        kind: ImportKind,
        name: String,
        cx: &mut Context<Self>,
    ) {
        let asked = name.clone();
        let ImportKind::Object(object) = kind else {
            let themes = self.theme_store.clone();
            self.read_files(
                Read::ImportReplacement,
                move || {
                    stored_theme_name(&themes, name)
                        .map(|stored| theme_replace_consequence(&stored))
                },
                move |_, read, window, cx| {
                    ask_import_replace(import, id, kind, asked, read, window, cx);
                },
                cx,
            );
            return;
        };
        if self.session.open.is_none() {
            return;
        }
        self.read(
            Read::ImportReplacement,
            move |db| {
                let replaced = import::replaced_object(db, object, &name)?;
                let sessions = stored::session_count(db, &replaced.id).with_context(|| {
                    format!(
                        "failed to count the sessions that use the {kind} \"{}\"",
                        replaced.name
                    )
                })?;
                tracing::info!(kind = %kind, sessions, "app_view.import_replace");
                Ok::<_, anyhow::Error>(replace_consequence(object, &replaced.name, sessions))
            },
            move |_, read, window, cx| {
                ask_import_replace(import, id, kind, asked, read, window, cx);
            },
            cx,
        );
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
        let keys = self.keys().cloned();
        let themes = self.theme_store.clone();
        let (ids, rows): (Vec<ItemId>, Vec<_>) = items
            .into_iter()
            .map(|CommitItem { id, row }| (id, row))
            .unzip();
        let config_path = self.config_path(cx);
        let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
        let commit = move || -> anyhow::Result<()> {
            // `config.toml` is read only when a backup will be taken, so an unreadable one never
            // blocks an import that replaces nothing.
            let backup = if replaces > 0 {
                adamantine_config::load_at(&config_path)
                    .context("The backup settings could not be read, so nothing was imported")?
                    .backup
            } else {
                BackupConfig::default()
            };
            let mut db =
                Database::open(&path, key.as_ref()).context("The database could not be opened")?;
            import::commit(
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
            )?;
            Ok(())
        };
        let work = tokio_bridge::spawn_blocking(cx, move || {
            let committed = commit();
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
    /// selects take the new items, a replaced theme that is applied shows as soon as the themes
    /// folder is read again off the foreground, and the open chat's prompt is counted again. When the Library no longer shows the Import view, because
    /// it was closed during the commit, a toast reports the result, or why the commit was
    /// aborted, and reopens it.
    fn finish_import_commit(
        &mut self,
        import: Entity<ImportView>,
        end: CommitEnd,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let aborted = match &end {
            CommitEnd::Aborted(reason) => Some(format!("{reason:#}")),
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
        let tally = import.read(cx).tally();
        tracing::info!(
            imported = tally.imported,
            total = tally.total(),
            "app_view.import_commit"
        );
        self.reload_themes(cx);
        // This lists again what the composer's chips offer, too.
        self.relist_sessions(cx);
        if import.read(cx).stored_a_preset() {
            self.reread_presets(cx);
        }
        // A replaced persona or World book can be one the open chat's prompt reads.
        self.chat.update(cx, |chat, cx| chat.recount_prompt(cx));
        self.relist_after_import(cx);
        let shown = self
            .library()
            .is_some_and(|library| library.read(cx).import_view() == Some(&import));
        if !shown {
            let ended = match aborted {
                Some(reason) => Err(reason),
                None => import.read(cx).result(),
            };
            let reopen = move |view: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                view.show_import(import.clone(), Arrival::Outside, window, cx);
            };
            feedback::import_ended(ended, reopen, window, cx);
        }
    }

    /// Shows `import` in the Library: at once in an open one, where choosing another section would
    /// drop an import that still waits, or else in one opened for it.
    fn show_import(
        &mut self,
        import: Entity<ImportView>,
        arrival: Arrival,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let show = move |library: &mut Library, window: &mut Window, cx: &mut Context<Library>| {
            library.show_import(import, arrival, window, cx);
        };
        match self.library().cloned() {
            Some(library) => library.update(cx, |library, cx| show(library, window, cx)),
            None => self.open_library(show, cx),
        }
    }
}

/// Asks the Replace confirmation whose consequence `read` holds, and sets the item `id` of
/// `import` to Replace once it is confirmed, if it is still the `kind` named `name` the question
/// was about. A failed read is shown instead of the question.
fn ask_import_replace(
    import: Entity<ImportView>,
    id: ItemId,
    kind: ImportKind,
    name: String,
    read: anyhow::Result<String>,
    window: &mut Window,
    cx: &mut Context<AppView>,
) {
    match read {
        Ok(consequence) => confirm::destructive(
            "Replace item",
            consequence,
            "Replace",
            window,
            cx,
            move |window, cx| {
                import.update(cx, |import, cx| {
                    import.confirm_replace(id, kind, &name, window, cx);
                });
            },
        ),
        Err(error) => {
            tracing::warn!(kind = %kind, error = %error_chain(error.as_ref()), "app_view.import_replace");
            feedback::failure("Could not choose Replace", format!("{error:#}"), window, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use adamantine_storage::ObjectKind;

    use super::replace_consequence;

    #[test]
    fn a_replace_confirmation_names_the_item_and_the_sessions_that_use_it() {
        let used = |sessions| replace_consequence(ObjectKind::Worldbook, "Lore", sessions);
        assert_eq!(
            used(0),
            "Replace the World book \"Lore\" with the imported one? Used by no sessions. Every \
             field is overwritten, and a backup is taken before the import."
        );
        assert!(used(1).contains("? Used by 1 session. "), "{}", used(1));
        assert!(used(2).contains("? Used by 2 sessions. "), "{}", used(2));
    }
}
