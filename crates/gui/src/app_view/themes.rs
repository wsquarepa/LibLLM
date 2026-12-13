//! Theme operations for the Library and their effect on the active appearance.

use std::convert::Infallible;
use std::fs;
use std::path::{Path, PathBuf};

use adamantine_app::export_file::{ExportFile, WriteMode};
use adamantine_app::theme_store::{
    LeftoverThemeFile, ThemeChanges, ThemeListing, ThemeStore, ThemeStoreError, ThemeWatchError,
    ThemeWriteError, same_theme_name,
};
use adamantine_config::ConfigError;
use adamantine_core::character::slugify;
use adamantine_core::config::{AppearanceConfig, RESERVED_THEME_NAMES, ThemeChoice};
use adamantine_core::text::error_chain;
use anyhow::Context as _;
use gpui::{Context, Entity, Window};

use super::export::report_export_failure;
use super::library::LibraryStart;
use super::work::{Exported, Read};
use super::{AppView, feedback};
use crate::confirm::{self, Reported};
use crate::library::{
    Arrival, EditorId, Library, ThemeDraft, ThemeDraftRequest, ThemeEditorStart, ThemeRequest,
};
use crate::settings_modal::Section;
use crate::theme::{self, ThemeSource};

const THEME_EXPORT_FAILED: &str = "Could not export the theme";

/// A change to the themes folder, with everything it stores.
#[derive(PartialEq)]
enum ThemeWrite {
    Save(EditorId, Box<ThemeDraft>),
    Delete(PathBuf),
}

/// A theme draft whose save was asked for.
struct SavingTheme {
    library: Entity<Library>,
    /// The editor of `library` that asked.
    editor: EditorId,
    /// The name the save stores it under.
    name: String,
}

/// The themes folder as read, or why it could not be.
type Listed = Result<ThemeListing, ThemeStoreError>;

#[derive(Debug, thiserror::Error)]
enum ThemeDeletionError {
    #[error("could not reset the configured themes")]
    Config(#[from] ConfigError),
    #[error(transparent)]
    Delete(anyhow::Error),
    #[error("The theme settings could not be restored after deletion failed: {}", error_chain(.rollback))]
    Rollback {
        #[source]
        deletion: anyhow::Error,
        rollback: ConfigError,
    },
}

/// Why a theme draft was not saved.
#[derive(Debug, thiserror::Error)]
enum ThemeSaveError {
    #[error("could not point the theme settings at the new name")]
    Config(#[from] ConfigError),
    #[error(transparent)]
    Write(anyhow::Error),
    #[error("The theme settings could not be restored after the save failed: {}", error_chain(.rollback))]
    Rollback {
        #[source]
        save: anyhow::Error,
        rollback: ConfigError,
    },
}

impl AppView {
    pub(super) fn open_themes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_library(window, cx);
        if let Some(library) = self.library.clone()
            && !library.update(cx, |library, cx| library.browse_themes(window, cx))
        {
            feedback::failure(
                "Could not open Themes",
                "The Library has an editor or an import open. Close it to open Themes.",
                window,
                cx,
            );
        }
    }

    /// Reads the themes folder again off the foreground and shows it each time `changes`
    /// reports a change, so a theme file added, edited or removed outside the app shows without
    /// a restart. A read that a newer one replaced loses nothing, since the newer began after the
    /// change. A folder that cannot be watched is logged, and is then read again only after the
    /// app's own writes.
    pub(super) fn watch_themes(
        &mut self,
        changes: Result<ThemeChanges, ThemeWatchError>,
        cx: &mut Context<Self>,
    ) {
        let mut changes = match changes {
            Ok(changes) => changes,
            Err(error) => {
                tracing::warn!(error = %error_chain(&error), "theme.watch");
                return;
            }
        };
        self.theme_watch = Some(cx.spawn(async move |view, cx| {
            while changes.changed().await {
                if view.update(cx, |view, cx| view.reload_themes(cx)).is_err() {
                    return;
                }
            }
        }));
    }

