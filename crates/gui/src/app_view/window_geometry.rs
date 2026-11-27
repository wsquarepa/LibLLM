use std::time::Duration;

use gpui::{Context, Window, WindowBounds};

use super::AppView;

/// Window moves and resizes arrive continuously; the config is written once they pause.
const GEOMETRY_SAVE_DELAY: Duration = Duration::from_millis(500);

impl AppView {
    pub(super) fn window_bounds_changed(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.record_geometry(window) {
            self.pending_geometry_save = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(GEOMETRY_SAVE_DELAY).await;
                this.update(cx, |view, _| view.settings.flush()).ok();
            }));
        }
    }

    pub(super) fn save_geometry_now(&mut self, window: &Window) {
        self.record_geometry(window);
        self.settings.flush();
    }

    /// Copies the window's restored geometry into the settings. Maximised and fullscreen windows
    /// are skipped so they do not overwrite the size to restore to. Returns whether it changed.
    fn record_geometry(&mut self, window: &Window) -> bool {
        let WindowBounds::Windowed(bounds) = window.window_bounds() else {
            return false;
        };
        self.settings.edit_window(|saved| {
            saved.width = bounds.size.width.as_f32().round();
            saved.height = bounds.size.height.as_f32().round();
            saved.x = Some(bounds.origin.x.as_f32().round());
            saved.y = Some(bounds.origin.y.as_f32().round());
        })
    }
}
