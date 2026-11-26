//! The three panes of the main window. Each is its own view so later features can replace its
//! content without touching the layout.

use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable, InteractiveElement as _,
    IntoElement, ParentElement, Render, StatefulInteractiveElement as _, Styled, Window, div,
    prelude::FluentBuilder as _,
};
use gpui_component::{ActiveTheme as _, StyledExt as _, v_flex};

use crate::inspector::SamplingEditor;
use crate::role_pickers::RolePickers;
use crate::theme;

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
    focus_handle: FocusHandle,
    roles: Entity<RolePickers>,
    sampling: Entity<SamplingEditor>,
}

impl Focusable for InspectorPane {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl InspectorPane {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
            roles: cx.new(RolePickers::new),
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
            .role(gpui::Role::Region)
            .aria_label(INSPECTOR_HEADING)
            .track_focus(&self.focus_handle)
            .map(|element| theme::focus_ring(element, false, cx))
            .focus(|style| theme::focus_ring(style, true, cx))
            .overflow_y_scroll()
            .gap_4()
            .bg(cx.theme().sidebar)
            .text_color(cx.theme().sidebar_foreground)
            .child(self.roles.clone())
            .child(self.sampling.clone())
    }
}