    /// Reads the themes folder again off the foreground and shows it through
    /// [`Self::show_listed_themes`].
    pub(super) fn reload_themes(&mut self, cx: &mut Context<Self>) {
        let store = self.theme_store.clone();
        self.read_files(
            Read::Themes,
            move || Ok::<_, Infallible>(store.list()),
            |view, listing, window, cx| match listing {
                Ok(listing) => view.show_listed_themes(listing, window, cx),
                Err(error) => tracing::error!(error = %error_chain(error.as_ref()), "theme.list"),
            },
            cx,
        );
    }

    /// Changes the themes folder with `write` as `asked`, then gives `done` its outcome and the
    /// folder as the write left it, for [`Self::show_written_themes`].
    fn write_themes<T: Send + 'static, E: Into<anyhow::Error>>(
        &mut self,
        asked: ThemeWrite,
        write: impl FnOnce(&ThemeStore) -> Result<T, E> + Send + 'static,
        done: impl FnOnce(&mut Self, anyhow::Result<T>, Option<Listed>, &mut Window, &mut Context<Self>)
        + 'static,
        cx: &mut Context<Self>,
    ) {
        let store = self.theme_store.clone();
        self.write_files(
            asked,
            move || {
                let written = write(&store).map_err(Into::into);
                Ok::<_, Infallible>((written, store.list()))
            },
            move |view, outcome, window, cx| match outcome {
                Ok((written, listing)) => done(view, written, Some(listing), window, cx),
                Err(error) => done(view, Err(error), None, window, cx),
            },
            cx,
        );
    }

    /// Shows `listing`, the themes folder as a write left it, at once, so that what follows the
    /// write finds the new list, and reads the folder again in place of a read under way, which
    /// may be older than the write.
    fn show_written_themes(
        &mut self,
        listing: Option<Listed>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(listing) = listing {
            self.show_listed_themes(listing, window, cx);
        }
        self.reload_themes(cx);
    }

    /// Shows `listing`, the themes folder as just read, wherever themes appear:
    ///
    /// - It applies the configured theme again. When the shown theme's file has turned invalid,
    ///   its last valid version stays on screen; when the file is gone, the window falls back
    ///   as at startup, with the toast [`Self::apply_theme`] raises.
    /// - It updates the Appearance selects and the Library's list of themes, if they are open.
    /// - It raises the "could not be loaded" toast again whenever the number of invalid files
    ///   changes, so the toast shows the new count, and withdraws it once none is left. An
    ///   unchanged count leaves the toast as it is, so a dismissed one stays dismissed.
    fn show_listed_themes(&mut self, listing: Listed, window: &mut Window, cx: &mut Context<Self>) {
        let previous = std::mem::take(&mut self.themes);
        let previous_invalid = previous.invalid().len();
        self.themes = theme::load_custom(listing, cx);
        self.themes
            .keep_last_valid(previous, self.settings.appearance());
        let invalid = self.themes.invalid();
        if invalid.len() != previous_invalid {
            if invalid.is_empty() {
                feedback::withdraw_themes_not_loaded(window, cx);
            } else {
                feedback::themes_not_loaded(invalid, window, cx);
            }
        }
        self.apply_theme(window, cx);
        if let Some(modal) = self.settings_modal().cloned() {
            self.publish_themes(&modal, window, cx);
        }
        if let Some(library) = self.library.clone() {
            self.show_library_themes(&library, cx);
        }
    }

    pub(super) fn show_library_themes(&self, library: &Entity<Library>, cx: &mut Context<Self>) {
        let themes = self.themes.previews(cx).collect();
        library.update(cx, |library, cx| {
            library.show_themes(
                themes,
                self.themes.invalid(),
                self.themes.contents(),
                self.settings.appearance(),
                cx,
            );
        });
    }

