//! Settings' navigation column: the search field over the rail of sections.

use gpui::{Context, Pixels, Role, Styled, Window, div, prelude::*, px};
use gpui_component::input::Input;
use gpui_component::{ActiveTheme as _, Icon, IconName, Sizable as _, v_flex};

use super::rows::CONTROL_HEIGHT;
use super::{
    NAV_SELECTOR, RAIL_SELECTOR, SEARCH_SELECTOR, Section, SettingsModal, section_selector,
};
use crate::dialog_controls::inner_corner;
use crate::keyboard::{
    CursorDirection, NextItem, PreviousItem, SETTINGS_RAIL_CONTEXT, cursor_index,
};
use crate::theme::{self, type_scale::BASE_LINE_HEIGHT};

pub(super) const NAV_WIDTH: Pixels = px(210.);
const NAV_BORDER: Pixels = px(1.);
const NAV_PADDING: Pixels = px(12.);
const NAV_GAP: Pixels = px(2.);
/// With the gap on each side of it, this sets the first section 12 px below the search field.
const SEARCH_SPACER: Pixels = px(8.);
const SEARCH_ICON_SIZE: Pixels = px(14.);
const NAV_ITEM_PADDING_X: Pixels = px(10.);
const NAV_ITEM_PADDING_Y: Pixels = px(7.);

impl SettingsModal {
    fn move_section(
        &mut self,
        direction: CursorDirection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current = Section::ALL.iter().position(|s| *s == self.section);
        if let Some(index) = cursor_index(current, Section::ALL.len(), direction) {
            self.select_section(Section::ALL[index], window, cx);
        }
    }

    fn rail(&self, cx: &Context<Self>) -> impl IntoElement {
        let shown = self.shown_section(cx);
        v_flex()
            .id(RAIL_SELECTOR)
            .debug_selector(|| RAIL_SELECTOR.to_owned())
            .key_context(SETTINGS_RAIL_CONTEXT)
            .track_focus(&self.rail_focus)
            .role(Role::ListBox)
            .aria_label("Settings sections")
            .gap(NAV_GAP)
            // Pulled out by the outline's width, so the entries line up with the search field.
            .m(-theme::FOCUS_RING_WIDTH)
            .map(|rail| theme::focus_ring(rail, false, cx))
            .focus_visible(|style| theme::focus_ring(style, true, cx))
            .on_action(cx.listener(|view, _: &PreviousItem, window, cx| {
                view.move_section(CursorDirection::Previous, window, cx);
            }))
            .on_action(cx.listener(|view, _: &NextItem, window, cx| {
                view.move_section(CursorDirection::Next, window, cx);
            }))
            .children(Section::ALL.map(|section| {
                div()
                    .id(section.key())
                    .debug_selector(move || section_selector(section).to_owned())
                    .role(Role::ListBoxOption)
                    .aria_label(section.label())
                    .aria_selected(Some(section) == shown)
                    .px(NAV_ITEM_PADDING_X)
                    .py(NAV_ITEM_PADDING_Y)
                    .text_base()
                    .line_height(BASE_LINE_HEIGHT)
                    .rounded(cx.theme().radius)
                    .cursor_pointer()
                    .map(|entry| {
                        let fill = cx.theme().sidebar_accent;
                        if Some(section) == shown {
                            entry.bg(fill)
                        } else {
                            entry.hover(move |entry| entry.bg(fill.opacity(0.5)))
                        }
                    })
                    .child(section.label())
                    .on_click(cx.listener(move |view, _, window, cx| {
                        view.select_section(section, window, cx);
                        window.focus(&view.rail_focus, cx);
                    }))
            }))
    }

    /// The grey column on the left: the search field over the rail.
    pub(super) fn navigation(
        &self,
        window: &Window,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let search_focused = self.search_focus(cx).is_focused(window);
        let search = Input::new(&self.search)
            // The halo is replaced by the ring colour on the field's own border.
            .focus_bordered(false)
            .when(search_focused, |search| {
                search.border_color(cx.theme().ring)
            })
            .py_0()
            .text_base()
            .aria_label("Search settings")
            .cleanable(true)
            .prefix(
                Icon::new(IconName::Search)
                    .with_size(SEARCH_ICON_SIZE)
                    .text_color(cx.theme().muted_foreground),
            );
        let corner = inner_corner(cx);
        v_flex()
            .debug_selector(|| NAV_SELECTOR.to_owned())
            .w(NAV_WIDTH)
            .h_full()
            .flex_shrink_0()
            .p(NAV_PADDING)
            .gap(NAV_GAP)
            .bg(cx.theme().sidebar)
            .border_r(NAV_BORDER)
            .border_color(cx.theme().border)
            .rounded_tl(corner)
            .rounded_bl(corner)
            .child(
                div()
                    .debug_selector(|| SEARCH_SELECTOR.to_owned())
                    .flex_shrink_0()
                    .child(Styled::h(search, CONTROL_HEIGHT)),
            )
            .child(div().h(SEARCH_SPACER).flex_shrink_0())
            .child(self.rail(cx))
    }
}
