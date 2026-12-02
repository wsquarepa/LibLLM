//! Theme operations for the Library and their effect on the active appearance.

use std::fs;
use std::path::Path;

use adamantine_app::theme_store::{DeleteThemeError, Mode, same_theme_name};
use adamantine_config::ConfigError;
use adamantine_core::character::slugify;
use adamantine_core::crypto::write_atomic_shared;
use adamantine_core::text::error_chain;
use anyhow::Context as _;
use gpui::{Context, Entity, Window};

use super::worker::run_blocking;
use super::{AppView, feedback};
use crate::confirm::{self, Reported};
use crate::library::{Library, ThemeRequest};
use crate::theme::{self, ThemeSource, mode_label};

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

    pub(super) fn reload_themes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let previous = self.themes.invalid().len();
        self.themes = theme::load_custom(&self.theme_store, cx);
        let invalid = self.themes.invalid();
        if invalid.len() != previous {
            if invalid.is_empty() {
                feedback::withdraw_themes_not_loaded(window, cx);
            } else {
                feedback::themes_not_loaded(invalid, window, cx);
            }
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
        if !resets.is_empty() {
            self.apply_theme(window, cx);
        }
        if result.is_ok() {
            reported.finish(window, cx);
        }
        if let Some(library) = self.library.clone() {
            self.show_library_themes(&library, cx);
            if result.is_ok() {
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
