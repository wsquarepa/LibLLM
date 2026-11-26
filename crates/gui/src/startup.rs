//! Process-level setup shared by the `adamantine` binary and the headless view tests.

use gpui::{App, AppContext, TitlebarOptions, WindowHandle, WindowOptions};
use gpui_component::Root;

use crate::app_view::AppView;
use crate::tokio_bridge::{self, TokioBridgeError};

pub const WINDOW_TITLE: &str = "Adamantine Chat";

/// Sets the Wayland `app_id` and the X11 window class.
pub const APP_ID: &str = "dev.wsquarepa.Adamantine";

pub fn window_options() -> WindowOptions {
    WindowOptions {
        titlebar: Some(TitlebarOptions {
            title: Some(WINDOW_TITLE.into()),
            ..Default::default()
        }),
        app_id: Some(APP_ID.to_owned()),
        ..Default::default()
    }
}

/// Initialises the component toolkit and the tokio bridge. Call once before opening a window.
pub fn init(cx: &mut App) -> Result<(), TokioBridgeError> {
    gpui_component::init(cx);
    tokio_bridge::init(cx)
}

/// Opens the main window. The toolkit requires its `Root` as the window's root view; the app's own
/// view is the `Root`'s content.
pub fn open_main_window(cx: &mut App) -> gpui::Result<WindowHandle<Root>> {
    cx.open_window(window_options(), |window, cx| {
        let view = cx.new(|_| AppView::new());
        cx.new(|cx| Root::new(view, window, cx))
    })
}
