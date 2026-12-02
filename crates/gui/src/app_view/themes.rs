//! Theme operations for the Library and their effect on the active appearance.

use std::fs;
use std::path::Path;

use adamantine_app::theme_store::{
    DeleteThemeError, LeftoverThemeFile, Mode, ThemeChanges, ThemeListing, ThemeStoreError,
    ThemeWatchError, ThemeWriteError, same_theme_name,
};
use adamantine_config::ConfigError;
use adamantine_core::character::slugify;
use adamantine_core::crypto::write_atomic_shared;
use adamantine_core::text::error_chain;
use anyhow::Context as _;
use gpui::{Context, Entity, Window};

use super::library::LibraryStart;
use super::worker::run_blocking;
use super::{AppView, feedback};
use crate::confirm::{self, Reported};
use crate::library::{Library, ThemeDraft, ThemeDraftRequest, ThemeEditorStart, ThemeRequest};
use crate::theme::{self, ThemeSource, mode_label};
use crate::tokio_bridge;

#[derive(Debug, thiserror::Error)]
enum ThemeDeletionError {
    #[error("could not reset the configured themes")]
    Config(#[from] ConfigError),
    #[error(transparent)]
    Delete(#[from] DeleteThemeError),
    #[error("The theme settings could not be restored after deletion failed: {}", error_chain(.rollback))]
    Rollback {
        #[source]
        deletion: DeleteThemeError,
        rollback: ConfigError,
    },
}

/// Why a theme draft was not saved.
#[derive(Debug, thiserror::Error)]
enum ThemeSaveError {
    #[error("could not point the theme settings at the new name")]
    Config(#[from] ConfigError),
    #[error(transparent)]
    Write(#[from] ThemeWriteError),
    #[error("The theme settings could not be restored after the save failed: {}", error_chain(.rollback))]
    Rollback {
        #[source]
        save: Box<ThemeWriteError>,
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
    /// a restart. A listing that a [`Self::reload_themes`] overtook while it was read is
    /// dropped, since the reload read the folder later. A folder that cannot be watched is
    /// logged, and is then read again only after the app's own deletions and imports.
    pub(super) fn watch_themes(
        &mut self,
        changes: Result<ThemeChanges, ThemeWatchError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut changes = match changes {
            Ok(changes) => changes,
            Err(error) => {
                tracing::warn!(error = %error_chain(&error), "theme.watch");
                return;
            }
        };
        self.theme_watch = Some(cx.spawn_in(window, async move |view, cx| {
            while changes.changed().await {
                let Ok((generation, listing)) = view.update(cx, |view, cx| {
                    let store = view.theme_store.clone();
                    let listing = tokio_bridge::spawn_blocking(cx, move || store.list());
                    (view.theme_generation, listing)
                }) else {
                    return;
                };
                let listing = match listing.await {
                    Ok(listing) => listing,
                    Err(error) => {
                        tracing::error!(error = %error_chain(&error), "theme.list");
                        continue;
                    }
                };
                let shown = view.update_in(cx, |view, window, cx| {
                    if view.theme_generation == generation {
                        view.show_listed_themes(listing, window, cx);
                    }
                });
                if shown.is_err() {
                    return;
                }
            }
        }));
    }

    /// Reads the themes folder again at once, on the foreground, and shows it through
    /// [`Self::show_listed_themes`]. Only for a change the app has just made itself whose next
    /// step depends on the new list, such as a deletion that returns to a list which must not
    /// offer the deleted theme, or an import whose new themes the Library lists at once; every
    /// other change arrives through [`Self::watch_themes`], which also reports this one again a
    /// moment later. It moves the refresh generation on, so a watcher listing read before it
    /// cannot land after it and bring back what it replaced.
    pub(super) fn reload_themes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.theme_generation += 1;
        let listing = self.theme_store.list();
        self.show_listed_themes(listing, window, cx);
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
    fn show_listed_themes(
        &mut self,
        listing: Result<ThemeListing, ThemeStoreError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let previous = std::mem::take(&mut self.themes);
        let previous_invalid = previous.invalid().len();
        self.themes = theme::load_custom(listing, cx);
        self.themes
            .keep_last_valid(previous, self.settings.appearance(), window);
        let invalid = self.themes.invalid();
        if invalid.len() != previous_invalid {
            if invalid.is_empty() {
                feedback::withdraw_themes_not_loaded(window, cx);
            } else {
                feedback::themes_not_loaded(invalid, window, cx);
            }
        }
        self.apply_theme(window, cx);
        if let Some(modal) = self.settings_modal.clone() {
            self.publish_theme_slots(&modal, window, cx);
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
                self.export_theme(name.clone(), source.clone(), window, cx);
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
            ThemeDraftRequest::Save(draft) => self.save_theme(library, draft, window, cx),
        }
    }

    /// Shows the configured theme again in place of the theme editor's draft, if the window
    /// shows one.
    pub(super) fn end_theme_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.theme_preview.take().is_some() {
            self.apply_theme(window, cx);
        }
    }

    /// Opens the editor of the theme the Appearance select of `mode` names, or of a copy of the
    /// built-in of `mode` when it names that built-in or no valid theme of `mode`, in place of
    /// Settings.
    pub(super) fn edit_theme_from_settings(
        &mut self,
        mode: Mode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let configured = self.settings.theme(mode);
        let [light, dark] = theme::built_in_names(cx);
        let built_in = match mode {
            Mode::Light => light,
            Mode::Dark => dark,
        };
        let custom = self
            .themes
            .names(mode, cx)
            .into_iter()
            .find(|name| same_theme_name(name, configured) && !same_theme_name(name, built_in));
        let start = match custom {
            Some(name) => ThemeEditorStart::Edit(name),
            None => ThemeEditorStart::Duplicate(built_in.to_owned()),
        };
        self.close_settings(window, cx);
        self.open_library_editing(LibraryStart::Theme(start), window, cx);
    }

    /// Stores `draft`, a new theme or an edit of a stored one, and shows the themes folder as it
    /// leaves it. A rename points every Appearance slot that named the theme at its new name.
    fn save_theme(
        &mut self,
        library: &Entity<Library>,
        draft: &ThemeDraft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.write_theme(draft) {
            Ok(leftover) => {
                // The preview ends at once; the window shows the configured theme, which now
                // reads the saved file.
                self.theme_preview = None;
                self.reload_themes(window, cx);
                let name = draft.edit.name.clone();
                library.update(cx, |library, cx| library.theme_saved(&name, window, cx));
                if let Some(LeftoverThemeFile { path, error }) = leftover {
                    tracing::warn!(
                        name = %draft.edit.name,
                        path = %path.display(),
                        error = %error_chain(&error),
                        "theme.save.leftover"
                    );
                    feedback::theme_file_left_over(path, window, cx);
                }
            }
            Err(error) => {
                tracing::warn!(name = %draft.edit.name, error = %error_chain(&error), "theme.save");
                if matches!(error, ThemeSaveError::Rollback { .. }) {
                    self.reload_themes(window, cx);
                }
                library.update(cx, |library, cx| {
                    library.draft_save_failed(error_chain(&error), cx);
                });
            }
        }
    }

    /// Writes `draft` to the themes folder, and to the config the slots a rename moves to the
    /// new name, first, so a failed write can put them back. A stored theme whose file is gone
    /// is written again from the whole draft, under a slug of the draft's name. Returns the old
    /// file of a renamed theme that could not be removed: the rename is done, so the slots keep
    /// the new name.
    fn write_theme(
        &mut self,
        draft: &ThemeDraft,
    ) -> Result<Option<LeftoverThemeFile>, ThemeSaveError> {
        let Some(stored) = &draft.stored else {
            self.theme_store
                .insert(&draft.edit.name, draft.theme.clone())?;
            return Ok(None);
        };
        let name = &draft.edit.name;
        let before = self.settings.appearance().clone();
        let mut after = before.clone();
        if name != stored {
            for slot in [&mut after.light_theme, &mut after.dark_theme] {
                if same_theme_name(slot, stored) {
                    slot.clone_from(name);
                }
            }
        }
        let moved = after != before;
        if moved {
            self.settings.save_appearance(after)?;
        }
        let saved = match self.theme_store.save(stored, &draft.edit) {
            // The file was deleted while the draft was open, so the draft is written as it stands
            // to a new file.
            Err(ThemeWriteError::Missing { .. }) => self
                .theme_store
                .insert(name, draft.theme.clone())
                .map(|_| None),
            saved => saved.map(|saved| saved.leftover),
        };
        match saved {
            Ok(leftover) => Ok(leftover),
            Err(save) => {
                if moved && let Err(rollback) = self.settings.save_appearance(before) {
                    return Err(ThemeSaveError::Rollback {
                        save: Box::new(save),
                        rollback,
                    });
                }
                Err(save.into())
            }
        }
    }

    fn confirm_theme_deletion(
        &self,
        path: &Path,
        name: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let [light, dark] = theme::built_in_names(cx);
        let mut resets = Vec::new();
        if let Some(name) = name.filter(|name| {
            ![light, dark]
                .into_iter()
                .any(|built_in| same_theme_name(built_in, name))
        }) {
            for (mode, built_in) in [(Mode::Light, light), (Mode::Dark, dark)] {
                if same_theme_name(self.settings.theme(mode), name) {
                    resets.push((mode, built_in.to_owned()));
                }
            }
        }
        let file = path
            .file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy();
        let mut body = format!("Delete the theme {:?}?", name.unwrap_or(&file));
        for (mode, built_in) in &resets {
            body.push_str(&format!(
                " The {} theme slot will reset to {built_in}.",
                mode_label(*mode)
            ));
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
                    view.finish_theme_deletion(&path, &resets, reported, window, cx)
                })
                .ok();
            },
        );
    }

    fn finish_theme_deletion(
        &mut self,
        path: &Path,
        resets: &[(Mode, String)],
        reported: Reported,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let result = self.delete_theme(path, resets);
        if let Err(error) = &result {
            tracing::warn!(path = %path.display(), error = %error_chain(error), "theme.delete");
            reported.fail(error_chain(error), window, cx);
            if !matches!(error, ThemeDeletionError::Rollback { .. }) {
                return;
            }
        }
        self.reload_themes(window, cx);
        if result.is_ok() {
            reported.finish(window, cx);
            if let Some(library) = self.library.clone() {
                library.update(cx, |library, cx| {
                    library.return_to_themes_after_delete(window, cx)
                });
            }
        }
    }

    fn delete_theme(
        &mut self,
        path: &Path,
        resets: &[(Mode, String)],
    ) -> Result<(), ThemeDeletionError> {
        let before = self.settings.appearance().clone();
        if !resets.is_empty() {
            let mut after = before.clone();
            for (mode, built_in) in resets {
                match mode {
                    Mode::Light => after.light_theme = built_in.clone(),
                    Mode::Dark => after.dark_theme = built_in.clone(),
                }
            }
            self.settings.save_appearance(after)?;
        }
        if let Err(deletion) = self.theme_store.delete(path) {
            if !resets.is_empty()
                && let Err(rollback) = self.settings.save_appearance(before)
            {
                return Err(ThemeDeletionError::Rollback { deletion, rollback });
            }
            return Err(deletion.into());
        }
        Ok(())
    }

    fn export_theme(
        &self,
        name: String,
        source: ThemeSource,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let stem = slugify(&name);
        let suggested = if stem.is_empty() {
            "theme.json".to_owned()
        } else {
            format!("{stem}.json")
        };
        let directory = dirs::home_dir().unwrap_or_default();
        let chosen = cx.prompt_for_new_path(&directory, Some(&suggested));
        cx.spawn_in(window, async move |view, cx| {
            let outcome = async {
                let Some(path) = chosen.await?? else {
                    return Ok(None);
                };
                let target = path.clone();
                let writing = view.update(cx, |_, cx| {
                    run_blocking(cx, move || -> anyhow::Result<()> {
                        let bytes = match source {
                            ThemeSource::BuiltIn(mode) => theme::bundled_bytes(mode).to_vec(),
                            ThemeSource::File(path) => fs::read(&path)
                                .with_context(|| format!("Could not read {}", path.display()))?,
                        };
                        write_atomic_shared(&target, &bytes)
                            .with_context(|| format!("Could not write {}", target.display()))
                    })
                })?;
                writing.await?;
                Ok::<_, anyhow::Error>(Some(path))
            }
            .await;
            view.update_in(cx, |_, window, cx| match outcome {
                Ok(Some(path)) => feedback::file_written(
                    format!("Exported \"{name}\" to {}", path.display()),
                    path,
                    window,
                    cx,
                ),
                Ok(None) => {}
                Err(error) => feedback::failure(
                    "Could not export the theme",
                    format!("{error:#}"),
                    window,
                    cx,
                ),
            })
            .ok();
        })
        .detach();
    }
}
