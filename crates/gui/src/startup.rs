//! Process-level setup shared by the `adamantine` binary and the headless view tests.

#[cfg(unix)]
use std::io;
use std::ops::ControlFlow;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use adamantine_app::chat::Clock;
use adamantine_app::os_reauth::policy_install::PolicyInstaller;
use adamantine_app::os_reauth::{AppWindowSlot, OsAuthenticator};
use adamantine_app::remembered_device::CredentialStore;
use adamantine_app::settings::Environment;
use adamantine_app::update_check::UpdateCheck;
use adamantine_core::config::{Config, WindowConfig};
#[cfg(unix)]
use adamantine_core::text::error_chain;
use anyhow::Context as _;
use gpui::{
    AnyWindowHandle, App, AppContext, Bounds, Context, Menu, MenuItem, Pixels, Point, Task,
    TitlebarOptions, Window, WindowBounds, WindowDecorations, WindowHandle, WindowOptions, point,
    px, size,
};
use gpui_component::input::CursorBlink;
use gpui_component::{Root, TITLE_BAR_HEIGHT, Theme, TitleBar};
#[cfg(windows)]
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use crate::app_view::{AppView, Quit};
use crate::assets;
use crate::code_highlighter;
use crate::keyboard;
use crate::launch::Startup;
use crate::panes::{CHAT_MIN_WIDTH, SIDEBAR_MIN_WIDTH};
use crate::{theme, tokio_bridge};

pub const WINDOW_TITLE: &str = "Adamantine Chat";

/// Sets the Wayland `app_id` and the X11 window class.
pub const APP_ID: &str = "dev.wsquarepa.Adamantine";

pub const MIN_WINDOW_WIDTH: f32 = SIDEBAR_MIN_WIDTH + CHAT_MIN_WIDTH;
pub const MIN_WINDOW_HEIGHT: f32 = 400.0;

/// How much of the app's title bar has to show on one display for the user to drag the window
/// back.
const GRABBABLE_TITLE_WIDTH: f32 = 100.0;

/// How long the caret blinks after the last key, edit, caret move or focus before it stays on.
/// Every blink redraws the whole window, every message row included.
const CARET_IDLE_TIMEOUT: Duration = Duration::from_secs(10);

/// The saved position, if a window `width` wide placed there still shows enough of its title bar
/// on a connected display to be dragged. A window restored to a monitor that is gone, or almost
/// entirely past a display's edge, would be unreachable.
fn restorable_origin(
    window: &WindowConfig,
    width: Pixels,
    displays: &[Bounds<Pixels>],
) -> Option<Point<Pixels>> {
    let (x, y) = (window.x?, window.y?);
    if !(x.is_finite() && y.is_finite()) {
        return None;
    }
    let origin = point(px(x), px(y));
    let title_bar = Bounds::new(origin, size(width, TITLE_BAR_HEIGHT));
    let grabbable = displays.iter().any(|display| {
        let shown = title_bar.intersect(display).size;
        shown.width >= px(GRABBABLE_TITLE_WIDTH) && shown.height >= TITLE_BAR_HEIGHT
    });
    grabbable.then_some(origin)
}

/// Window options that restore the saved size and, when it is still valid, the saved position.
/// A size below the minimum (or not a number) falls back to the minimum.
pub fn window_options(window: &WindowConfig, cx: &App) -> WindowOptions {
    let window_size = size(
        px(window.width.max(MIN_WINDOW_WIDTH)),
        px(window.height.max(MIN_WINDOW_HEIGHT)),
    );
    let displays: Vec<_> = cx
        .displays()
        .iter()
        .map(|display| display.bounds())
        .collect();
    let bounds = match restorable_origin(window, window_size.width, &displays) {
        Some(origin) => Bounds {
            origin,
            size: window_size,
        },
        None => Bounds::centered(None, window_size, cx),
    };
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(size(px(MIN_WINDOW_WIDTH), px(MIN_WINDOW_HEIGHT))),
        // The OS title bar is hidden on every platform; the app draws its own (`AppView`). On
        // Linux the window asks for client-side decorations, which a compositor may still
        // refuse, and then its own bar stays and the app's draws no window controls.
        titlebar: Some(TitlebarOptions {
            title: Some(WINDOW_TITLE.into()),
            ..TitleBar::title_bar_options()
        }),
        app_owns_titlebar_drag: true,
        window_decorations: Some(WindowDecorations::Client),
        app_id: Some(APP_ID.to_owned()),
        ..Default::default()
    }
}

