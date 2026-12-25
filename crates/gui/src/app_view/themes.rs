//! Theme operations for the Library and their effect on the active appearance.

use std::convert::Infallible;
use std::fs;
use std::path::{Path, PathBuf};

use adamantine_app::export_file::{ExportFile, WriteMode};
use adamantine_app::theme_store::{
    LeftoverThemeFile, SavedTheme, ThemeChanges, ThemeListing, ThemeStore, ThemeStoreError,
    ThemeWatchError, ThemeWriteError, same_theme_name,
};
use adamantine_config::ConfigError;
use adamantine_core::character::slugify;
use adamantine_core::config::{Config, RESERVED_THEME_NAMES, ThemeChoice};
use adamantine_core::text::error_chain;
use anyhow::Context as _;
use gpui::{App, Context, Entity, Window};

use super::export::report_export_failure;
use super::work::{DATABASE_CLOSED, Exported, Read};
use super::{AppView, feedback};
use crate::confirm::{self, Reported};
use crate::library::editing::Arrival;
use crate::library::editor::{EditorId, Refusal};
use crate::library::theme_editor::{StoredThemeDraft, ThemeDraft, ThemeEditor};
use crate::library::theme_list::{ThemeEditorStart, ThemeRequest};
use crate::library::{Kind, Library, ThemeDraftRequest};
use crate::settings_modal::Section;
use crate::theme::{self, FallbackCause, ThemeSource};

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
    draft: ThemeDraft,
}

impl SavingTheme {
    /// The name the save stores it under.
    fn name(&self) -> &str {
        &self.draft.edit.name
    }
}

/// The themes folder as read, or why it could not be.
type Listed = Result<ThemeListing, ThemeStoreError>;

/// What a change to the themes folder leaves for [`AppView::show_written_themes`].
struct WrittenThemes {
    listing: Listed,
    /// `config.toml` again, when the change replaced the chosen theme in it.
    settings: Option<Result<Config, ConfigError>>,
}

/// The chosen theme moves along with a change to the theme it names.
struct ChoiceMove {
    /// The custom theme as it is called before the change.
    name: String,
    to: ThemeChoice,
}

/// Why a change to the themes folder was not made.
#[derive(Debug, thiserror::Error)]
enum ThemeChangeError {
    #[error("could not change the theme setting")]
    Config(#[from] ConfigError),
    #[error(transparent)]
    Write(anyhow::Error),
    #[error("The theme setting could not be restored after the change failed: {}", error_chain(.rollback))]
    Rollback {
        #[source]
        write: anyhow::Error,
        rollback: ConfigError,
    },
}

impl AppView {
    pub(super) fn open_themes(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.open_library(
            |library, window, cx| {
                if !library.browse(Kind::Theme, window, cx) {
                    feedback::failure(
                        "Could not open Themes",
                        "The Library has an editor or an import open. Close it to open Themes.",
                        window,
                        cx,
                    );
                }
            },
            cx,
        );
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
    /// folder as the write left it. When `config.toml` chooses the theme `moves` names, the choice
    /// is replaced first, so that a write that fails can put it back. Which theme is chosen is
    /// read from the file, as a choice made just before may not have been written when this was
    /// asked for.
    fn write_themes<T: Send + 'static, E: Into<anyhow::Error>>(
        &mut self,
        asked: ThemeWrite,
        moves: Option<ChoiceMove>,
        write: impl FnOnce(&ThemeStore) -> Result<T, E> + Send + 'static,
        done: impl FnOnce(
            &mut Self,
            Result<T, ThemeChangeError>,
            Option<WrittenThemes>,
            &mut Window,
            &mut Context<Self>,
        ) + 'static,
        cx: &mut Context<Self>,
    ) {
        let store = self.theme_store.clone();
        let file = self.settings.read(cx).file();
        self.write_files(
            asked,
            move || {
                let file = file.context(DATABASE_CLOSED)?;
                let (outcome, replaced) =
                    write_with_choice(file.path(), moves, || write(&store).map_err(Into::into));
                let written = WrittenThemes {
                    listing: store.list(),
                    settings: replaced.then(|| adamantine_config::load_at(file.path())),
                };
                anyhow::Ok((outcome, written))
            },
            move |view, outcome, window, cx| match outcome {
                Ok((outcome, written)) => done(view, outcome, Some(written), window, cx),
                Err(error) => done(view, Err(ThemeChangeError::Write(error)), None, window, cx),
            },
            cx,
        );
    }

