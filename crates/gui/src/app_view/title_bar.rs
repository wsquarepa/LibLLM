//! The bar the app draws across the top of the window in place of the OS title bar, on every
//! screen: the sidebar toggle (on the main screen only) and the wordmark at the left, the
//! window controls at the right, and the rest a grip for moving the window.
//!
//! The toolkit's [`TitleBar`] draws the controls where the app owns them (Linux with
//! client-side decorations; Windows draws them as caption buttons the OS hit-tests, and macOS
//! keeps its traffic lights), so this module only fills it and routes its Close control.

use gpui::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Styled as _, div, px,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::{IconName, StyledExt as _, TitleBar, h_flex};

use super::{AppView, Screen};
use crate::dialog_controls::icon_button;

pub const TOGGLE_SIDEBAR_SELECTOR: &str = "toggle-sidebar-button";
pub const WORDMARK_SELECTOR: &str = "title-bar-wordmark";

const WORDMARK: &str = "ADMC";
const WORDMARK_SIZE: Pixels = px(15.);
const CONTENT_GAP: Pixels = px(8.);

impl AppView {
    pub(super) fn title_bar(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let view = cx.weak_entity();
        // On Linux the toolkit's Close control removes the window unless told otherwise, which
        // would skip the close backup and the unsaved-changes guard that the OS's own close
        // request takes through `on_window_should_close`.
        let title_bar = TitleBar::new().on_close_window(move |_, window, cx| {
            view.update(cx, |view, cx| view.close_window(window, cx))
                .ok();
        });
        let toggle = matches!(self.screen, Screen::Main).then(|| self.sidebar_toggle(cx));
        title_bar.child(
            h_flex().gap(CONTENT_GAP).children(toggle).child(
                div()
                    .debug_selector(|| WORDMARK_SELECTOR.to_owned())
                    .text_size(WORDMARK_SIZE)
                    .font_semibold()
                    .child(WORDMARK),
            ),
        )
    }

    /// The one button that collapses and expands the sidebar. It keeps its place in either
    /// state, and only its icon and name change.
    fn sidebar_toggle(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let (icon, name) = if self.sidebar_collapsed(cx) {
            (IconName::PanelLeftOpen, "Expand sidebar")
        } else {
            (IconName::PanelLeft, "Collapse sidebar")
        };
        div()
            .debug_selector(|| TOGGLE_SIDEBAR_SELECTOR.to_owned())
            .flex_shrink_0()
            .child(
                icon_button("toggle-sidebar", icon, name)
                    .tooltip(name)
                    .ghost()
                    .on_click(cx.listener(|view, _, window, cx| view.toggle_sidebar(window, cx))),
            )
    }
}
