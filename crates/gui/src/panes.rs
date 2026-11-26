//! The three panes of the main window. Each is its own view so later features can replace its
//! content without touching the layout.

use gpui::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement, Render,
    StatefulInteractiveElement as _, Styled, Window, div,
};
use gpui_component::{ActiveTheme as _, StyledExt as _, v_flex};

use crate::inspector::SamplingEditor;
use crate::role_pickers::RolePickers;

pub const SIDEBAR_HEADING: &str = "Sidebar";
pub const CHAT_HEADING: &str = "Chat";
pub const INSPECTOR_HEADING: &str = "Inspector";

/// Names the pane's root element so headless tests can find where it was laid out. A no-op
/// outside GPUI's test support.
pub const SIDEBAR_SELECTOR: &str = "sidebar-pane";
pub const CHAT_SELECTOR: &str = "chat-pane";
pub const INSPECTOR_SELECTOR: &str = "inspector-pane";

pub(crate) fn pane(heading: &'static str, selector: &'static str) -> gpui::Div {
    v_flex()
        .debug_selector(|| selector.to_owned())
        .size_full()
        .p_4()
        .child(div().text_lg().font_semibold().child(heading))
}

pub struct InspectorPane {
    roles: Entity<RolePickers>,
    sampling: Entity<SamplingEditor>,
}

impl InspectorPane {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            roles: cx.new(|_| RolePickers::default()),
            sampling: cx.new(|cx| SamplingEditor::new(window, cx)),
        }
    }

    pub fn roles(&self) -> &Entity<RolePickers> {
        &self.roles
    }

    pub fn sampling(&self) -> &Entity<SamplingEditor> {
        &self.sampling
    }
}

impl Render for InspectorPane {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        pane(INSPECTOR_HEADING, INSPECTOR_SELECTOR)
            .id("inspector-pane")
            .overflow_y_scroll()
            .gap_4()
            .bg(cx.theme().sidebar)
            .text_color(cx.theme().sidebar_foreground)
            .child(self.roles.clone())
            .child(self.sampling.clone())
    }
}