    pub(super) fn library_theme_request(
        &mut self,
        request: &ThemeRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match request {
            ThemeRequest::Export { name, source } => {
                self.export_theme(name.clone(), source.clone(), cx);
            }
            // Revealing the file opens its parent, the themes folder, on each platform.
            ThemeRequest::ShowInFolder(path) => feedback::reveal(path, cx),
            ThemeRequest::Delete { path, name } => {
                self.confirm_theme_deletion(path, name.as_deref(), window, cx);
            }
        }
    }

    pub(super) fn theme_draft_request(
        &mut self,
        library: &Entity<Library>,
        request: &ThemeDraftRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match request {
            ThemeDraftRequest::Preview(draft) => {
                self.theme_preview = Some(draft.clone());
                self.apply_theme(window, cx);
            }
            ThemeDraftRequest::EndPreview => self.end_theme_preview(window, cx),
            ThemeDraftRequest::Save(editor, draft) => {
                self.save_theme(library, *editor, draft, window, cx);
            }
        }
    }

    /// Shows the configured theme again in place of the theme editor's draft, if the window
    /// shows one.
    pub(super) fn end_theme_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.theme_preview.take().is_some() {
            self.apply_theme(window, cx);
        }
    }

    /// Opens the editor of the custom theme the Appearance select shows, or of a copy of the
    /// built-in it shows when it shows none, in place of Settings, which finishing the editor
    /// opens again. The editor opens in the theme's own mode.
    pub(super) fn edit_theme_from_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let choice = self.theme_choice();
        let custom = choice.custom_name().and_then(|chosen| {
            self.themes
                .names()
                .into_iter()
                .find(|name| same_theme_name(name, chosen))
        });
        let start = match custom {
            Some(name) => ThemeEditorStart::Edit(name),
            None => ThemeEditorStart::Duplicate(theme::built_in_name_for(choice, window, cx)),
        };
        self.open_library_for_settings(
            LibraryStart::Theme(start, Arrival::Settings(Section::Appearance)),
            window,
            cx,
        );
    }

    /// Stores `draft`, a new theme or an edit of a stored one, off the foreground, and shows the
    /// themes folder as it leaves it. A rename points every Appearance slot that named the theme
    /// at its new name first, so a failed write can put them back. The editor stays open, its
    /// notice held back, until the folder read after the save is shown, and then closes.
    fn save_theme(
        &mut self,
        library: &Entity<Library>,
        editor: EditorId,
        draft: &ThemeDraft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let saving = SavingTheme {
            library: library.clone(),
            editor,
            name: draft.edit.name.clone(),
        };
        let moved = match self.move_renamed_theme_choice(draft) {
            Ok(moved) => moved,
            Err(error) => {
                self.theme_save_failed(&saving, error.into(), window, cx);
                return;
            }
        };
        let draft = draft.clone();
        self.write_themes(
            ThemeWrite::Save(editor, Box::new(draft.clone())),
            move |store| write_theme(store, draft),
            move |view, written, listing, window, cx| match written {
                Ok(leftover) => view.theme_written(&saving, leftover, listing, window, cx),
                Err(error) => {
                    let error = match moved.map(|before| view.settings.save_appearance(before)) {
                        Some(Err(rollback)) => ThemeSaveError::Rollback {
                            save: error,
                            rollback,
                        },
                        None | Some(Ok(())) => ThemeSaveError::Write(error),
                    };
                    view.theme_not_written(&saving, error, listing, window, cx);
                }
            },
            cx,
        );
    }

    /// Points the Appearance theme at the draft's new name, when it chooses the draft's stored
    /// theme and the draft renames it. Returns the appearance as it was, to put back should the
    /// save fail, when the choice moved. A new name no choice can hold is left for the store to
    /// refuse.
    fn move_renamed_theme_choice(
        &mut self,
        draft: &ThemeDraft,
    ) -> Result<Option<AppearanceConfig>, ConfigError> {
        let Some(stored) = &draft.stored else {
            return Ok(None);
        };
        let name = &draft.edit.name;
        let renames_chosen = *name != stored.name
            && self
                .theme_choice()
                .custom_name()
                .is_some_and(|chosen| same_theme_name(chosen, &stored.name));
        let Ok(renamed @ ThemeChoice::Custom(_)) = ThemeChoice::try_from(name.clone()) else {
            return Ok(None);
        };
        if !renames_chosen {
            return Ok(None);
        }
        let before = self.settings.appearance().clone();
        let mut after = before.clone();
        after.theme = renamed;
        self.settings.save_appearance(after)?;
        Ok(Some(before))
    }

    /// Shows `listing`, the themes folder with the draft `saving` stored in it, and closes its
    /// editor. `leftover` is the old file of a renamed theme that could not be removed.
    fn theme_written(
        &mut self,
        saving: &SavingTheme,
        leftover: Option<LeftoverThemeFile>,
        listing: Option<Listed>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_written_themes(listing, window, cx);
        // The preview ends with the editor; the window shows the configured theme, which now
        // reads the saved file.
        let SavingTheme {
            library,
            editor,
            name,
        } = saving;
        if library.read(cx).holds_editor(*editor) {
            self.theme_preview = None;
        }
        library.update(cx, |library, cx| {
            library.theme_saved(*editor, name, window, cx);
        });
        self.apply_theme(window, cx);
        if let Some(LeftoverThemeFile { path, error }) = leftover {
            tracing::warn!(
                name = %name,
                path = %path.display(),
                error = %error_chain(&error),
                "theme.save.leftover"
            );
            feedback::theme_file_left_over(path, window, cx);
        }
    }

    /// Says in the editor why the draft `saving` was not stored, with the choice its save moved
    /// put back. A save refused because the file changed under the draft shows the editor's
    /// notice about what the file holds now, as `listing` has it.
    fn theme_not_written(
        &mut self,
        saving: &SavingTheme,
        error: ThemeSaveError,
        listing: Option<Listed>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match &error {
            ThemeSaveError::Write(cause)
                if matches!(cause.downcast_ref(), Some(ThemeWriteError::Changed { .. })) =>
            {
                tracing::info!(name = %saving.name, error = %error_chain(&error), "theme.save");
                self.show_written_themes(listing, window, cx);
                let reason = error_chain(&error);
                saving.library.update(cx, |library, cx| {
                    library.theme_file_changed(saving.editor, reason, window, cx);
                });
                return;
            }
            ThemeSaveError::Rollback { .. } => self.show_written_themes(listing, window, cx),
            ThemeSaveError::Write(_) | ThemeSaveError::Config(_) => {}
        }
        self.theme_save_failed(saving, error, window, cx);
    }

    fn theme_save_failed(
        &self,
        saving: &SavingTheme,
        error: ThemeSaveError,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        tracing::warn!(name = %saving.name, error = %error_chain(&error), "theme.save");
        saving.library.update(cx, |library, cx| {
            library.draft_save_failed(saving.editor, error_chain(&error), window, cx);
        });
    }

    fn confirm_theme_deletion(
        &self,
        path: &Path,
        name: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let built_ins = RESERVED_THEME_NAMES;
        let resets = name.is_some_and(|name| {
            !built_ins
                .iter()
                .any(|built_in| same_theme_name(built_in, name))
                && self
                    .theme_choice()
                    .custom_name()
                    .is_some_and(|chosen| same_theme_name(chosen, name))
        });
        let file = path
            .file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy();
        let mut body = format!("Delete the theme {:?}?", name.unwrap_or(&file));
        if resets {
            body.push_str(" The theme setting will reset to Default.");
        }
        body.push_str(" This cannot be undone.");
        let path = path.to_owned();
        let view = cx.weak_entity();
        confirm::destructive_reported(
            "Delete theme",
            body,
            "Delete theme",
            window,
            cx,
            move |reported, window, cx| {
                view.update(cx, |view, cx| {
                    view.finish_theme_deletion(&path, resets, reported, window, cx)
                })
                .ok();
            },
        );
    }

    /// Resets the theme choice to Default when `resets`, then deletes the theme's file at `path`
    /// off the foreground, putting the choice back should that fail.
    fn finish_theme_deletion(
        &mut self,
        path: &Path,
        resets: bool,
        reported: Reported,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let before = self.settings.appearance().clone();
        if resets {
            let mut after = before.clone();
            after.theme = ThemeChoice::Default;
            if let Err(error) = self.settings.save_appearance(after) {
                self.theme_not_deleted(
                    path,
                    &ThemeDeletionError::Config(error),
                    &reported,
                    window,
                    cx,
                );
                return;
            }
        }
        let path = path.to_owned();
        let target = path.clone();
        self.write_themes(
            ThemeWrite::Delete(path.clone()),
            move |store| store.delete(&target),
            move |view, deleted, listing, window, cx| {
                let error = match deleted {
                    Ok(()) => {
                        view.show_written_themes(listing, window, cx);
                        reported.finish(window, cx);
                        if let Some(library) = view.library.clone() {
                            library.update(cx, |library, cx| {
                                library.return_to_themes_after_delete(window, cx);
                            });
                        }
                        return;
                    }
                    Err(deletion) => match resets.then(|| view.settings.save_appearance(before)) {
                        Some(Err(rollback)) => ThemeDeletionError::Rollback { deletion, rollback },
                        None | Some(Ok(())) => ThemeDeletionError::Delete(deletion),
                    },
                };
                if matches!(error, ThemeDeletionError::Rollback { .. }) {
                    view.show_written_themes(listing, window, cx);
                }
                view.theme_not_deleted(&path, &error, &reported, window, cx);
            },
            cx,
        );
    }

    fn theme_not_deleted(
        &self,
        path: &Path,
        error: &ThemeDeletionError,
        reported: &Reported,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        tracing::warn!(path = %path.display(), error = %error_chain(error), "theme.delete");
        reported.fail(error_chain(error), window, cx);
    }

    /// Reads the theme's bytes off the foreground, then saves them through
    /// [`Self::save_export`].
    fn export_theme(&mut self, name: String, source: ThemeSource, cx: &mut Context<Self>) {
        let stem = slugify(&name);
        let file_name = if stem.is_empty() {
            "theme.json".to_owned()
        } else {
            format!("{stem}.json")
        };
        self.read_files(
            Read::Export(Exported::Theme(name.clone())),
            move || -> anyhow::Result<Vec<u8>> {
                match source {
                    ThemeSource::BuiltIn(mode) => Ok(theme::bundled_bytes(mode).to_vec()),
                    ThemeSource::File(path) => fs::read(&path)
                        .with_context(|| format!("Could not read {}", path.display())),
                }
            },
            move |view, read, window, cx| match read {
                Ok(contents) => {
                    let export = ExportFile {
                        name,
                        file_name,
                        contents,
                        mode: WriteMode::Shared,
                    };
                    view.save_export(export, THEME_EXPORT_FAILED, None, window, cx);
                }
                Err(error) => report_export_failure(THEME_EXPORT_FAILED, &error, window, cx),
            },
            cx,
        );
    }
}

/// Writes `draft` to the themes folder of `store`: as a new theme, or into the file of the stored
/// theme it edits, which must still hold what the editor last saw. Returns the old file of a
/// renamed theme that could not be removed: the rename is done, so the choice keeps the new name.
fn write_theme(
    store: &ThemeStore,
    draft: ThemeDraft,
) -> Result<Option<LeftoverThemeFile>, ThemeWriteError> {
    let Some(stored) = &draft.stored else {
        return store.insert(&draft.edit.name, draft.theme).map(|_| None);
    };
    store
        .save(
            &stored.path,
            &stored.baseline,
            &draft.edit,
            draft.theme.clone(),
        )
        .map(|saved| saved.leftover)
}
