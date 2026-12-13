//! The top of the sidebar: the search field with the Library and New session buttons.

use gpui::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _, Pixels,
    StatefulInteractiveElement as _, Styled, Window, div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Escape, Input, MoveDown};
use gpui_component::tooltip::Tooltip;
use gpui_component::{ActiveTheme as _, Icon, IconName, Sizable as _, h_flex};
use gpui_kit_assets::IconName as ExtraIcon;

use crate::dialog_controls::icon_button;

use super::{
    CONTROL_SIZE, LIBRARY_BUTTON_SELECTOR, NEW_CHAT_SELECTOR, SEARCH_FIELD_SELECTOR,
    SEARCH_TOOLTIP, Sidebar, SidebarEvent,
};

const ACTION_GAP: Pixels = px(6.);
const SEARCH_ICON_SIZE: Pixels = px(14.);

fn named(selector: &'static str, button: Button) -> impl IntoElement {
    div()
        .debug_selector(|| selector.to_owned())
        .flex_shrink_0()
        .child(button)
}

impl Sidebar {
    pub(super) fn header(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let library = icon_button("open-library", ExtraIcon::LibraryBig, "Library")
            .tooltip("Library")
            .secondary()
            .border_1()
            .on_click(cx.listener(|_, _, _, cx| cx.emit(SidebarEvent::OpenLibrary)));
        let new_chat = icon_button("new-chat", IconName::Plus, "New session")
            .tooltip("New session")
            .primary()
            .track_focus(&self.new_chat_focus)
            .on_click(cx.listener(|_, _, _, cx| cx.emit(SidebarEvent::NewChat)));
        // `Input::h` sizes only a multi-line editor's text area; the field's own box takes
        // `Styled::h`.
        let search = Styled::h(
            Input::new(&self.search)
                .py_0()
                .text_base()
                .cleanable(true)
                .aria_label("Search sessions")
                .prefix(
                    Icon::new(IconName::Search)
                        .with_size(SEARCH_ICON_SIZE)
                        .text_color(cx.theme().muted_foreground),
                ),
            CONTROL_SIZE,
        );

        h_flex()
            .flex_wrap()
            .flex_shrink_0()
            .gap(ACTION_GAP)
            .child(
                div()
                    .id("sidebar-search-field")
                    .debug_selector(|| SEARCH_FIELD_SELECTOR.to_owned())
                    .flex_1()
                    .min_w(px(88.))
                    .tooltip(|window, cx| {
                        Tooltip::element(|_, _| {
                            div()
                                .debug_selector(|| SEARCH_TOOLTIP.to_owned())
                                .child(SEARCH_TOOLTIP)
                        })
                        .build(window, cx)
                    })
                    .capture_action(cx.listener(|sidebar, _: &MoveDown, window, cx| {
                        sidebar.enter_results(window, cx);
                    }))
                    .capture_action(cx.listener(|sidebar, _: &Escape, window, cx| {
                        sidebar.clear_search(window, cx);
                    }))
                    .child(search),
            )
            .child(
                h_flex()
                    .flex_shrink_0()
                    .gap(ACTION_GAP)
                    .child(named(LIBRARY_BUTTON_SELECTOR, library))
                    .child(named(NEW_CHAT_SELECTOR, new_chat)),
            )
    }
}

impl Sidebar {
    /// Empties a search field that holds text, which Esc in the field does. An empty field leaves
    /// the key to what is outside it.
    fn clear_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.search.read(cx).value().is_empty() {
            return;
        }
        self.search
            .update(cx, |search, cx| search.clean(window, cx));
        cx.stop_propagation();
    }
}
