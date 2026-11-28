//! What the two panes of the main window, the sidebar and the chat, share.

use gpui::{InteractiveElement as _, ParentElement, Styled, div};
use gpui_component::{StyledExt as _, v_flex};

pub const SIDEBAR_HEADING: &str = "Sidebar";
pub const CHAT_HEADING: &str = "Chat";

/// The narrowest each pane can be dragged, in logical pixels. The window's minimum width is
/// their sum.
pub(crate) const SIDEBAR_MIN_WIDTH: f32 = 200.0;
pub(crate) const CHAT_MIN_WIDTH: f32 = 320.0;

/// Names the pane's root element so headless tests can find where it was laid out. A no-op
/// outside GPUI's test support.
pub const SIDEBAR_SELECTOR: &str = "sidebar-pane";
pub const CHAT_SELECTOR: &str = "chat-pane";

pub(crate) fn pane(heading: &'static str, selector: &'static str) -> gpui::Div {
    v_flex()
        .debug_selector(|| selector.to_owned())
        .size_full()
        .p_4()
        .child(div().text_lg().font_semibold().child(heading))
}
