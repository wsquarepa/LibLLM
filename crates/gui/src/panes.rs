//! The three panes of the main window. Each is its own view so later features can replace its
//! content without touching the layout.

use gpui::{Context, IntoElement, ParentElement, Render, Styled, Window, div};
use gpui_component::{ActiveTheme as _, StyledExt as _, v_flex};

pub const SIDEBAR_HEADING: &str = "Sidebar";
pub const CHAT_HEADING: &str = "Chat";
pub const INSPECTOR_HEADING: &str = "Inspector";

fn pane(heading: &'static str) -> gpui::Div {
    v_flex()
        .size_full()
        .p_4()
        .child(div().text_lg().font_semibold().child(heading))
}

pub struct SidebarPane;

impl Render for SidebarPane {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        pane(SIDEBAR_HEADING)
            .bg(cx.theme().sidebar)
            .text_color(cx.theme().sidebar_foreground)
    }
}

pub struct ChatPane;

impl Render for ChatPane {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        pane(CHAT_HEADING)
    }
}

pub struct InspectorPane;

impl Render for InspectorPane {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        pane(INSPECTOR_HEADING)
            .bg(cx.theme().sidebar)
            .text_color(cx.theme().sidebar_foreground)
    }
}