/// Registers the bundled fonts, initialises the component toolkit, builds the built-in themes and
/// sets up the key bindings and tokio bridge. Call once before opening a window. Returns an error
/// if asset registration, a built-in theme or runtime startup fails.
pub fn init(cx: &mut App) -> gpui::Result<()> {
    assets::register_fonts(cx)?;
    gpui_component::init(cx);
    Theme::update(cx, |theme| {
        theme.cursor_blink = CursorBlink::default().with_idle_timeout(CARET_IDLE_TIMEOUT);
    });
    code_highlighter::install_for_theme(cx);
    theme::load_built_ins(cx).context("failed to load the bundled Light and Dark themes")?;
    crate::app_view::feedback::configure(cx);
    keyboard::bind_keys(cx);
    Ok(tokio_bridge::init(cx)?)
}

/// Process inputs supplied by the binary and replaceable by headless tests.
pub struct ProcessInputs {
    pub environment: Environment,
    pub askpass: Option<PathBuf>,
    pub credential_store: Option<Arc<dyn CredentialStore>>,
    /// The OS re-authentication a gated remembered device runs before its keys are used.
    pub authenticator: Arc<dyn OsAuthenticator>,
    /// Where the main window is recorded as the owner of the authenticator's prompt when it
    /// opens; the authenticator holds a clone. Only Windows records it.
    pub prompt_owner: AppWindowSlot,
    /// What installs the polkit action when the check reports it missing; `None` where the
    /// check needs no installed policy.
    pub policy_installer: Option<Arc<dyn PolicyInstaller>>,
    /// What replies' thinking is timed by.
    pub clock: Clock,
}

/// Opens the main window for `config`, showing the screen `startup` calls for. `update_check`
/// says which build to look for a newer release of, and where. `inputs` supplies settings
/// overrides and automatic unlock inputs. The toolkit's `Root` hosts the app view.
///
/// The window opens on the foreground executor's next turn; the task resolves to its handle, or
/// to an error if the toolkit cannot open it or the app is quitting by then. Dropping the task
/// before then cancels the window.
pub fn open_main_window(
    cx: &mut App,
    config: Config,
    startup: Startup,
    update_check: UpdateCheck,
    inputs: ProcessInputs,
) -> Task<gpui::Result<WindowHandle<Root>>> {
    let options = window_options(&config.window, cx);
    cx.open_window(options, move |window, cx| {
        // Before the view exists, so its automatic unlock never asks for a prompt with no owner.
        #[cfg(windows)]
        record_prompt_owner(window, &inputs.prompt_owner);
        let view = cx.new(|cx| AppView::new(config, startup, update_check, inputs, window, cx));
        cx.new(|cx| Root::new(view, window, cx))
    })
}

/// Records `window`'s Win32 handle in `slot`, so that Windows Hello's prompt is owned by it. A
/// window without one leaves the slot empty, and the check then reports itself unavailable.
#[cfg(windows)]
fn record_prompt_owner(window: &Window, slot: &AppWindowSlot) {
    match HasWindowHandle::window_handle(window).map(|handle| handle.as_raw()) {
        Ok(RawWindowHandle::Win32(handle)) => slot.record_win32_handle(handle.hwnd),
        Ok(handle) => tracing::warn!(?handle, "launch.prompt_owner_not_win32"),
        Err(error) => tracing::warn!(%error, "launch.prompt_owner_unavailable"),
    }
}

/// Answers one SIGTERM or SIGINT. The app view of `window` quits without prompting, and a window
/// without one quits the app outright, as does a window that is gone. `Break` means that no
/// window is left to answer another signal.
pub fn answer_quit_signal(window: WindowHandle<Root>, cx: &mut App) -> ControlFlow<()> {
    quit_through(window, cx, AppView::quit_from_signal)
}

/// Sets the app's menu, which only macOS shows, and answers its Quit by closing `window` as its
/// close button does, so the unsaved-changes guard and the closing backup come first. A window
/// that is gone quits the app outright. Call after [`init`], whose key bindings the menu shows.
pub fn set_app_menu(cx: &mut App, window: WindowHandle<Root>) {
    cx.on_action(move |_: &Quit, cx| {
        // The focused window dispatches the action from within its own update, and a window
        // cannot be updated again until that ends.
        cx.defer(move |cx| {
            let _ = quit_through(window, cx, AppView::close_window);
        });
    });
    cx.set_menus([
        Menu::new(WINDOW_TITLE).items([MenuItem::action(format!("Quit {WINDOW_TITLE}"), Quit)])
    ]);
}

