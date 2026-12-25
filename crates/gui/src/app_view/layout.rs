//! The three-pane layout: the resizable sidebar, its collapsed column, and moving the focus
//! between panes.

use std::ops::Range;

use gpui::{
    AnyElement, App, Context, Entity, FocusHandle, Focusable as _, IntoElement, Pixels,
    StyleRefinement, Window, div, prelude::*, px,
};
use gpui_component::resizable::{ResizableState, h_resizable, resizable_panel};
use gpui_component::{WindowExt as _, window_paddings};

use super::{AppView, Screen};
use crate::keyboard::Pane;
use crate::panes::{CHAT_MIN_WIDTH, SIDEBAR_MIN_WIDTH};
use crate::sidebar::Sidebar;

const SIDEBAR_MAX_WIDTH: Pixels = px(480.);

/// A floating window's shadow can eat into the minimum width. Let the sidebar
/// give up that space without changing the saved preference.
fn sidebar_width_range(content_width: Pixels) -> Range<Pixels> {
    let widest = (content_width - px(CHAT_MIN_WIDTH)).clamp(px(0.), SIDEBAR_MAX_WIDTH);
    px(SIDEBAR_MIN_WIDTH).min(widest)..widest
}

/// The sidebar's position in the horizontal group of panes.
const SIDEBAR_PANEL: usize = 0;

/// The sizes of the panes, with the sidebar as wide as `sidebar_width`, which it takes whenever the
/// window has room for it. Without it the panes would take up the width first drawn, also in a
/// window too narrow for the saved one.
pub(super) fn panes(sidebar_width: f32, cx: &mut Context<ResizableState>) -> ResizableState {
    let mut panes = ResizableState::default();
    panes.insert_panel(Some(px(sidebar_width)), Some(SIDEBAR_PANEL), cx);
    panes
}

/// The sidebar, reusing its last frame until it is notified, so that streaming and typing in the
/// chat do not rebuild every session row.
fn sidebar_view(sidebar: &Entity<Sidebar>, window: &Window) -> AnyElement {
    // A reused gpui view leaves its nodes out of the accessibility tree, which is built anew for
    // each frame, so a screen reader would lose the sidebar.
    if window.is_a11y_active() {
        sidebar.clone().into_any_element()
    } else {
        sidebar
            .clone()
            .cached(StyleRefinement::default().size_full())
            .into_any_element()
    }
}

impl AppView {
    pub fn sidebar_collapsed(&self, cx: &App) -> bool {
        self.settings.read(cx).window().sidebar_collapsed
    }

