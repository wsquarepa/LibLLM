//! Theme operations for the Library and their effect on the active appearance.

use std::fs;
use std::path::Path;

use adamantine_app::theme_store::{
    DeleteThemeError, LeftoverThemeFile, Mode, ThemeChanges, ThemeListing, ThemeStore,
    ThemeStoreError, ThemeWatchError, ThemeWriteError, same_theme_name,
};
use adamantine_config::ConfigError;
use adamantine_core::character::slugify;
use adamantine_core::config::AppearanceConfig;
use adamantine_core::crypto::write_atomic_shared;
use adamantine_core::text::error_chain;
use anyhow::Context as _;
use gpui::{Context, Entity, Window};
use gpui_component::notification::NotificationType;

use super::library::LibraryStart;
use super::worker::run_blocking;
use super::{AppView, feedback};
use crate::confirm::{self, Reported};
use crate::library::{
    Arrival, Library, ThemeDraft, ThemeDraftRequest, ThemeEditorStart, ThemeRequest,
};
use crate::settings_modal::Section;
use crate::theme::{self, ThemeSource, mode_label};
use crate::tokio_bridge::{self, TokioBridgeError};

/// Why a file of the themes folder was not written or removed: the store refused, or the
/// worker that did it did not return.
#[derive(Debug, thiserror::Error)]
enum ThemeWorkError<E: std::error::Error + 'static> {
    #[error(transparent)]
    Store(E),
    #[error("the theme file operation stopped before it finished")]
    Worker(#[source] TokioBridgeError),
}

impl<E: std::error::Error + 'static> ThemeWorkError<E> {
    fn of(outcome: Result<Result<(), E>, TokioBridgeError>) -> Result<(), Self> {
        match outcome {
            Ok(done) => done.map_err(Self::Store),
            Err(error) => Err(Self::Worker(error)),
        }
    }
}

