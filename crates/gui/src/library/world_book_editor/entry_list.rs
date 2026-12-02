//! The entry column: the Name field, the filter, the ordered list of entries and "+ New entry".

use gpui::{ElementId, Pixels, Role, SharedString, Window, div, prelude::*, px};
use gpui_component::button::Button;
use gpui_component::input::Input;
use gpui_component::{ActiveTheme as _, h_flex, v_flex};

use super::{
    ENTRY_FILTER_SELECTOR, NEW_ENTRY_SELECTOR, WORLD_BOOK_EDITOR_NAME_ERROR_SELECTOR,
    WORLD_BOOK_EDITOR_NAME_SELECTOR, WorldBookEditor, entry_row_selector,
};
use crate::keyboard::{
    CursorDirection, LIBRARY_LIST_CONTEXT, NextItem, PreviousItem, cursor_index,
};
use crate::library::world_book_draft::{entry_label, entry_name};
use crate::library::{DeleteItem, OpenCard};
use crate::ordered_list::{Filtering, OrderedList, OrderedRow};
use crate::theme;

const COLUMN_WIDTH: Pixels = px(320.);
/// Filter and "+ New entry" come after the form in the Tab order: Tab goes Name, entry list,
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
        if let Some(next) = cursor_index(position, shown.len(), direction).map(|at| shown[at]) {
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
                window.focus(&editor.entries[index].focus, cx);
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(entry_name(&entry.title, &entry.keys)),
            )
            .when(!entry.enabled, |row| row.child(marker("disabled", muted)))
            .when(entry.never_activates(), |row| {
                row.child(marker("Never activates", muted))
            })
            .child(marker(entry.order.to_string(), muted))
    }

    /// The Name field, the filter, the entries and the button that adds one.
    pub(super) fn entry_column(
        &self,
        _: &Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl IntoElement {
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
                    selected: self.selected == Some(index),
                    content: self.entry_row(index, cx),
                }
            })
            .collect();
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
                editor.delete_selected(window, cx);
            }))
            .on_action(cx.listener(|editor, _: &OpenCard, window, cx| {
                editor.select_focused_row(window, cx);
                editor
                    .form
                    .title
                    .update(cx, |title, cx| title.focus(window, cx));
            }))
            .child(OrderedList::render(
                &self.list,
                rows,
                filtering,
                &self.list_scroll,
                cx,
            ));
        v_flex()
            .w(COLUMN_WIDTH)
            .flex_shrink_0()
            .h_full()
            .gap_2()
            .child(
                v_flex()
                    .gap_1()
                    .child(div().text_sm().child("Name"))
                    .child(
                        div()
                            .debug_selector(|| WORLD_BOOK_EDITOR_NAME_SELECTOR.to_owned())
                            .child(Input::new(&self.name).aria_label("Name")),
                    )
                    .when_some(self.name_error.clone(), |field, error| {
                        field.child(
                            div()
                                .id(WORLD_BOOK_EDITOR_NAME_ERROR_SELECTOR)
                                .debug_selector(|| WORLD_BOOK_EDITOR_NAME_ERROR_SELECTOR.to_owned())
                                .role(Role::Alert)
                                .text_sm()
                                .text_color(cx.theme().danger)
                                .child(error),
                        )
                    }),
            )
            .child(
                after_form("world-book-entry-filter-group")
                    .debug_selector(|| ENTRY_FILTER_SELECTOR.to_owned())
                    .child(Input::new(&self.filter).aria_label("Filter entries")),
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
                    .child(list),
            )
            .child(
                after_form("world-book-new-entry-group")
                    .debug_selector(|| NEW_ENTRY_SELECTOR.to_owned())
                    .child(
                        Button::new(NEW_ENTRY_SELECTOR)
                            .label("+ New entry")
                            .on_click(
                                cx.listener(|editor, _, window, cx| editor.new_entry(window, cx)),
                            ),
                    ),
            )
    }
}

/// A container whose controls come after every other control of the editor in the Tab order.
fn after_form(id: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .tab_group()
        .tab_index(AFTER_FORM)
        .tab_stop(false)
}

/// Small text at the end of an entry's row: a marker, or the entry's Order.
fn marker(text: impl Into<SharedString>, color: gpui::Hsla) -> impl IntoElement {
    div()
        .flex_shrink_0()
        .text_xs()
        .text_color(color)
        .child(text.into())
}
