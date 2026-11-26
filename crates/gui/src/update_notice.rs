//! The slim bar above the panes that announces a newer release. It only links to the release page;
//! the app never downloads or installs anything.

use adamantine_app::update_check::NewerRelease;
use gpui::{Context, InteractiveElement as _, IntoElement, ParentElement as _, Styled as _, div};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{ActiveTheme as _, h_flex};

use crate::app_view::AppView;

/// Names the bar's root, its release-page button and its dismiss button so headless tests can
/// find where they were laid out. A no-op outside GPUI's test support.
pub const NOTICE_SELECTOR: &str = "update-notice";
pub const OPEN_RELEASE_SELECTOR: &str = "update-notice-open";
pub const DISMISS_SELECTOR: &str = "update-notice-dismiss";

pub fn render(release: &NewerRelease, cx: &mut Context<AppView>) -> impl IntoElement {
    h_flex()
        .debug_selector(|| NOTICE_SELECTOR.to_owned())
        .w_full()
        .gap_3()
        .px_4()
        .py_2()
        .items_center()
        .bg(cx.theme().accent)
        .text_color(cx.theme().accent_foreground)
        .child(
            div()
                .flex_1()
                .child(format!("Adamantine Chat {} is available.", release.version)),
        )
        .child(
            Button::new("update-notice-open")
                .debug_selector(|| OPEN_RELEASE_SELECTOR.to_owned())
                .primary()
                .label("Open release page")
                .on_click(cx.listener(|view, _, _, cx| view.open_release_page(cx))),
        )
        .child(
            Button::new("update-notice-dismiss")
                .debug_selector(|| DISMISS_SELECTOR.to_owned())
                .label("Dismiss")
                .on_click(cx.listener(|view, _, _, cx| view.dismiss_update_notice(cx))),
        )
}
