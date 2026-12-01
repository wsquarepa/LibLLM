//! The three-pane layout: the resizable sidebar, its collapsed column, and moving the focus
//! between panes.

use std::ops::Range;

use gpui::{
    AnyElement, Context, Entity, Focusable as _, IntoElement, Pixels, Window, div, prelude::*, px,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::resizable::{ResizableState, h_resizable, resizable_panel};
use gpui_component::{ActiveTheme as _, IconName, WindowExt as _};

use super::{AppView, Screen};
use crate::keyboard::Pane;
use crate::panes::{CHAT_MIN_WIDTH, SIDEBAR_MIN_WIDTH};
use crate::sidebar::{self, EXPAND_SIDEBAR_SELECTOR};

const SIDEBAR_MAX_WIDTH: Pixels = px(480.);

/// The widths the sidebar may take in a window `window_width` wide: never so wide that the chat
/// drops under its minimum, and never under its own minimum, which the window's minimum width
/// leaves room for. The saved width is clamped into this range, not replaced, so it comes back
/// once the window widens again.
fn sidebar_width_range(window_width: Pixels) -> Range<Pixels> {
    let widest =
        (window_width - px(CHAT_MIN_WIDTH)).clamp(px(SIDEBAR_MIN_WIDTH), SIDEBAR_MAX_WIDTH);
    px(SIDEBAR_MIN_WIDTH)..widest
}

/// The sidebar's position in the horizontal group of panes.
const SIDEBAR_PANEL: usize = 0;

impl AppView {
    pub fn sidebar_collapsed(&self) -> bool {
        self.settings.window().sidebar_collapsed
    }

    pub(super) fn focus_pane(&mut self, pane: Pane, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.screen, Screen::Main) {
            return;
        }
        let focus = match pane {
            Pane::Sidebar => {
                if self.sidebar_collapsed() {
                    self.toggle_sidebar(cx);
                }
                self.sidebar.read(cx).focus_handle(cx)
            }
            Pane::Messages => self.chat.read(cx).focus_handle(cx),
            Pane::Composer => self.chat.read(cx).composer_focus(cx),
        };
        window.focus(&focus, cx);
        cx.notify();
    }

    /// Focuses the sidebar's search field, bringing a collapsed sidebar back, unless a modal is
    /// open.
    pub(super) fn search_chats(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.screen, Screen::Main) || window.has_active_dialog(cx) {
            return;
        }
        if self.sidebar_collapsed() {
            self.toggle_sidebar(cx);
        }
        self.sidebar
            .update(cx, |sidebar, cx| sidebar.focus_search(window, cx));
    }

    pub fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.screen, Screen::Main) {
            return;
        }
        self.settings
            .edit_window(|window| window.sidebar_collapsed = !window.sidebar_collapsed);
        self.settings.flush();
        cx.notify();
    }

    fn expand_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_sidebar(cx);
        let collapse = self.sidebar.read(cx).collapse_button_focus().clone();
        window.focus(&collapse, cx);
    }

    /// Persists the sidebar's width once a drag ends. A collapsed sidebar measures zero, so it
    /// keeps the width it had.
    pub(super) fn save_sidebar_width(
        &mut self,
        panes: &Entity<ResizableState>,
        cx: &mut Context<Self>,
    ) {
        let measured = panes
            .read(cx)
            .sizes()
            .get(SIDEBAR_PANEL)
            .filter(|size| **size > px(0.))
            .map(|size| size.as_f32().round());
        self.settings.edit_window(|window| {
            if let Some(width) = measured.filter(|_| !window.sidebar_collapsed) {
                window.sidebar_width = width;
            }
        });
        self.settings.flush();
    }

    /// The narrow column that stands in for a collapsed sidebar.
    fn collapsed_sidebar(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let expand = cx.listener(|view, _, window, cx| view.expand_sidebar(window, cx));
        div()
            .flex_shrink_0()
            .h_full()
            .p_2()
            .bg(cx.theme().sidebar)
            .text_color(cx.theme().sidebar_foreground)
            .child(
                div()
                    .debug_selector(|| EXPAND_SIDEBAR_SELECTOR.to_owned())
                    .child(
                        sidebar::icon_button(
                            "expand-sidebar",
                            IconName::PanelLeftOpen,
                            "Expand sidebar",
                        )
                        .ghost()
                        .track_focus(&self.expand_sidebar_focus)
                        .on_click(expand),
                    ),
            )
    }

    pub(super) fn render_layout(&self, window: &Window, cx: &Context<Self>) -> AnyElement {
        let layout = self.settings.window();
        let width_range = sidebar_width_range(window.viewport_size().width);
        let sidebar = resizable_panel()
            .size(px(layout.sidebar_width).clamp(width_range.start, width_range.end))
            .size_range(width_range)
            .fixed()
            .visible(!layout.sidebar_collapsed)
            .child(self.sidebar.clone());
        let chat = resizable_panel()
            .size_range(px(CHAT_MIN_WIDTH)..Pixels::MAX)
            .child(self.chat.clone());
        let panes = h_resizable("main-panes")
            .with_state(&self.panes)
            .child(sidebar)
            .child(chat);
        div()
            .flex()
            .size_full()
            .when(layout.sidebar_collapsed, |row| {
                row.child(self.collapsed_sidebar(cx))
            })
            .child(div().flex_1().min_w_0().h_full().child(panes))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sidebar_leaves_the_chat_its_minimum_width() {
        let range = sidebar_width_range(px(SIDEBAR_MIN_WIDTH + CHAT_MIN_WIDTH + 30.));
        assert_eq!(range.end, px(SIDEBAR_MIN_WIDTH + 30.));
    }

    #[test]
    fn the_sidebar_never_drops_under_its_own_minimum() {
        let range = sidebar_width_range(px(300.));
        assert_eq!(range, px(SIDEBAR_MIN_WIDTH)..px(SIDEBAR_MIN_WIDTH));
    }

    #[test]
    fn a_wide_window_caps_the_sidebar_at_its_maximum() {
        assert_eq!(sidebar_width_range(px(4000.)).end, SIDEBAR_MAX_WIDTH);
    }
}
