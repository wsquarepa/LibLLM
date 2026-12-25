//! The entry column: the Name field, the filter, New entry and the ordered list of entries.

use gpui::{Div, ElementId, SharedString, Window, div, prelude::*};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit_assets::IconName;

use super::{
    ENTRY_BACK_SELECTOR, ENTRY_FILTER_SELECTOR, ENTRY_NO_MATCHES_SELECTOR, Half,
    NEW_ENTRY_SELECTOR, WorldBookEditor, entry_remove_selector, entry_row_selector,
};
use crate::dialog_controls::{
    add_button, labelled_button, remove_button, scroll_to_drawn, search_field,
};
use crate::keyboard::{
    CursorDirection, LIBRARY_LIST_CONTEXT, NextItem, PreviousItem, cursor_index,
};
use crate::library::detail::marked;
use crate::library::grid::Layout;
use crate::library::world_book_draft::{entry_label, entry_name};
use crate::library::{DeleteItem, OpenCard, PADDING};
use crate::ordered_list::{Filtering, OrderedList, OrderedRow};
use crate::theme;

/// Filter and New entry come after the form in the Tab order: Tab goes Name, entry list,
/// form, and Ctrl/Cmd+F and Ctrl/Cmd+N reach these two.
const AFTER_FORM: isize = 1;

impl WorldBookEditor {
    /// Selects the entry whose row has the focus, so that the row the keyboard is on is always
    /// the entry the form shows and the list's keys act on.
    pub(super) fn select_focused_row(&mut self, window: &mut Window, cx: &mut gpui::Context<Self>) {
        if let Some(index) = self
            .entries
            .iter()
            .position(|entry| entry.focus.is_focused(window))
        {
            self.select(Some(index), window, cx);
        }
    }

    /// Moves the selection, and the focus with it, to the neighbouring entry the filter shows.
    fn step_selection(
        &mut self,
        direction: CursorDirection,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        let shown = self.shown(cx);
        let position = self
            .selected
            .and_then(|selected| shown.iter().position(|index| *index == selected));
        if let Some(at) = cursor_index(position, shown.len(), direction) {
            let next = shown[at];
            self.list_scroll.scroll_to_item(at);
            if Layout::of(window, cx) == Layout::Narrow
                && let Some(row) = self.list_scroll.bounds_for_item(at)
            {
                scroll_to_drawn(&self.head.page, row);
            }
            self.select(Some(next), window, cx);
            window.focus(&self.entries[next].focus, cx);
        }
    }

