//! The top of the sidebar: the search field with the Library and New session buttons.

use gpui::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _, Pixels,
    StatefulInteractiveElement as _, Styled as _, div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::MoveDown;
use gpui_component::tooltip::Tooltip;
use gpui_component::{IconName, h_flex};
use gpui_kit_assets::IconName as ExtraIcon;

use crate::dialog_controls::{icon_button, search_field};

use super::{
    LIBRARY_BUTTON_SELECTOR, NEW_CHAT_SELECTOR, SEARCH_FIELD_SELECTOR, SEARCH_TOOLTIP, Sidebar,
    SidebarEvent,
};

const ACTION_GAP: Pixels = px(6.);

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
            .on_click(cx.listener(|_, _, _, cx| cx.emit(SidebarEvent::NewChat)));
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
                    .child(search_field(&self.search, "Search sessions", cx)),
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
