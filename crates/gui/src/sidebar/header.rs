//! The top of the sidebar: the collapse button and the wordmark, then the search field with the
//! Library and New session buttons.

use gpui::{
    Context, FocusHandle, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Styled,
    div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Input;
use gpui_component::{
    ActiveTheme as _, Icon, IconName, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use gpui_kit_assets::IconName as ExtraIcon;

use super::{
    COLLAPSE_SIDEBAR_SELECTOR, CONTROL_SIZE, EXPAND_SIDEBAR_SELECTOR, LIBRARY_BUTTON_SELECTOR,
    NEW_CHAT_SELECTOR, SEARCH_FIELD_SELECTOR, SECTION_GAP, Sidebar, SidebarEvent,
    WORDMARK_SELECTOR, icon_button,
};

const WORDMARK: &str = "ADMC";
const WORDMARK_SIZE: Pixels = px(15.);
const ACTION_GAP: Pixels = px(6.);
const SEARCH_ICON_SIZE: Pixels = px(14.);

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
            .ghost()
            .track_focus(focus)
            .on_click(on_click),
    )
}

impl Sidebar {
    pub(super) fn header(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let collapse = icon_button("collapse-sidebar", IconName::PanelLeft, "Collapse sidebar")
            .ghost()
            .track_focus(&self.collapse_button_focus)
            .on_click(cx.listener(|_, _, _, cx| cx.emit(SidebarEvent::Collapse)));
        let library = icon_button("open-library", ExtraIcon::LibraryBig, "Library")
            .secondary()
            .border_1()
            .on_click(cx.listener(|_, _, _, cx| cx.emit(SidebarEvent::OpenLibrary)));
        let new_chat = icon_button("new-chat", IconName::Plus, "New session")
            .primary()
            .track_focus(&self.new_chat_focus)
            .on_click(cx.listener(|_, _, _, cx| cx.emit(SidebarEvent::NewChat)));
        // `Input::h` sizes only a multi-line editor's text area; the field's own box takes
        // `Styled::h`.
        let search = Styled::h(
            Input::new(&self.search)
                .py_0()
                .text_base()
                .aria_label("Search sessions")
                .prefix(
                    Icon::new(IconName::Search)
                        .with_size(SEARCH_ICON_SIZE)
                        .text_color(cx.theme().muted_foreground),
                ),
            CONTROL_SIZE,
        );

        v_flex()
            .flex_shrink_0()
            .gap(SECTION_GAP)
            .child(
                h_flex()
                    .gap(SECTION_GAP)
                    .child(named(COLLAPSE_SIDEBAR_SELECTOR, collapse))
                    .child(
                        div()
                            .debug_selector(|| WORDMARK_SELECTOR.to_owned())
                            .text_size(WORDMARK_SIZE)
                            .font_semibold()
                            .child(WORDMARK),
                    ),
            )
            .child(
                h_flex()
                    .gap(ACTION_GAP)
                    .child(
                        div()
                            .debug_selector(|| SEARCH_FIELD_SELECTOR.to_owned())
                            .flex_1()
                            .min_w_0()
                            .child(search),
                    )
                    .child(named(LIBRARY_BUTTON_SELECTOR, library))
                    .child(named(NEW_CHAT_SELECTOR, new_chat)),
            )
    }
}