    pub(super) fn focus_pane(&mut self, pane: Pane, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.screen, Screen::Main) {
            return;
        }
        let focus = match pane {
            Pane::Sidebar => {
                if self.sidebar_collapsed(cx) {
                    self.toggle_sidebar(window, cx);
                }
                self.sidebar.read(cx).search_focus(cx)
            }
            Pane::Messages => self.chat.read(cx).focus_handle(cx),
            Pane::Composer => self.chat.read(cx).composer_focus(cx),
        };
        window.focus(&focus, cx);
        cx.notify();
    }

    /// Puts the keyboard in the composer as a chat comes on screen, unless a dialog has it.
    pub(super) fn focus_shown_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !window.has_active_dialog(cx) {
            self.focus_pane(Pane::Composer, window, cx);
        }
    }

    /// Puts the keyboard in the composer when the control that had it is gone from the window, as a
    /// pressed Retry or a closed toast is. Without a focus no key does anything. A dialog on screen
    /// keeps the keyboard, and one that closes gives the focus back by itself. A link or a Copy
    /// button in a message, which is drawn anew while the reply is written, leaves it to the
    /// message.
    pub(super) fn focus_lost(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let message = self.chat.read(cx).message_losing_focus(window, cx);
        match message {
            Some(message) => window.focus(&message, cx),
            None => self.focus_shown_chat(window, cx),
        }
        // A focus that moves here is drawn with the next frame, which nothing else asks for.
        window.defer(cx, |window, _| window.refresh());
    }

    /// What gets the focus back when the modal being asked for closes: what has it now if the
    /// modal is asked for by key, from a field being typed in or from another dialog, otherwise
    /// the composer. A press of a button leaves the focus on whatever was clicked before it,
    /// where typed text would be lost.
    pub(super) fn focus_after_modal(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> FocusHandle {
        let keeps_focus = window.last_input_was_keyboard()
            || window.has_focused_input(cx)
            || window.has_active_dialog(cx);
        if keeps_focus {
            self.focus_or_composer(window, cx)
        } else {
            self.chat.read(cx).composer_focus(cx)
        }
    }

    /// What has the focus, or the composer when nothing in the window has. A modal that takes
    /// the place of one just closed gives the focus back to this, where that one returned it.
    pub(super) fn focus_or_composer(&self, window: &Window, cx: &Context<Self>) -> FocusHandle {
        window
            .focused(cx)
            .filter(|focused| *focused != self.focus_handle)
            .unwrap_or_else(|| self.chat.read(cx).composer_focus(cx))
    }

    /// Focuses the sidebar's search field, bringing a collapsed sidebar back, unless a modal is
    /// open.
    pub(super) fn search_chats(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.screen, Screen::Main) || window.has_active_dialog(cx) {
            return;
        }
        if self.sidebar_collapsed(cx) {
            self.toggle_sidebar(window, cx);
        }
        self.sidebar
            .update(cx, |sidebar, cx| sidebar.focus_search(window, cx));
    }

    /// Collapses or expands the sidebar. A keyboard focus inside a sidebar that collapses moves
    /// to the composer, since nothing it would stay on is drawn any more.
    pub fn toggle_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.screen, Screen::Main) {
            return;
        }
        let focus_is_in_sidebar = self
            .sidebar
            .read(cx)
            .focus_handle(cx)
            .contains_focused(window, cx);
        if !self.sidebar_collapsed(cx) && focus_is_in_sidebar {
            let composer = self.chat.read(cx).composer_focus(cx);
            window.focus(&composer, cx);
        }
        self.edit_window(
            |window| window.sidebar_collapsed = !window.sidebar_collapsed,
            cx,
        );
        cx.notify();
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
        self.edit_window(
            |window| {
                if let Some(width) = measured.filter(|_| !window.sidebar_collapsed) {
                    window.sidebar_width = width;
                }
            },
            cx,
        );
    }

    pub(super) fn render_layout(&self, window: &Window, cx: &App) -> AnyElement {
        let layout = self.settings.read(cx).window();
        let padding = window_paddings(window);
        let width_range =
            sidebar_width_range(window.viewport_size().width - padding.left - padding.right);
        let sidebar = resizable_panel()
            .size(px(layout.sidebar_width))
            .size_range(width_range)
            .fixed()
            .visible(!layout.sidebar_collapsed)
            .child(sidebar_view(&self.sidebar, window));
        let chat = resizable_panel()
            .size_range(px(CHAT_MIN_WIDTH)..Pixels::MAX)
            .child(self.chat.clone());
        let panes = h_resizable("main-panes")
            .with_state(&self.panes)
            .child(sidebar)
            .child(chat);
        div().size_full().child(panes).into_any_element()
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
    fn only_a_shortage_of_space_can_shrink_the_sidebar_below_its_drag_limit() {
        assert_eq!(sidebar_width_range(px(540.)).start, px(SIDEBAR_MIN_WIDTH));
        assert_eq!(sidebar_width_range(px(480.)), px(160.)..px(160.));
    }

    #[test]
    fn a_wide_window_caps_the_sidebar_at_its_maximum() {
        assert_eq!(sidebar_width_range(px(4000.)).end, SIDEBAR_MAX_WIDTH);
    }
}
