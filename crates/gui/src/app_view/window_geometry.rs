use std::time::Duration;

use gpui::{Context, Pixels, Size, Window, WindowBounds, point, size};
use gpui_component::window_paddings;

use super::AppView;

/// Window moves and resizes arrive continuously; the config is written once they pause.
const GEOMETRY_SAVE_DELAY: Duration = Duration::from_millis(500);

/// What GPUI calls a Wayland session, where no window learns its position.
const WAYLAND: &str = "Wayland";

/// Makes `window`, just opened at the saved size, that large without the shadow it draws around
/// itself. The size a window opens with counts the shadow, which is known by the first frame.
pub(super) fn add_shadow_to_opened_size(window: &Window) {
    let opened = window.bounds().size;
    window.on_next_frame(move |window, _| {
        let WindowBounds::Windowed(outer) = window.window_bounds() else {
            return;
        };
        let shadow = shadow_size(window);
        // KWin on X11 adds the shadow itself, and a tiling window manager gives a size of its own.
        if outer.size == opened && shadow != Size::default() {
            window.resize(opened + shadow);
        }
    });
}

impl AppView {
    pub(super) fn window_bounds_changed(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.record_geometry(window, cx) {
            self.pending_geometry_save = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(GEOMETRY_SAVE_DELAY).await;
                this.update(cx, |view, cx| view.save_window(cx)).ok();
            }));
        }
    }

    /// Saves the window geometry on this thread, for a close that may end the process before a
    /// worker's save would land.
    pub(super) fn save_geometry_now(&self, window: &Window, cx: &mut Context<Self>) {
        self.record_geometry(window, cx);
        self.save_window_now(cx);
    }

    /// Copies the window's restored geometry, without its shadow, into the settings. Maximised and
    /// fullscreen windows are skipped so they do not overwrite the size to restore to. Returns
    /// whether it changed.
    fn record_geometry(&self, window: &Window, cx: &mut Context<Self>) -> bool {
        let WindowBounds::Windowed(outer) = window.window_bounds() else {
            return false;
        };
        let shadow = window_paddings(window);
        let size = outer.size - shadow_size(window);
        let origin = outer.origin + point(shadow.left, shadow.top);
        let placed = cx.compositor_name() != WAYLAND;
        self.settings.update(cx, |settings, _| {
            settings.edit_window(|saved| {
                saved.width = size.width.as_f32().round();
                saved.height = size.height.as_f32().round();
                if placed {
                    saved.x = Some(origin.x.as_f32().round());
                    saved.y = Some(origin.y.as_f32().round());
                }
            })
        })
    }
}

/// How much larger `window` is than what is seen of it. Only sides that are not tiled have a
/// shadow.
fn shadow_size(window: &Window) -> Size<Pixels> {
    let shadow = window_paddings(window);
    size(shadow.left + shadow.right, shadow.top + shadow.bottom)
}
