//! The World books row list: a virtualized list in name order with a filter, a keyboard cursor,
//! inline rename and a context menu per row.

use std::rc::Rc;

use adamantine_app::worldbooks::WorldBookSummary;
use gpui::{
    App, ClickEvent, Context, MouseButton, MouseDownEvent, Pixels, Point, Role, SharedString,
    Window, div, prelude::*, size,
};
use gpui_component::input::{Escape, Input};
use gpui_component::menu::PopupMenuItem;
use gpui_component::{ActiveTheme as _, v_flex, v_virtual_list};
use uuid::Uuid;

use super::row_list::{ListedRow, RowList};
use super::{
    DeleteItem, DuplicateItem, EMPTY_SELECTOR, Kind, Layout, Library, LibraryEvent, OpenCard,
    RenameItem, ShowItemMenu, WorldBookRequest,
};
use crate::keyboard::{
    CursorDirection, LIBRARY_LIST_CONTEXT, NextItem, PreviousItem, cursor_index,
};
use crate::theme;

pub const WORLD_BOOK_RENAME_ERROR_SELECTOR: &str = "library-world-book-rename-error";

/// Names a World book's row so headless tests can find it.
pub fn world_book_row_selector(id: Uuid) -> String {
    format!("library-world-book-{id}")
}

pub(super) type WorldBookList = RowList<WorldBookSummary>;

impl ListedRow for WorldBookSummary {
    fn id(&self) -> Uuid {
        self.id
    }

    fn name(&self) -> &str {
        &self.name
    }
}

pub(super) fn entry_count(entries: usize) -> String {
    match entries {
        1 => "1 entry".to_owned(),
        count => format!("{count} entries"),
    }
}

fn row_label(book: &WorldBookSummary) -> String {
    format!("{}, {}", book.name, entry_count(book.entries))
}

impl Library {
    /// The accessible labels of the World book rows, in order: each book's name and entry count.
    pub fn world_book_labels(&self) -> Vec<String> {
        self.world_books.shown().map(row_label).collect()
    }

    pub fn selected_world_book(&self) -> Option<Uuid> {
        self.world_books.selected().map(|book| book.id)
    }

    /// Why the name typed into the World book row being renamed was refused.
    pub fn world_book_rename_error(&self) -> Option<&str> {
        self.world_books.renaming.as_ref()?.error.as_deref()
    }

    /// The id of the World book whose context menu is open.
    pub fn world_book_menu(&self, cx: &App) -> Option<Uuid> {
        self.world_books.open_menu(cx)
    }

    pub(super) fn browsing_world_books(&self) -> bool {
        self.editor.is_none() && self.kind == Kind::WorldBook
    }

    /// Shows the stored World books, or why they could not be read, and keeps the selection.
    pub(crate) fn show_world_books(
        &mut self,
        listed: anyhow::Result<Vec<WorldBookSummary>>,
        cx: &mut Context<Self>,
    ) {
        self.world_books.show(listed);
        cx.notify();
    }

    /// Puts the cursor on the World book, or on the first row when the filter hides it.
    pub(crate) fn select_world_book(&mut self, id: Uuid, cx: &mut Context<Self>) {
        let position = self.world_books.position_of(id);
        self.world_books
            .select(position.or_else(|| self.world_books.first()));
        cx.notify();
    }

    fn move_world_book_cursor(&mut self, direction: CursorDirection, cx: &mut Context<Self>) {
        if self.world_books.renaming.is_some() {
            cx.propagate();
            return;
        }
        let count = self.world_books.filtered.len();
        if let Some(position) = cursor_index(self.world_books.cursor, count, direction) {
            self.world_books.select(Some(position));
            cx.notify();
        }
    }

    /// Enter on the list, or a click in the narrow layout: the details, where they are not
    /// already on screen.
    fn open_world_book_row(&mut self, layout: Layout, window: &mut Window, cx: &mut Context<Self>) {
        if self.world_books.renaming.is_some() || self.world_books.selected().is_none() {
            return;
        }
        if layout == Layout::Narrow {
            self.detail_view = true;
            window.focus(&self.back_focus, cx);
            cx.notify();
        }
    }

