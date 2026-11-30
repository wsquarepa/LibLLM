//! What the two panes of the main window, the sidebar and the chat, share.

pub const SIDEBAR_HEADING: &str = "Sidebar";

/// The narrowest each pane can be dragged, in logical pixels. The window's minimum width is
/// their sum.
pub(crate) const SIDEBAR_MIN_WIDTH: f32 = 200.0;
pub(crate) const CHAT_MIN_WIDTH: f32 = 320.0;

/// Names the pane's root element so headless tests can find where it was laid out. A no-op
/// outside GPUI's test support.
pub const SIDEBAR_SELECTOR: &str = "sidebar-pane";
pub const CHAT_SELECTOR: &str = "chat-pane";
