//! The slim bar above the panes that announces a newer release. It only links to the release page;
//! the app never downloads or installs anything.

use adamantine_app::update_check::NewerRelease;
use gpui::{Context, InteractiveElement as _, IntoElement};
use gpui_component::button::{Button, ButtonVariants as _};

use crate::app_view::AppView;
use crate::notice_bar::{self, Tone};

/// Names the bar's root, its release-page button and its dismiss button so headless tests can
/// find where they were laid out. A no-op outside GPUI's test support.
pub const NOTICE_SELECTOR: &str = "update-notice";
pub const OPEN_RELEASE_SELECTOR: &str = "update-notice-open";
pub const DISMISS_SELECTOR: &str = "update-notice-dismiss";

pub fn render(release: &NewerRelease, cx: &mut Context<AppView>) -> impl IntoElement {
    let open = Button::new("update-notice-open")
        .debug_selector(|| OPEN_RELEASE_SELECTOR.to_owned())
        .primary()
        .label("Open release page")
        .on_click(cx.listener(|view, _, _, cx| view.open_release_page(cx)));
    let dismiss = Button::new("update-notice-dismiss")
        .debug_selector(|| DISMISS_SELECTOR.to_owned())
        .label("Dismiss")
        .on_click(cx.listener(|view, _, _, cx| view.dismiss_update_notice(cx)));
    notice_bar::bar(
        NOTICE_SELECTOR,
        Tone::Info,
        format!("Adamantine Chat {} is available.", release.version),
        [open, dismiss],
        cx,
    )
}