#[derive(Debug, thiserror::Error)]
enum ThemeDeletionError {
    #[error("could not reset the configured themes")]
    Config(#[from] ConfigError),
    #[error(transparent)]
    Delete(#[from] ThemeWorkError<DeleteThemeError>),
    #[error("The theme settings could not be restored after deletion failed: {}", error_chain(.rollback))]
    Rollback {
        #[source]
        deletion: ThemeWorkError<DeleteThemeError>,
        rollback: ConfigError,
    },
}

/// Why a theme draft was not saved.
#[derive(Debug, thiserror::Error)]
enum ThemeSaveError {
    #[error("could not point the theme settings at the new name")]
    Config(#[from] ConfigError),
    #[error(transparent)]
    Write(#[from] ThemeWorkError<ThemeWriteError>),
    #[error("The theme settings could not be restored after the save failed: {}", error_chain(.rollback))]
    Rollback {
        #[source]
        save: Box<ThemeWorkError<ThemeWriteError>>,
        rollback: ConfigError,
    },
}

/// What a callback given a theme refresh or write does once it ends, on the foreground.
type ThemeStep = Box<dyn FnOnce(&mut AppView, &mut Window, &mut Context<AppView>)>;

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
    /// a restart. Each read is a refresh of its own, which moves the refresh generation on as it
    /// is asked for: a listing that a newer refresh overtook while it was read is dropped, and
    /// that loses nothing, since any change made after the newer refresh began reading raises an
    /// event of its own and so a later listing. A folder that cannot be watched is logged, and
    /// is then read again only after the app's own writes.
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
                    view.theme_generation += 1;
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

    /// Whether the app is writing a theme file, or reading the themes folder again after its own
    /// write, which the window shows once it ends.
    pub fn themes_busy(&self) -> bool {
        self.theme_tasks > 0
    }

    /// Reads the themes folder again off the foreground, shows it through
    /// [`Self::show_listed_themes`], then runs `then`. Only for a change the app has just made
    /// itself whose next step depends on the new list, such as a deletion that returns to a list
    /// which must not offer the deleted theme, or an import whose new themes the Library lists
    /// at once; every other change arrives through [`Self::watch_themes`], which also reports
    /// this one again a moment later. It moves the refresh generation on as it is asked for,
    /// before the folder is read, so a watcher listing read before it cannot land after it and
    /// bring back what it replaced. A newer refresh that overtakes it drops its listing, and the
    /// folder is read again, so `then` never runs over a list older than one already asked for.
    fn reload_themes_then(&mut self, then: ThemeStep, window: &mut Window, cx: &mut Context<Self>) {
        self.theme_generation += 1;
        let generation = self.theme_generation;
        let store = self.theme_store.clone();
        let listing = tokio_bridge::spawn_blocking(cx, move || store.list());
        self.theme_tasks += 1;
        cx.spawn_in(window, async move |view, cx| {
            let listing = listing.await;
            view.update_in(cx, |view, window, cx| {
                view.theme_tasks -= 1;
                match listing {
                    Ok(listing) if view.theme_generation == generation => {
                        view.show_listed_themes(listing, window, cx);
                    }
                    Ok(_) => return view.reload_themes_then(then, window, cx),
                    Err(error) => tracing::error!(error = %error_chain(&error), "theme.list"),
                }
                then(view, window, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Reads the themes folder again off the foreground and shows it, as
    /// [`Self::reload_themes_then`] does with nothing to run after.
    pub(super) fn reload_themes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reload_themes_then(Box::new(|_, _, _| {}), window, cx);
    }

    /// Runs `write` against the theme store off the foreground, then gives `done` its outcome,
    /// or why the worker did not return, on the foreground.
    fn write_themes<T: Send + 'static>(
        &mut self,
        write: impl FnOnce(&ThemeStore) -> T + Send + 'static,
        done: impl FnOnce(&mut Self, Result<T, TokioBridgeError>, &mut Window, &mut Context<Self>)
        + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let store = self.theme_store.clone();
        let writing = tokio_bridge::spawn_blocking(cx, move || write(&store));
        self.theme_tasks += 1;
        cx.spawn_in(window, async move |view, cx| {
            let written = writing.await;
            view.update_in(cx, |view, window, cx| {
                view.theme_tasks -= 1;
                done(view, written, window, cx);
            })
            .ok();
        })
        .detach();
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
    /// Settings, which finishing the editor opens again.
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
        self.open_library_editing(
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
        draft: &ThemeDraft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let moved = match self.move_renamed_theme_slots(draft) {
            Ok(moved) => moved,
            Err(error) => {
                self.theme_save_failed(library, &draft.edit.name, error.into(), window, cx);
                return;
            }
        };
        let draft = draft.clone();
        let library = library.clone();
        let name = draft.edit.name.clone();
        self.write_themes(
            move |store| write_theme(store, draft),
            move |view, written, window, cx| {
                view.theme_written(&library, name, moved, written, window, cx);
            },
            window,
            cx,
        );
    }

    /// Points each Appearance slot that names `draft`'s stored theme at the draft's new name, when
    /// the draft renames it. Returns the appearance as it was, to put back should the save fail,
    /// when any slot moved.
    fn move_renamed_theme_slots(
        &mut self,
        draft: &ThemeDraft,
    ) -> Result<Option<AppearanceConfig>, ConfigError> {
        let Some(stored) = &draft.stored else {
            return Ok(None);
        };
        let name = &draft.edit.name;
        let before = self.settings.appearance().clone();
        let mut after = before.clone();
        if *name != stored.name {
            for slot in [&mut after.light_theme, &mut after.dark_theme] {
                if same_theme_name(slot, &stored.name) {
                    slot.clone_from(name);
                }
            }
        }
        if after == before {
            return Ok(None);
        }
        self.settings.save_appearance(after)?;
        Ok(Some(before))
    }

    /// Shows how the save of the theme draft called `name` went. `moved` is the appearance to put
    /// back should it have failed, when the save moved a slot.
    fn theme_written(
        &mut self,
        library: &Entity<Library>,
        name: String,
        moved: Option<AppearanceConfig>,
        written: Result<Result<Option<LeftoverThemeFile>, ThemeWriteError>, TokioBridgeError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let leftover = match written {
            Ok(Ok(leftover)) => leftover,
            Ok(Err(error)) => {
                self.theme_not_written(
                    library,
                    name,
                    moved,
                    ThemeWorkError::Store(error),
                    window,
                    cx,
                );
                return;
            }
            Err(error) => {
                self.theme_not_written(
                    library,
                    name,
                    moved,
                    ThemeWorkError::Worker(error),
                    window,
                    cx,
                );
                return;
            }
        };
        let library = library.clone();
        self.reload_themes_then(
            Box::new(move |view, window, cx| {
                // The preview ends with the editor; the window shows the configured theme, which
                // now reads the saved file.
                view.theme_preview = None;
                library.update(cx, |library, cx| library.theme_saved(&name, window, cx));
                view.apply_theme(window, cx);
                if let Some(LeftoverThemeFile { path, error }) = leftover {
                    tracing::warn!(
                        name = %name,
                        path = %path.display(),
                        error = %error_chain(&error),
                        "theme.save.leftover"
                    );
                    feedback::theme_file_left_over(path, window, cx);
                }
            }),
            window,
            cx,
        );
    }

    /// Puts back the slots a failed save of the draft called `name` moved, and says in the editor
    /// why it was not saved. A save refused because the file changed under the draft shows the
    /// editor's notice about what the file holds now, once the folder is read again.
    fn theme_not_written(
        &mut self,
        library: &Entity<Library>,
        name: String,
        moved: Option<AppearanceConfig>,
        error: ThemeWorkError<ThemeWriteError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let changed = matches!(
            error,
            ThemeWorkError::Store(ThemeWriteError::Changed { .. })
        );
        let error = match moved.map(|before| self.settings.save_appearance(before)) {
            Some(Err(rollback)) => ThemeSaveError::Rollback {
                save: Box::new(error),
                rollback,
            },
            None | Some(Ok(())) => ThemeSaveError::Write(error),
        };
        let rolled_back = !matches!(error, ThemeSaveError::Rollback { .. });
        if changed && rolled_back {
            tracing::info!(name = %name, error = %error_chain(&error), "theme.save");
            let library = library.clone();
            self.reload_themes_then(
                Box::new(move |_, window, cx| {
                    library.update(cx, |library, cx| library.theme_file_changed(window, cx));
                }),
                window,
                cx,
            );
            return;
        }
        if !rolled_back {
            self.reload_themes(window, cx);
        }
        self.theme_save_failed(library, &name, error, window, cx);
    }

    fn theme_save_failed(
        &self,
        library: &Entity<Library>,
        name: &str,
        error: ThemeSaveError,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        tracing::warn!(name = %name, error = %error_chain(&error), "theme.save");
        library.update(cx, |library, cx| {
            library.draft_save_failed(error_chain(&error), window, cx);
        });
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

    /// Resets the slots that name the theme, then deletes its file at `path` off the foreground,
    /// putting the slots back should that fail.
    fn finish_theme_deletion(
        &mut self,
        path: &Path,
        resets: &[(Mode, String)],
        reported: Reported,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let before = self.settings.appearance().clone();
        if !resets.is_empty() {
            let mut after = before.clone();
            for (mode, built_in) in resets {
                match mode {
                    Mode::Light => after.light_theme.clone_from(built_in),
                    Mode::Dark => after.dark_theme.clone_from(built_in),
                }
            }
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
        let moved = !resets.is_empty();
        let target = path.to_owned();
        let path = path.to_owned();
        self.write_themes(
            move |store| store.delete(&target),
            move |view, deleted, window, cx| {
                let error = match ThemeWorkError::of(deleted) {
                    Ok(()) => {
                        view.reload_themes_then(
                            Box::new(move |view, window, cx| {
                                reported.finish(window, cx);
                                if let Some(library) = view.library.clone() {
                                    library.update(cx, |library, cx| {
                                        library.return_to_themes_after_delete(window, cx);
                                    });
                                }
                            }),
                            window,
                            cx,
                        );
                        return;
                    }
                    Err(deletion) => match moved.then(|| view.settings.save_appearance(before)) {
                        Some(Err(rollback)) => ThemeDeletionError::Rollback { deletion, rollback },
                        None | Some(Ok(())) => ThemeDeletionError::Delete(deletion),
                    },
                };
                if matches!(error, ThemeDeletionError::Rollback { .. }) {
                    view.reload_themes(window, cx);
                }
                view.theme_not_deleted(&path, &error, &reported, window, cx);
            },
            window,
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
                    NotificationType::Success,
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

/// Writes `draft` to the themes folder of `store`: as a new theme, or into the file of the stored
/// theme it edits, which must still hold what the editor last saw. Returns the old file of a
/// renamed theme that could not be removed: the rename is done, so the slots keep the new name.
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