/// Has the app view of `window` quit through `close`. A window without one quits the app
/// outright, as does a window that is gone, which is `Break`.
fn quit_through(
    window: WindowHandle<Root>,
    cx: &mut App,
    close: impl FnOnce(&mut AppView, &mut Window, &mut Context<AppView>),
) -> ControlFlow<()> {
    // Updating the window without its root leaves the root free for the dialogs `close` opens.
    let routed = AnyWindowHandle::from(window).update(cx, |root, window, cx| {
        let view = root
            .downcast::<Root>()
            .and_then(|root| root.read(cx).view().clone().downcast::<AppView>());
        let Ok(view) = view else {
            tracing::error!(window = ?window.window_handle(), "launch.quit_app_view_missing");
            cx.quit();
            return;
        };
        view.update(cx, |view, cx| close(view, window, cx));
    });
    match routed {
        Ok(()) => ControlFlow::Continue(()),
        Err(error) => {
            tracing::debug!(
                error = format_args!("{error:#}"),
                "launch.quit_window_unavailable"
            );
            cx.quit();
            ControlFlow::Break(())
        }
    }
}

/// Answers each SIGTERM and SIGINT with [`answer_quit_signal`] for as long as `window` is there.
/// Call after [`init`]. Returns an I/O error if either listener cannot be registered.
#[cfg(unix)]
pub fn watch_quit_signals(cx: &App, window: WindowHandle<Root>) -> io::Result<()> {
    let (mut signals, waiter) = tokio_bridge::quit_signals(cx)?;
    cx.spawn(async move |cx| {
        while signals.recv().await.is_some() {
            if cx.update(|cx| answer_quit_signal(window, cx)).is_break() {
                return;
            }
        }
        if let Err(error) = waiter.await {
            tracing::error!(error = %error_chain(&error), "launch.quit_signal");
        }
    })
    .detach();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn display() -> Bounds<Pixels> {
        Bounds::new(point(px(0.), px(0.)), size(px(1920.), px(1080.)))
    }

    fn at(x: Option<f32>, y: Option<f32>) -> WindowConfig {
        WindowConfig {
            x,
            y,
            ..WindowConfig::default()
        }
    }

    #[test]
    fn the_minimum_width_holds_only_the_sidebar_and_the_chat() {
        assert_eq!(MIN_WINDOW_WIDTH, 520.0);
    }

    #[test]
    fn saved_origin_on_a_display_is_restored() {
        let origin = restorable_origin(&at(Some(100.0), Some(50.0)), px(800.), &[display()]);
        assert_eq!(origin, Some(point(px(100.), px(50.))));
    }

    #[test]
    fn saved_origin_off_every_display_is_dropped() {
        assert_eq!(
            restorable_origin(&at(Some(4000.0), Some(50.0)), px(800.), &[display()]),
            None
        );
        assert_eq!(
            restorable_origin(&at(Some(-900.0), Some(50.0)), px(800.), &[display()]),
            None
        );
    }

    #[test]
    fn a_window_almost_past_the_right_edge_is_dropped() {
        assert_eq!(
            restorable_origin(&at(Some(1900.0), Some(50.0)), px(800.), &[display()]),
            None
        );
    }

    #[test]
    fn a_title_bar_above_the_display_is_dropped() {
        assert_eq!(
            restorable_origin(&at(Some(100.0), Some(-20.0)), px(800.), &[display()]),
            None
        );
        assert_eq!(
            restorable_origin(&at(Some(100.0), Some(1070.0)), px(800.), &[display()]),
            None
        );
    }

    #[test]
    fn a_window_reaching_past_the_left_edge_with_its_title_bar_showing_is_restored() {
        let origin = restorable_origin(&at(Some(-300.0), Some(50.0)), px(800.), &[display()]);
        assert_eq!(origin, Some(point(px(-300.), px(50.))));
    }

    #[test]
    fn missing_or_non_finite_origin_is_dropped() {
        assert_eq!(
            restorable_origin(&at(None, Some(50.0)), px(800.), &[display()]),
            None
        );
        assert_eq!(
            restorable_origin(&at(Some(f32::NAN), Some(50.0)), px(800.), &[display()]),
            None
        );
    }
}