    fn entry_row(&self, index: usize, cx: &gpui::Context<Self>) -> impl IntoElement + use<> {
        let entry = &self.entries[index].data;
        let selected = self.selected == Some(index);
        let selector = entry_row_selector(index);
        let muted = cx.theme().muted_foreground;
        h_flex()
            .id(ElementId::from(("entry", index)))
            .debug_selector(move || selector)
            .flex_1()
            .min_w_0()
            .gap_2()
            .px_2()
            .py_1()
            .items_center()
            .rounded(cx.theme().radius)
            .cursor_pointer()
            .when(selected, |row| row.bg(cx.theme().accent))
            .hover(|row| row.bg(cx.theme().accent))
            .on_click(cx.listener(move |editor, _, window, cx| {
                editor.select(Some(index), window, cx);
                match Layout::of(window, cx) {
                    Layout::Wide => window.focus(&editor.entries[index].focus, cx),
                    // The focus takes the form's place on show with it.
                    Layout::Narrow => editor.focus_title(window, cx),
                }
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(entry_name(&entry.title, &entry.keys)),
            )
            .when(!entry.enabled, |row| row.child(marker("Disabled", muted)))
            .when(entry.never_activates(), |row| {
                row.child(marker("Never activates", muted))
            })
            .child(marker(format!("Order {}", entry.order), muted))
    }

    /// The button at the end of the row of the entry at `index` that removes it. A press leaves
    /// the focus, and with it the selection, where it was. It is not a tab stop: Tab passes the
    /// list by one stop, and Delete removes the focused row's entry.
    fn remove_entry_button(
        &self,
        index: usize,
        cx: &gpui::Context<Self>,
    ) -> impl IntoElement + use<> {
        let entry = &self.entries[index].data;
        let name = entry_name(&entry.title, &entry.keys);
        let selector = entry_remove_selector(index);
        div()
            .debug_selector(move || selector)
            .flex_shrink_0()
            .capture_any_mouse_down(|_, window, _| window.prevent_default())
            .child(
                remove_button(("remove-entry", index), format!("Remove entry {name}"))
                    .tooltip("Remove entry")
                    .tab_stop(false)
                    .on_click(cx.listener(move |editor, _, window, cx| {
                        cx.stop_propagation();
                        editor.delete_entry(index, window, cx);
                    })),
            )
    }

    /// The Name field, the filter beside the button that adds an entry, and the entries, which
    /// scroll under those where the column has a height of its own.
    pub(super) fn entry_column(&self, cx: &mut gpui::Context<Self>) -> Div {
        let shown = self.shown(cx);
        let filtering = if shown.len() == self.entries.len() {
            Filtering::ShowsAll
        } else {
            Filtering::HidesRows
        };
        let stop = self
            .selected
            .filter(|selected| shown.contains(selected))
            .or_else(|| shown.first().copied());
        let total = self.entries.len();
        let rows: Vec<_> = shown
            .iter()
            .map(|&index| {
                let entry = &self.entries[index];
                OrderedRow {
                    focus: entry.focus.clone().tab_stop(stop == Some(index)),
                    label: entry_label(&entry.data, index, total).into(),
                    name: entry_name(&entry.data.title, &entry.data.keys).into(),
                    selected: self.selected == Some(index),
                    content: h_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_2()
                        .child(self.entry_row(index, cx))
                        .child(self.remove_entry_button(index, cx)),
                }
            })
            .collect();
        let no_matches = (shown.is_empty() && total > 0).then(|| {
            div()
                .debug_selector(|| ENTRY_NO_MATCHES_SELECTOR.to_owned())
                .px_2()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child("No matches")
        });
        let list = v_flex()
            .id("world-book-entry-list")
            .flex_1()
            .min_h_0()
            .key_context(LIBRARY_LIST_CONTEXT)
            .track_focus(&self.list_focus)
            .on_action(cx.listener(|editor, _: &PreviousItem, window, cx| {
                editor.select_focused_row(window, cx);
                editor.step_selection(CursorDirection::Previous, window, cx);
            }))
            .on_action(cx.listener(|editor, _: &NextItem, window, cx| {
                editor.select_focused_row(window, cx);
                editor.step_selection(CursorDirection::Next, window, cx);
            }))
            .on_action(cx.listener(|editor, _: &DeleteItem, window, cx| {
                editor.select_focused_row(window, cx);
                if let Some(index) = editor.selected {
                    editor.delete_entry(index, window, cx);
                }
            }))
            .on_action(cx.listener(|editor, _: &OpenCard, window, cx| {
                editor.select_focused_row(window, cx);
                editor.focus_title(window, cx);
            }))
            .child(OrderedList::render(
                &self.list,
                rows,
                filtering,
                &self.list_scroll,
                cx,
            ));
        v_flex()
            .p(PADDING)
            .gap_2()
            .child(self.head.name_field())
            .child(
                h_flex()
                    .id("world-book-entry-tools")
                    .gap_2()
                    .tab_group()
                    .tab_index(AFTER_FORM)
                    .tab_stop(false)
                    .child(
                        marked(
                            ENTRY_FILTER_SELECTOR,
                            search_field(&self.filter, "Filter entries", cx),
                        )
                        .flex_1()
                        .min_w_0(),
                    )
                    .child(add_button(NEW_ENTRY_SELECTOR, "New entry").on_click(
                        cx.listener(|editor, _, window, cx| editor.new_entry(window, cx)),
                    )),
            )
            // Every row is built on each draw: a book of a few hundred entries is the ceiling the
            // ordered list supports until it can virtualize its rows.
            .child(
                v_flex()
                    .id("world-book-entry-scroll")
                    .flex_1()
                    .min_h_0()
                    .rounded(cx.theme().radius)
                    .map(|scroll| theme::focus_ring(scroll, false, cx))
                    .children(no_matches)
                    .child(list),
            )
    }

    /// The button that leaves the form for the list where only one of them is on show.
    pub(super) fn to_list_button(&self, cx: &gpui::Context<Self>) -> Button {
        labelled_button(
            ENTRY_BACK_SELECTOR,
            Some(IconName::ArrowLeft),
            "Entries",
            None,
        )
        .ghost()
        .on_click(cx.listener(|editor, _, window, cx| editor.show_list(window, cx)))
    }

    /// Puts the focus in the form of the selected entry.
    pub(super) fn focus_title(&mut self, window: &mut Window, cx: &mut gpui::Context<Self>) {
        self.form
            .title
            .update(cx, |title, cx| title.focus(window, cx));
        self.half = Half::Form;
        cx.notify();
    }
}

/// Small text at the end of an entry's row: what is unusual about it, or its Order.
fn marker(text: impl Into<SharedString>, color: gpui::Hsla) -> impl IntoElement {
    div()
        .flex_shrink_0()
        .text_xs()
        .text_color(color)
        .child(text.into())
}