    /// Shows the themes folder and the chosen theme as a write left them at once, so that what
    /// follows the write finds them, and reads the folder again in place of a read under way,
    /// which may be older than the write.
    fn show_written_themes(
        &mut self,
        written: Option<WrittenThemes>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(WrittenThemes { listing, settings }) = written {
            let previous_count = self.reportable_invalid_theme_count();
            // The choice names a theme of the new listing, so that is there first.
            self.take_listed_themes(listing, cx);
            if let Some(settings) = settings {
                self.settings_read(settings, window, cx);
            }
            self.show_themes(window, cx);
            self.update_invalid_theme_toast(previous_count, window, cx);
        }
        self.reload_themes(cx);
    }

    /// Shows `listing`, the themes folder as just read.
    fn show_listed_themes(&mut self, listing: Listed, window: &mut Window, cx: &mut Context<Self>) {
        let previous_count = self.reportable_invalid_theme_count();
        self.take_listed_themes(listing, cx);
        self.show_themes(window, cx);
        self.update_invalid_theme_toast(previous_count, window, cx);
    }

    fn take_listed_themes(&mut self, listing: Listed, cx: &App) {
        let previous = std::mem::take(&mut self.themes);
        self.themes = theme::load_custom(listing, cx);
        self.themes
            .keep_last_valid(previous, &self.saved(cx).appearance);
    }

    /// A single invalid file needs no count toast if the active fallback already names it.
    pub(super) fn reportable_invalid_theme_count(&self) -> usize {
        let invalid = self.themes.invalid();
        if let ([file], Some(fallback)) = (invalid, &self.theme_fallback)
            && fallback.cause == FallbackCause::Invalid
            && file
                .name()
                .is_some_and(|name| same_theme_name(name, &fallback.configured))
        {
            return 0;
        }
        invalid.len()
    }

    /// An unchanged count leaves a dismissed toast dismissed.
    fn update_invalid_theme_toast(
        &self,
        previous_count: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.reportable_invalid_theme_count() {
            count if count == previous_count => {}
            0 => feedback::Toast::withdraw(feedback::THEMES_NOT_LOADED, window, cx),
            count => self.raise_theme_toast(
                feedback::themes_not_loaded(count, cx.weak_entity()),
                window,
                cx,
            ),
        }
    }

    /// Shows the themes as last read wherever themes appear:
    ///
    /// - It applies the configured theme again. When the shown theme's file has turned invalid,
    ///   its last valid version stays on screen; when the file is gone, the window falls back
    ///   as at startup, with the toast [`Self::apply_theme`] raises.
    /// - It updates the Appearance select and the Library's list of themes, if they are open.
    fn show_themes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.apply_theme(window, cx);
        if let Some(modal) = self.settings_modal().cloned() {
            self.publish_themes(&modal, window, cx);
        }
        if let Some(library) = self.library().cloned() {
            self.show_library_themes(&library, cx);
        }
    }

