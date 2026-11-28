//! The top of the sidebar: the collapse button and the wordmark, then the search field with the
//! Library and New chat buttons.

use gpui::{
    Context, FocusHandle, InteractiveElement as _, IntoElement, ParentElement as _, Styled as _,
    div,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Input;
use gpui_component::{
    ActiveTheme as _, Icon, IconName, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use gpui_kit_assets::IconName as ExtraIcon;

use super::{
    COLLAPSE_SIDEBAR_SELECTOR, EXPAND_SIDEBAR_SELECTOR, LIBRARY_BUTTON_SELECTOR, NEW_CHAT_SELECTOR,
    SEARCH_FIELD_SELECTOR, Sidebar, SidebarEvent, WORDMARK_SELECTOR,
};

const WORDMARK: &str = "ADMC";

/// A button of the sidebar that is only an icon, named for those who cannot see it.
fn icon_button(id: &'static str, icon: impl Into<Icon>, name: &'static str) -> Button {
    Button::new(id)
        .icon(icon.into())
        .ghost()
        .small()
        .accessibility_label(name)
        .tooltip(name)
}

fn named(selector: &'static str, button: Button) -> impl IntoElement {
    div()
        .debug_selector(|| selector.to_owned())
        .flex_shrink_0()
        .child(button)
}

/// The button that brings a collapsed sidebar back. It stands where the sidebar was, and the
/// caller gives it what a click does.
pub(crate) fn expand_button(
    focus: &FocusHandle,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    named(
        EXPAND_SIDEBAR_SELECTOR,
        icon_button("expand-sidebar", IconName::PanelLeftOpen, "Expand sidebar")
            .track_focus(focus)
            .on_click(on_click),
    )
}

impl Sidebar {
    pub(super) fn header(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let collapse = icon_button(
            "collapse-sidebar",
            IconName::PanelLeftClose,
            "Collapse sidebar",
        )
        .track_focus(&self.collapse_button_focus)
        .on_click(cx.listener(|_, _, _, cx| cx.emit(SidebarEvent::Collapse)));
        let library = icon_button("open-library", ExtraIcon::LibraryBig, "Library")
            .on_click(cx.listener(|_, _, _, cx| cx.emit(SidebarEvent::OpenLibrary)));
        let new_chat = icon_button("new-chat", ExtraIcon::SquarePen, "New chat")
            .track_focus(&self.new_chat_focus)
            .on_click(cx.listener(|_, _, _, cx| cx.emit(SidebarEvent::NewChat)));

        v_flex()
            .flex_shrink_0()
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .child(named(COLLAPSE_SIDEBAR_SELECTOR, collapse))
                    .child(
                        div()
                            .debug_selector(|| WORDMARK_SELECTOR.to_owned())
                            .font_semibold()
                            .child(WORDMARK),
                    ),
            )
            .child(
                h_flex()
                    .gap_1()
                    .child(
                        div()
                            .debug_selector(|| SEARCH_FIELD_SELECTOR.to_owned())
                            .flex_1()
                            .min_w_0()
                            .child(
                                Input::new(&self.search)
                                    .small()
                                    .aria_label("Search chats")
                                    .prefix(
                                        Icon::new(IconName::Search)
                                            .small()
                                            .text_color(cx.theme().muted_foreground),
                                    ),
                            ),
                    )
                    .child(named(LIBRARY_BUTTON_SELECTOR, library))
                    .child(named(NEW_CHAT_SELECTOR, new_chat)),
            )
    }
}
