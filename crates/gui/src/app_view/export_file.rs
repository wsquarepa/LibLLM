//! Saving an exported JSON file where the platform's save dialog says.

use adamantine_app::worldbooks::write_export;
use gpui::{App, Context, Window};

use super::worker::run_blocking;
use super::{AppView, feedback};

/// What an export is saved as: the item's `name` for the toast, the `file_name` the dialog
/// suggests and the `json` to write.
pub(super) struct ExportFile {
    pub(super) name: String,
    pub(super) file_name: String,
    pub(super) json: String,
}

/// Reports a failed export to the user, as the kind of item exported words it.
pub(super) type ReportFailure = fn(&anyhow::Error, &mut Window, &mut App);

impl AppView {
    /// Asks where to save `export` with the platform's dialog, writes it there off the
    /// foreground and toasts the path. A cancelled dialog does nothing. A failure of the dialog
    /// or the write goes to `report`.
    pub(super) fn save_export_file(
        &mut self,
        export: ExportFile,
        report: ReportFailure,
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
                    this.update_in(cx, |_, window, cx| report(&error, window, cx))
                        .ok();
                    return;
                }
                Err(error) => {
                    let error = anyhow::Error::new(error);
                    this.update_in(cx, |_, window, cx| report(&error, window, cx))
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
                    let message = format!("Exported \"{name}\" to {}", path.display());
                    feedback::file_written(message, path, window, cx);
                }
                Err(error) => report(&error, window, cx),
            })
            .ok();
        })
        .detach();
    }
}
