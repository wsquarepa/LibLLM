//! Saving an exported item to the file the user chooses: the platform's save dialog, the write,
//! and the toast that names the file. The World books and the presets share it.

use adamantine_app::export_file::{ExportFile, write_export};
use adamantine_core::text::error_chain;
use gpui::{App, Context, Window};
use gpui_component::notification::NotificationType;

use super::worker::run_blocking;
use super::{AppView, feedback};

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
        // The platform picks where the dialog opens when there is no home directory.
        let directory = dirs::home_dir().unwrap_or_default();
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
            let ExportFile { name, json, .. } = export;
            let target = path.clone();
            let Ok(writing) = this.update(cx, |_, cx| {
                run_blocking(cx, move || write_export(&target, &json))
            }) else {
                return;
            };
            let written = writing.await;
            this.update_in(cx, |_, window, cx| match written {
                Ok(()) => {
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
