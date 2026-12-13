//! The World books row list: a virtualized list in name order with a filter, a keyboard cursor,
//! inline rename and a context menu per row.

use adamantine_app::worldbooks::WorldBookSummary;
use gpui::{App, ClickEvent, Context, Div, Pixels, Point, Stateful, Window, prelude::*};
use uuid::Uuid;

use super::row_list::RENAMABLE_ROW_HEIGHT;
use super::row_list::{RenamableList, RenamableRow, Row, RowListView, menu_item, renamable_row};
use super::{Kind, Layout, Library, LibraryEvent, WorldBookRequest};
use crate::keyboard::CursorDirection;

pub const WORLD_BOOK_RENAME_ERROR_SELECTOR: &str = "library-world-book-rename-error";

/// What the list holds, as its status line names it.
const WORLD_BOOKS: &str = "World books";

/// Names a World book's row so headless tests can find it.
pub fn world_book_row_selector(id: Uuid) -> String {
    format!("library-world-book-{id}")
}

pub(super) type WorldBookList = RenamableList<WorldBookSummary>;

impl Row for WorldBookSummary {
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
        self.world_books.rows.shown().map(row_label).collect()
    }

    pub fn selected_world_book(&self) -> Option<Uuid> {
        self.world_books.rows.selected().map(|book| book.id)
    }

    /// Why the name typed into the World book row being renamed was refused.
    pub fn world_book_rename_error(&self) -> Option<&str> {
        self.world_books.rename_error()
    }

    /// The id of the World book whose context menu is open.
    pub fn world_book_menu(&self, cx: &App) -> Option<Uuid> {
        self.world_books.rows.menu_open_for(cx)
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
        self.world_books
            .rows
            .relist(listed.map_err(|error| format!("{error:#}")));
        cx.notify();
    }

    /// Puts the cursor on the World book, or on the first row when the filter hides it.
    pub(crate) fn select_world_book(&mut self, id: Uuid, cx: &mut Context<Self>) {
        self.world_books.select_id(id);
        cx.notify();
    }

    pub(super) fn filter_world_books(&mut self, query: String, cx: &mut Context<Self>) {
        self.world_books.filter(query, cx);
        cx.notify();
    }

    fn move_world_book_cursor(&mut self, direction: CursorDirection, cx: &mut Context<Self>) {
        if self.world_books.is_renaming() {
            cx.propagate();
            return;
        }
        if self.world_books.step(direction).is_some() {
            cx.notify();
        }
    }

    /// Enter on the list: the editor where the details are already on screen, and the details
    /// where they are not.
    fn open_world_book_row(&mut self, layout: Layout, window: &mut Window, cx: &mut Context<Self>) {
        if self.world_books.is_renaming() {
            return;
        }
        let Some(id) = self.selected_world_book() else {
            return;
        };
        match layout {
            Layout::Narrow => {
                self.detail_view = true;
                window.focus(&self.back_focus, cx);
                cx.notify();
            }
            Layout::Wide => self.edit_world_book(id, cx),
        }
    }

    fn click_world_book(
        &mut self,
        id: Uuid,
        click_count: usize,
        layout: Layout,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.world_books.is_renaming_row(id) {
            return;
        }
        self.world_books.drop_rename();
        self.select_world_book(id, cx);
        window.focus(&self.world_books.rows.focus, cx);
        if layout == Layout::Narrow {
            self.open_world_book_row(layout, window, cx);
        } else if click_count == 2 {
            self.edit_world_book(id, cx);
        }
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

    fn cancel_world_book_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.world_books.end_rename(window, cx) {
            cx.notify();
        }
    }

    /// Ends the rename of the book `id` to `name`, which was stored, with the cursor on it. A
    /// name typed since stays as it is.
    pub(crate) fn world_book_renamed(
        &mut self,
        id: Uuid,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.world_books.finish_rename(id, name, window, cx) {
            self.select_world_book(id, cx);
        }
    }

    pub(crate) fn fail_world_book_rename(
        &mut self,
        id: Uuid,
        name: &str,
        reason: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.world_books.fail_rename(
            id,
            name,
            "Could not rename the World book",
            reason,
            window,
            cx,
        );
        cx.notify();
    }

    pub(super) fn duplicate_world_book(&mut self, id: Uuid, cx: &mut Context<Self>) {
        cx.emit(LibraryEvent::WorldBook(WorldBookRequest::Duplicate(id)));
    }

    pub(super) fn export_world_book(&mut self, id: Uuid, cx: &mut Context<Self>) {
        cx.emit(LibraryEvent::WorldBook(WorldBookRequest::Export(id)));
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
        window.focus(&self.world_books.rows.focus, cx);
        let item = menu_item(id, cx);
        let items = vec![
            item("Edit\u{2026}", |library, id, _, cx| {
                library.edit_world_book(id, cx);
            }),
            item("Rename", Library::begin_world_book_rename),
            item("Duplicate", |library, id, _, cx| {
                library.duplicate_world_book(id, cx);
            }),
            item("Export\u{2026}", |library, id, _, cx| {
                library.export_world_book(id, cx);
            }),
            item("Delete", |library, id, _, cx| {
                library.delete_world_book(id, cx);
            }),
        ];
        self.world_books
            .rows
            .open_menu(id, position, items, window, cx);
        cx.notify();
    }

    pub(super) fn world_book_list(
        &self,
        width: Pixels,
        layout: Layout,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        RowListView {
            id: "library-world-book-list",
            rows_id: "library-world-book-rows",
            list: &self.world_books.rows,
            kind: WORLD_BOOKS,
            row_height: |_, _| RENAMABLE_ROW_HEIGHT,
            row: Self::world_book_row,
            move_cursor: Self::move_world_book_cursor,
            open: Self::open_world_book_row,
            rename: Self::begin_world_book_rename,
            delete: |library, id, _, cx| library.delete_world_book(id, cx),
            show_menu: Self::show_world_book_menu,
            state: |library| &library.world_books.rows,
        }
        .render(self, width, layout, cx)
    }

    fn world_book_row(
        &self,
        position: usize,
        layout: Layout,
        cx: &Context<Self>,
    ) -> Option<Stateful<Div>> {
        let book = self.world_books.rows.at(position)?;
        let id = book.id;
        let row = RenamableRow {
            selector: world_book_row_selector(id),
            label: row_label(book),
            summary: entry_count(book.entries),
            error_selector: WORLD_BOOK_RENAME_ERROR_SELECTOR,
            show_menu: Self::show_world_book_menu,
            cancel: Self::cancel_world_book_rename,
        };
        Some(
            renamable_row(&self.world_books, position, row, cx)?.on_click(cx.listener(
                move |library, event: &ClickEvent, window, cx| {
                    library.click_world_book(id, event.click_count(), layout, window, cx);
                },
            )),
        )
    }
}
