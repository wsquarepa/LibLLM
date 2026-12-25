//! The list of rows on show, drawn as a virtualized list box with the Library's row keys. Regex
//! rules are drawn by [`regex_list`](super::regex_list) within the same list.

use std::ops::Add;
use std::rc::Rc;

use gpui::{
    AnyElement, App, ClickEvent, Context, Div, Hsla, MouseButton, MouseDownEvent, Pixels, Point,
    Role, SharedString, Stateful, Window, div, prelude::*, px, size,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::input::{Escape, Input};
use gpui_component::{ActiveTheme as _, h_flex, v_flex, v_virtual_list};

use super::actions::Act;
use super::grid::Layout;
use super::items::{Item, RowId};
use super::request::LibraryRequest;
use super::{EMPTY_SELECTOR, Kind, Library, OpenCard, ShowItemMenu};
use crate::dialog_controls::labelled_button;
use crate::feedback_line::{Tone, feedback_line, kept_line};
use crate::keyboard::{CursorDirection, LIBRARY_LIST_CONTEXT, NextItem, PreviousItem};
use crate::theme;

/// Why the name typed into the row being renamed was refused.
pub const RENAME_ERROR_SELECTOR: &str = "library-rename-error";
/// Why the last change to the kind on show was not stored, under its rows.
pub const LIST_NOTE_SELECTOR: &str = "library-note";
pub const GLOBAL_PRESET_RESTORE_DELETED_SELECTOR: &str = "library-global-preset-restore-deleted";

impl Library {
    fn move_row_cursor(
        &mut self,
        direction: CursorDirection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.browser.is_renaming() {
            cx.propagate();
        } else if self.browser.step(direction, cx) {
            window.focus(self.browser.row_focus(), cx);
            cx.notify();
        }
    }

    /// Enter on the list, or the click that does as much: the details where they are not on screen
    /// already, else the editor.
    fn open_row(&mut self, layout: Layout, window: &mut Window, cx: &mut Context<Self>) {
        if self.browser.is_renaming() || self.browser.selected().is_none() {
            return;
        }
        match layout {
            Layout::Narrow => {
                self.detail_view = true;
                window.focus(&self.back_focus, cx);
                cx.notify();
            }
            Layout::Wide => self.edit_selected(window, cx),
        }
    }

    /// Opens the editor of what is selected, for what can be edited.
    pub(super) fn edit_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(edit) = self.action(Act::Edit)
            && edit.refused.is_none()
        {
            self.perform(&edit, window, cx);
        }
    }

    pub(super) fn click_row(
        &mut self,
        id: &RowId,
        click_count: usize,
        layout: Layout,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.browser.renaming(id).is_some() || !self.browser.select_clicked(id, cx) {
            return;
        }
        self.browser.drop_rename();
        window.focus(self.browser.row_focus(), cx);
        if layout == Layout::Narrow || click_count == 2 {
            self.open_row(layout, window, cx);
        }
        cx.notify();
    }

    /// Opens the menu of the row `id`, at `at` in window coordinates, with the cursor moved onto
    /// it, unless it is no longer listed.
    pub(super) fn show_row_menu(
        &mut self,
        id: RowId,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.browser.select_clicked(&id, cx) {
            return;
        }
        self.browser.settle(cx);
        window.focus(self.browser.row_focus(), cx);
        let items = self.menu_items(cx);
        self.browser.open_menu(Some(id), at, items, window, cx);
        cx.notify();
    }

    /// Restore deleted built-ins, while the list of an instruct, context or reasoning preset kind
    /// lacks one of the kind's built-ins.
    fn restore_deleted_button(&self, cx: &Context<Self>) -> Option<Div> {
        self.restorable_kind().map(|kind| {
            let button = labelled_button(
                GLOBAL_PRESET_RESTORE_DELETED_SELECTOR,
                None,
                "Restore deleted built-ins",
                None,
            )
            .ghost()
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.emit(LibraryRequest::RestoreDeleted(kind).into());
            }));
            h_flex().flex_shrink_0().child(button)
        })
    }

    /// The list on show, in a column `width` wide. Restore deleted built-ins follows its last row,
    /// outside it so that its keys are its own.
    pub(super) fn row_list(&self, width: Pixels, layout: Layout, cx: &Context<Self>) -> AnyElement {
        let rules = self.browser.kind == Kind::RegexRule;
        let count = self.browser.shown().len();
        // The rows of the rules, not their list, are its tab stops.
        let tab_stop = count > 0 && !rules;
        let restore = self.restore_deleted_button(cx);
        let list = v_flex()
            .id(SharedString::from(format!(
                "library-{}-list",
                self.browser.kind.key()
            )))
            .key_context(LIBRARY_LIST_CONTEXT)
            .track_focus(&self.browser.focus.clone().tab_stop(tab_stop))
            .role(Role::ListBox)
            .aria_label(self.browser.kind.label())
            .w_full()
            // As tall as its rows with something to follow them, else all the room.
            .map(|list| match restore {
                Some(_) => list.flex_initial(),
                None => list.flex_1(),
            })
            .min_h_0()
            .map(|list| theme::focus_ring(list, false, cx))
            // The selected row says where the focus is, so the list does only without one.
            .when(self.browser.selected().is_none(), |list| {
                list.focus_visible(|style| theme::focus_ring(style, true, cx))
            })
            .on_action(cx.listener(|library, _: &PreviousItem, window, cx| {
                library.move_row_cursor(CursorDirection::Previous, window, cx);
            }))
            .on_action(cx.listener(|library, _: &NextItem, window, cx| {
                library.move_row_cursor(CursorDirection::Next, window, cx);
            }))
            .on_action(cx.listener(move |library, _: &OpenCard, window, cx| {
                library.open_row(layout, window, cx);
            }))
            .on_action(cx.listener(|library, _: &ShowItemMenu, window, cx| {
                let selected = library.browser.selected().map(Item::id);
                if let Some((id, at)) = selected.zip(library.browser.menu_origin()) {
                    library.show_row_menu(id, at, window, cx);
                }
            }));
        let status = self.browser.status().map(|status| {
            div()
                .debug_selector(|| EMPTY_SELECTOR.to_owned())
                .text_color(cx.theme().muted_foreground)
                .child(status)
                .into_any_element()
        });
        if rules {
            let rows = status.unwrap_or_else(|| self.regex_rows(layout, cx));
            return self.regex_list(list, rows, cx);
        }
        // The World book's note stands at its switch, in the details.
        let note = self
            .note()
            .filter(|_| self.browser.kind != Kind::WorldBook)
            .cloned()
            .map(|note| feedback_line(LIST_NOTE_SELECTOR, "Library", note, Tone::Quiet));
        let followed = |list: Stateful<Div>, restore: Option<Div>| {
            v_flex()
                .w_full()
                .flex_1()
                .min_h_0()
                .child(list)
                .children(restore)
                .child(kept_line(note))
                .into_any_element()
        };
        if let Some(status) = status {
            return followed(list.child(status), restore);
        }
        let sizes: Vec<_> = self
            .browser
            .shown()
            .map(|item| size(width, item.height()))
            .collect();
        let rows_height = sizes.iter().map(|size| size.height).fold(px(0.), Add::add);
        let rows = v_virtual_list(
            cx.entity(),
            SharedString::from(format!("library-{}-rows", self.browser.kind.key())),
            Rc::new(sizes),
            move |library, visible, window, cx| {
                visible
                    .filter_map(|position| library.row(position, layout, window, cx))
                    .collect()
            },
        )
        .track_scroll(&self.browser.scroll);
        let rows = match restore {
            Some(_) => div()
                .h(rows_height)
                .min_h_0()
                .child(rows)
                .into_any_element(),
            None => rows.into_any_element(),
        };
        followed(list.child(rows), restore)
    }

    /// The list box option of the object at `position`.
    fn row(
        &self,
        position: usize,
        layout: Layout,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<Stateful<Div>> {
        let item = self.browser.at(position)?;
        let selector = item.selector(self.browser.kind);
        let selected = self.browser.cursor() == Some(position);
        let ringed =
            selected && self.browser.focus.is_focused(window) && window.last_input_was_keyboard();
        let fill = cx.theme().accent;
        let (clicked, pressed) = (item.id(), item.id());
        let frame = v_flex()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector)
            .role(Role::ListBoxOption)
            .aria_label(self.row_label(item, cx))
            .aria_selected(selected)
            .w_full()
            .h(item.height())
            .px_2()
            .justify_center()
            .rounded(cx.theme().radius)
            .cursor_pointer()
            .map(|row| theme::focus_ring(row, ringed, cx))
            .map(|row| selection_fill(row, selected, fill))
            .on_click(cx.listener(move |library, event: &ClickEvent, window, cx| {
                library.click_row(&clicked, event.click_count(), layout, window, cx);
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |library, event: &MouseDownEvent, window, cx| {
                    // A press inside the list would otherwise take focus back from its menu.
                    window.prevent_default();
                    cx.stop_propagation();
                    library.show_row_menu(pressed.clone(), event.position, window, cx);
                }),
            );
        Some(match item {
            Item::Theme(theme) => theme.draw(frame, cx),
            item => self.fill_row(frame, item, cx),
        })
    }

    /// `frame` with the name of `item` over its summary, or, while it is renamed, with the input
    /// that takes its new name over why that was refused.
    fn fill_row(&self, frame: Stateful<Div>, item: &Item, cx: &Context<Self>) -> Stateful<Div> {
        if let Some(renaming) = self.browser.renaming(&item.id()) {
            let input = div()
                .capture_action(cx.listener(|library, _: &Escape, window, cx| {
                    library.end_rename(window, cx);
                    cx.stop_propagation();
                }))
                .child(Input::new(&renaming.input).aria_label("New name"));
            let error = renaming
                .error
                .clone()
                .map(|error| feedback_line(RENAME_ERROR_SELECTOR, "Rename", error, Tone::Failed));
            // The line is kept while renaming, so a refusal does not move the input.
            return frame.child(input).child(kept_line(error));
        }
        let name = div()
            .flex_1()
            .min_w_0()
            .truncate()
            .child(item.name().to_owned());
        frame
            .child(
                h_flex()
                    .gap_2()
                    .child(name)
                    .children(item.is_invalid_macro().then(|| invalid_mark(cx))),
            )
            .children(self.row_summary(item, cx).map(|summary| {
                div()
                    .truncate()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(summary)
            }))
    }
}

/// `entry` of a list filled with `fill` when it is the selected one, and with half of it under the
/// pointer otherwise, so that the two stay apart.
pub(super) fn selection_fill<E: InteractiveElement + Styled>(
    entry: E,
    selected: bool,
    fill: Hsla,
) -> E {
    if selected {
        entry.bg(fill)
    } else {
        entry.hover(move |entry| entry.bg(fill.opacity(0.5)))
    }
}

/// What marks the row of an object that cannot work as written.
pub(super) fn invalid_mark(cx: &App) -> Div {
    div()
        .flex_shrink_0()
        .text_xs()
        .text_color(cx.theme().danger)
        .child("Invalid")
}