    pub(super) fn show_library_themes(&self, library: &Entity<Library>, cx: &mut Context<Self>) {
        let themes = self.themes.previews(cx).collect();
        let appearance = self.saved(cx).appearance.clone();
        library.update(cx, |library, cx| {
            library.show_themes(
                themes,
                self.themes.invalid(),
                self.themes.contents(),
                &appearance,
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
                self.save_theme(library, *editor, draft, cx);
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
        let choice = self.theme_choice(cx).clone();
        let custom = choice.custom_name().and_then(|chosen| {
            self.themes
                .names()
                .into_iter()
                .find(|name| same_theme_name(name, chosen))
        });
        let start = match custom {
            Some(name) => ThemeEditorStart::Edit(name),
            None => ThemeEditorStart::Duplicate(theme::built_in_name_for(&choice, window, cx)),
        };
        let arrival = Arrival::Settings(Section::Appearance);
        self.open_library(
            move |library, window, cx| {
                library.edit_theme_from_outside(start, arrival, window, cx);
            },
            cx,
        );
    }

    /// Stores `draft`, a new theme or an edit of a stored one, off the foreground, and shows the
    /// themes folder as it leaves it. A rename takes the theme choice along. The editor
    /// waits for its answer, with its notice held back, until the folder read after the save is
    /// shown.
    fn save_theme(
        &mut self,
        library: &Entity<Library>,
        editor: EditorId,
        draft: &ThemeDraft,
        cx: &mut Context<Self>,
    ) {
        let saving = SavingTheme {
            library: library.clone(),
            editor,
            draft: draft.clone(),
        };
        let draft = draft.clone();
        self.write_themes(
            ThemeWrite::Save(editor, Box::new(draft.clone())),
            renamed_choice(&draft),
            move |store| write_theme(store, draft),
            move |view, outcome, written, window, cx| match outcome {
                Ok(saved) => view.theme_written(saving, saved, written, window, cx),
                Err(error) => view.theme_not_written(&saving, &error, written, window, cx),
            },
            cx,
        );
    }

    /// Shows the themes as `written`, with the draft `saving` stored as `saved`, and answers its
    /// editor.
    fn theme_written(
        &mut self,
        saving: SavingTheme,
        SavedTheme { path, leftover }: SavedTheme,
        written: Option<WrittenThemes>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_written_themes(written, window, cx);
        let name = saving.name().to_owned();
        let SavingTheme {
            library,
            editor,
            draft,
        } = saving;
        let previewed = library.read(cx).holds_editor(editor);
        library.update(cx, |library, cx| {
            library.saved::<ThemeEditor>(
                editor,
                StoredThemeDraft { path, draft },
                |library, _, cx| library.select_theme(&name, cx),
                window,
                cx,
            );
        });
        // The preview ends with the editor; the window shows the configured theme, which now
        // reads the saved file.
        if previewed && !library.read(cx).holds_editor(editor) {
            self.theme_preview = None;
        }
        self.apply_theme(window, cx);
        if let Some(LeftoverThemeFile { path, error }) = leftover {
            tracing::warn!(
                name = %name,
                path = %path.display(),
                error = %error_chain(&error),
                "theme.save.leftover"
            );
            feedback::theme_file_left_over(path).show(window, cx);
        }
    }

    /// Says in the editor why the draft `saving` was not stored, with the choice its save moved
    /// put back. A save refused because the file changed under the draft shows the editor's
    /// notice about what the file holds now, as `written` has it.
    fn theme_not_written(
        &mut self,
        saving: &SavingTheme,
        error: &ThemeChangeError,
        written: Option<WrittenThemes>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match error {
            ThemeChangeError::Write(cause)
                if matches!(cause.downcast_ref(), Some(ThemeWriteError::Changed { .. })) =>
            {
                tracing::info!(name = %saving.name(), error = %error_chain(error), "theme.save");
                self.show_written_themes(written, window, cx);
                let reason = error_chain(error);
                saving.library.update(cx, |library, cx| {
                    library.theme_file_changed(saving.editor, reason, window, cx);
                });
                return;
            }
            ThemeChangeError::Rollback { .. } => self.show_written_themes(written, window, cx),
            ThemeChangeError::Write(_) | ThemeChangeError::Config(_) => {}
        }
        tracing::warn!(name = %saving.name(), error = %error_chain(error), "theme.save");
        saving.library.update(cx, |library, cx| {
            library.refused(saving.editor, Refusal::Form(error_chain(error)), window, cx);
        });
    }

    fn confirm_theme_deletion(
        &self,
        path: &Path,
        name: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A file that takes the name of a built-in is invalid, and no choice names it.
        let choosable = name.filter(|name| {
            !RESERVED_THEME_NAMES
                .iter()
                .any(|built_in| same_theme_name(built_in, name))
        });
        let resets = choosable.is_some_and(|name| {
            self.theme_choice(cx)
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
        let choosable = choosable.map(str::to_owned);
        let view = cx.weak_entity();
        confirm::destructive_reported(
            "Delete theme",
            body,
            "Delete theme",
            window,
            cx,
            move |reported, _, cx| {
                view.update(cx, |view, cx| {
                    view.finish_theme_deletion(path.clone(), choosable.clone(), reported, cx);
                })
                .ok();
            },
        );
    }

    /// Deletes the theme's file at `path` off the foreground, resetting a choice of the theme,
    /// called `name`, to Default.
    fn finish_theme_deletion(
        &mut self,
        path: PathBuf,
        name: Option<String>,
        reported: Reported,
        cx: &mut Context<Self>,
    ) {
        let target = path.clone();
        self.write_themes(
            ThemeWrite::Delete(path.clone()),
            name.map(|name| ChoiceMove {
                name,
                to: ThemeChoice::Default,
            }),
            move |store| store.delete(&target),
            move |view, deleted, written, window, cx| match deleted {
                Ok(()) => {
                    view.show_written_themes(written, window, cx);
                    reported.finish(window, cx);
                    if let Some(library) = view.library().cloned() {
                        library.update(cx, |library, cx| {
                            library.return_to_rows(window, cx);
                        });
                    }
                }
                Err(error) => {
                    if matches!(error, ThemeChangeError::Rollback { .. }) {
                        view.show_written_themes(written, window, cx);
                    }
                    tracing::warn!(path = %path.display(), error = %error_chain(&error), "theme.delete");
                    reported.fail(error_chain(&error), window, cx);
                }
            },
            cx,
        );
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

/// The move of the theme choice that a save of `draft` needs, if it renames a stored theme. A new
/// name no choice can hold is left for the store to refuse.
fn renamed_choice(draft: &ThemeDraft) -> Option<ChoiceMove> {
    let stored = draft.stored.as_ref()?;
    let name = &draft.edit.name;
    let to = ThemeChoice::try_from(name.clone()).ok()?;
    (*name != stored.name && to.custom_name().is_some()).then(|| ChoiceMove {
        name: stored.name.clone(),
        to,
    })
}

/// Moves the theme choice of the config at `config_path` as `moves` says, then runs `write`, and
/// puts the choice back should that fail. Returns whether the choice was moved as well.
fn write_with_choice<T>(
    config_path: &Path,
    moves: Option<ChoiceMove>,
    write: impl FnOnce() -> anyhow::Result<T>,
) -> (Result<T, ThemeChangeError>, bool) {
    let replaced = match moves.map(|moves| move_choice(config_path, moves)) {
        Some(Err(error)) => return (Err(error.into()), false),
        Some(Ok(replaced)) => replaced,
        None => None,
    };
    let moved = replaced.is_some();
    let outcome =
        write().map_err(
            |write| match replaced.map(|before| choose_theme(config_path, before)) {
                Some(Err(rollback)) => ThemeChangeError::Rollback { write, rollback },
                None | Some(Ok(())) => ThemeChangeError::Write(write),
            },
        );
    (outcome, moved)
}

/// Returns the choice that `moves` replaced, or `None` when the config chooses another theme.
fn move_choice(config_path: &Path, moves: ChoiceMove) -> Result<Option<ThemeChoice>, ConfigError> {
    let mut config = adamantine_config::edit_at(config_path)?;
    let chosen = config.appearance.theme.custom_name();
    if !chosen.is_some_and(|chosen| same_theme_name(chosen, &moves.name)) {
        return Ok(None);
    }
    let before = std::mem::replace(&mut config.appearance.theme, moves.to);
    config.save()?;
    Ok(Some(before))
}

fn choose_theme(config_path: &Path, choice: ThemeChoice) -> Result<(), ConfigError> {
    let mut config = adamantine_config::edit_at(config_path)?;
    config.appearance.theme = choice;
    config.save()
}

/// Writes `draft` to the themes folder of `store`: as a new theme, or into the file of the stored
/// theme it edits, which must still hold what the editor last saw. Returns the old file of a
/// renamed theme that could not be removed: the rename is done, so the choice keeps the new name.
fn write_theme(store: &ThemeStore, draft: ThemeDraft) -> Result<SavedTheme, ThemeWriteError> {
    let Some(stored) = &draft.stored else {
        let path = store.insert(&draft.edit.name, draft.theme)?;
        return Ok(SavedTheme {
            path,
            leftover: None,
        });
    };
    store.save(
        &stored.path,
        &stored.baseline,
        &draft.edit,
        draft.theme.clone(),
    )
}
