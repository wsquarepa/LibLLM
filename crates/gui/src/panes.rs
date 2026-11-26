//! The three panes of the main window. Each is its own view so later features can replace its
//! content without touching the layout.

use gpui::{
    Context, InteractiveElement as _, IntoElement, ParentElement, Render, Styled, Window, div,
};
use gpui_component::{ActiveTheme as _, StyledExt as _, v_flex};

pub const SIDEBAR_HEADING: &str = "Sidebar";
pub const CHAT_HEADING: &str = "Chat";
pub const INSPECTOR_HEADING: &str = "Inspector";

/// Names the pane's root element so headless tests can find where it was laid out. A no-op
/// outside GPUI's test support.
pub const SIDEBAR_SELECTOR: &str = "sidebar-pane";
pub const CHAT_SELECTOR: &str = "chat-pane";
pub const INSPECTOR_SELECTOR: &str = "inspector-pane";

fn pane(heading: &'static str, selector: &'static str) -> gpui::Div {
    v_flex()
        .debug_selector(|| selector.to_owned())
        .size_full()
        .p_4()
        .child(div().text_lg().font_semibold().child(heading))
}

pub struct SidebarPane;

impl Render for SidebarPane {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        pane(SIDEBAR_HEADING, SIDEBAR_SELECTOR)
            .bg(cx.theme().sidebar)
            .text_color(cx.theme().sidebar_foreground)
    }
}

pub struct ChatPane;

impl Render for ChatPane {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        pane(CHAT_HEADING, CHAT_SELECTOR)
    }
}

pub struct InspectorPane;

impl Render for InspectorPane {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        pane(INSPECTOR_HEADING, INSPECTOR_SELECTOR)
            .bg(cx.theme().sidebar)
            .text_color(cx.theme().sidebar_foreground)
    }
}
