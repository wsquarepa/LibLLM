//! Saving an export to the file the user chooses: the platform's save dialog, which opens in
//! the folder of the last export, the write, and the toast that names the file. Conversation
//! exports and the Library's item exports share it.

use std::path::{Path, PathBuf};

use adamantine_app::conversation_export::{ExportFormat, RangeEnd, export_conversation};
use adamantine_app::export_file::{ExportFile, write_export};
use adamantine_core::text::error_chain;
use gpui::{App, Context, Window};
use gpui_component::notification::NotificationType;

use super::backend::ModelStatus;
use super::worker::{DATABASE_CLOSED, read_database, run_blocking};
use super::{AppView, feedback};

const CONVERSATION_EXPORT_FAILED: &str = "Could not export the conversation";

/// Logs `error` and shows `failure_title` with it as the details.
pub(super) fn report_export_failure(
    failure_title: &'static str,
    error: &anyhow::Error,
    window: &mut Window,
    cx: &mut App,
) {
    tracing::error!(error = %error_chain(error.as_ref()), title = failure_title, "app_view.export");
    feedback::failure(failure_title, format!("{error:#}"), window, cx);
}

impl AppView {
    /// Where the next export's save dialog opens: the folder of the last export saved in this
    /// run, else the home directory. The platform picks when there is neither.
    pub(super) fn export_folder(&self) -> PathBuf {
        self.last_export_folder
            .clone()
            .or_else(dirs::home_dir)
            .unwrap_or_default()
    }

    /// Remembers the folder of `written`, an export just saved, for the next export's dialog.
    pub(super) fn exported_to(&mut self, written: &Path) {
        self.last_export_folder = written.parent().map(Path::to_path_buf);
    }

    /// Renders the Branch path of the stored session `id` in `format` off the foreground, then
    /// saves it through [`Self::save_export`]. The open session's Model falls back to the model
    /// the server has loaded.
    pub(super) fn export_conversation(
        &mut self,
        id: String,
        format: ExportFormat,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(location) = self.database_location() else {
            report_export_failure(
                CONVERSATION_EXPORT_FAILED,
                &anyhow::Error::msg(DATABASE_CLOSED),
                window,
                cx,
            );
            return;
        };
        let loaded_model = match &self.backend.model {
            ModelStatus::Ready(model) if self.open_session_id() == Some(id.as_str()) => {
                Some(model.clone())
            }
            _ => None,
        };
        let config = self.saved_config.clone();
        let rendering = read_database(cx, location, move |db| {
            export_conversation(
                db,
                &config,
                &id,
                RangeEnd::Head,
                format,
                loaded_model.as_deref(),
            )
        });
        cx.spawn_in(window, async move |this, cx| {
            let rendered = rendering.await;
            this.update_in(cx, |view, window, cx| match rendered {
                Ok(export) => {
                    view.save_export(export, CONVERSATION_EXPORT_FAILED, None, window, cx)
                }
                Err(error) => report_export_failure(CONVERSATION_EXPORT_FAILED, &error, window, cx),
            })
            .ok();
        })
        .detach();
    }

    /// Asks where to save `export` with the platform's dialog, writes it there and toasts the
    /// path, followed by `caveat` as a warning when there is one. A cancelled dialog does nothing,
    /// and a failure is reported under `failure_title`.
    pub(super) fn save_export(
        &mut self,
        export: ExportFile,
        failure_title: &'static str,
        caveat: Option<&'static str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let directory = self.export_folder();
        let chosen = cx.prompt_for_new_path(&directory, Some(&export.file_name));
        cx.spawn_in(window, async move |this, cx| {
            let path = match chosen.await {
                Ok(Ok(Some(path))) => path,
                Ok(Ok(None)) => return,
                Ok(Err(error)) => {
                    this.update_in(cx, |_, window, cx| {
                        report_export_failure(failure_title, &error, window, cx);
                    })
                    .ok();
                    return;
                }
                Err(error) => {
                    let error = anyhow::Error::new(error);
                    this.update_in(cx, |_, window, cx| {
                        report_export_failure(failure_title, &error, window, cx);
                    })
                    .ok();
                    return;
                }
            };
            let ExportFile {
                name,
                contents,
                mode,
                ..
            } = export;
            let target = path.clone();
            let Ok(writing) = this.update(cx, |_, cx| {
                run_blocking(cx, move || write_export(&target, &contents, mode))
            }) else {
                return;
            };
            let written = writing.await;
            this.update_in(cx, |view, window, cx| match written {
                Ok(()) => {
                    view.exported_to(&path);
                    let exported = format!("Exported \"{name}\" to {}", path.display());
                    let (level, message) = match caveat {
                        Some(caveat) => {
                            (NotificationType::Warning, format!("{exported}. {caveat}"))
                        }
                        None => (NotificationType::Success, exported),
                    };
                    feedback::file_written(level, message, path, window, cx);
                }
                Err(error) => report_export_failure(failure_title, &error, window, cx),
            })
            .ok();
        })
        .detach();
    }
}