    fn click_world_book(
        &mut self,
        id: Uuid,
        layout: Layout,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .world_books
            .renaming
            .as_ref()
            .is_some_and(|renaming| renaming.id == id)
        {
            return;
        }
        self.world_books.renaming = None;
        self.select_world_book(id, cx);
        window.focus(&self.world_books.focus, cx);
        self.open_world_book_row(layout, window, cx);
    }

    fn begin_world_book_rename(&mut self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .world_books
            .begin_rename(id, Self::commit_world_book_rename, window, cx)
        {
            self.detail_view = false;
            cx.notify();
        }
    }

    fn commit_world_book_rename(&mut self, cx: &mut Context<Self>) {
        if let Some((id, name)) = self.world_books.typed_name(cx) {
            cx.emit(LibraryEvent::WorldBook(WorldBookRequest::Rename {
                id,
                name,
            }));
        }
    }

    /// Ends a World book rename the application accepted, or one the user cancelled.
    pub(crate) fn finish_world_book_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.world_books.end_rename(window, cx) {
            cx.notify();
        }
    }

    pub(crate) fn fail_world_book_rename(&mut self, message: String, cx: &mut Context<Self>) {
        if self.world_books.fail_rename(message) {
            cx.notify();
        }
    }

    pub(super) fn duplicate_world_book(&mut self, id: Uuid, cx: &mut Context<Self>) {
        cx.emit(LibraryEvent::WorldBook(WorldBookRequest::Duplicate(id)));
    }

    pub(super) fn delete_world_book(&mut self, id: Uuid, cx: &mut Context<Self>) {
        cx.emit(LibraryEvent::WorldBook(WorldBookRequest::Delete(id)));
    }

    fn show_world_book_menu(
        &mut self,
        id: Uuid,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.world_books.settle(cx);
        self.select_world_book(id, cx);
        window.focus(&self.world_books.focus, cx);
        let library = cx.weak_entity();
        let item =
            move |label: &'static str,
                  run: fn(&mut Library, Uuid, &mut Window, &mut Context<Library>)| {
                let library = library.clone();
                PopupMenuItem::new(label).on_click(move |_, window, cx| {
                    library
                        .update(cx, |library, cx| run(library, id, window, cx))
                        .ok();
                })
            };
        let items = vec![
            item("Rename", Library::begin_world_book_rename),
            item("Duplicate", |library, id, _, cx| {
                library.duplicate_world_book(id, cx);
            }),
            item("Delete", |library, id, _, cx| {
                library.delete_world_book(id, cx);
            }),
        ];
        self.world_books.menu_row = Some(id);
        self.world_books
            .row_menu
            .update(cx, |menu, cx| menu.open(position, items, window, cx));
        cx.notify();
    }

    pub(super) fn world_book_list(
        &self,
        width: Pixels,
        layout: Layout,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let count = self.world_books.filtered.len();
        let list = v_flex()
            .id("library-world-book-list")
            .key_context(LIBRARY_LIST_CONTEXT)
            .track_focus(&self.world_books.focus.clone().tab_stop(count > 0))
            .role(Role::ListBox)
            .aria_label(self.kind.label())
            .w_full()
            .flex_1()
            .min_h_0()
            .map(|list| theme::focus_ring(list, false, cx))
            .focus(|style| theme::focus_ring(style, true, cx))
            .on_action(cx.listener(|library, _: &PreviousItem, _, cx| {
                library.move_world_book_cursor(CursorDirection::Previous, cx);
            }))
            .on_action(cx.listener(|library, _: &NextItem, _, cx| {
                library.move_world_book_cursor(CursorDirection::Next, cx);
            }))
            .on_action(cx.listener(move |library, _: &OpenCard, window, cx| {
                library.open_world_book_row(layout, window, cx);
            }))
            .on_action(cx.listener(|library, _: &RenameItem, window, cx| {
                if let Some(id) = library.selected_world_book() {
                    library.begin_world_book_rename(id, window, cx);
                }
            }))
            .on_action(cx.listener(|library, _: &DeleteItem, _, cx| {
                if let Some(id) = library.selected_world_book() {
                    library.delete_world_book(id, cx);
                }
            }))
            .on_action(cx.listener(|library, _: &ShowItemMenu, window, cx| {
                if let Some(position) = library.world_books.cursor
                    && let Some(id) = library.selected_world_book()
                {
                    let at = library.world_books.menu_position(position);
                    library.show_world_book_menu(id, at, window, cx);
                }
            }));

        if let Some(status) = self.world_books.status("world books") {
            return list.child(
                div()
                    .debug_selector(|| EMPTY_SELECTOR.to_owned())
                    .text_color(cx.theme().muted_foreground)
                    .child(status),
            );
        }

        let sizes = (0..count)
            .map(|position| size(width, self.world_books.row_height(position)))
            .collect();
        list.child(
            v_virtual_list(
                cx.entity(),
                "library-world-book-rows",
                Rc::new(sizes),
                move |library, visible, _, cx| {
                    visible
                        .filter_map(|position| library.world_book_row(position, layout, cx))
                        .collect()
                },
            )
            .track_scroll(&self.world_books.scroll),
        )
    }

    fn world_book_row(
        &self,
        position: usize,
        layout: Layout,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let book = self.world_books.at(position)?;
        let id = book.id;
        let selected = self.world_books.cursor == Some(position);
        let renaming = self
            .world_books
            .renaming
            .as_ref()
            .filter(|renaming| renaming.id == id);
        let selector = world_book_row_selector(id);
        let name = match renaming {
            Some(renaming) => div()
                .capture_action(cx.listener(|library, _: &Escape, window, cx| {
                    library.finish_world_book_rename(window, cx);
                    cx.stop_propagation();
                }))
                .child(Input::new(&renaming.input).aria_label("New name"))
                .into_any_element(),
            None => div().truncate().child(book.name.clone()).into_any_element(),
        };
        let error = renaming.and_then(|renaming| renaming.error.clone());
        Some(
            v_flex()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector)
                .role(Role::ListBoxOption)
                .aria_label(row_label(book))
                .aria_selected(selected)
                .w_full()
                .h(self.world_books.row_height(position))
                .px_2()
                .justify_center()
                .rounded(cx.theme().radius)
                .cursor_pointer()
                .map(|row| theme::focus_ring(row, selected, cx))
                .when(selected, |row| row.bg(cx.theme().accent))
                .hover(|row| row.bg(cx.theme().accent))
                .child(name)
                .when(renaming.is_none(), |row| {
                    row.child(
                        div()
                            .truncate()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(entry_count(book.entries)),
                    )
                })
                .when_some(error, |row, error| {
                    row.child(
                        div()
                            .id("library-world-book-rename-error")
                            .debug_selector(|| WORLD_BOOK_RENAME_ERROR_SELECTOR.to_owned())
                            .role(Role::Alert)
                            .text_xs()
                            .text_color(cx.theme().danger)
                            .child(error),
                    )
                })
                .on_click(cx.listener(move |library, _: &ClickEvent, window, cx| {
                    library.click_world_book(id, layout, window, cx);
                }))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |library, event: &MouseDownEvent, window, cx| {
                        // The list would otherwise take the focus back from the menu, as it
                        // does on any press inside it.
                        window.prevent_default();
                        cx.stop_propagation();
                        library.show_world_book_menu(id, event.position, window, cx);
                    }),
                ),
        )
    }

    /// Runs the list's own keys that work from anywhere in the Library, such as its filter.
    pub(super) fn on_world_book_keys<E: InteractiveElement>(
        &self,
        element: E,
        cx: &Context<Self>,
    ) -> E {
        element.on_action(cx.listener(|library, _: &DuplicateItem, _, cx| {
            match library
                .selected_world_book()
                .filter(|_| library.browsing_world_books())
            {
                Some(id) => library.duplicate_world_book(id, cx),
                None => cx.propagate(),
            }
        }))
    }
}
