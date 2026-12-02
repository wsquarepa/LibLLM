//! The World books row list: a virtualized list in name order with a filter, a keyboard cursor,
//! inline rename and a context menu per row.

use adamantine_app::worldbooks::WorldBookSummary;
use gpui::{App, Context, Pixels, Window, prelude::*};
use uuid::Uuid;

use super::row_list::{ListedRow, MenuEntry, RowKind, RowList};
use super::{DuplicateItem, Kind, Layout, Library, LibraryEvent, NewItem, WorldBookRequest};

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

fn world_book_row_menu(_: Uuid) -> Vec<MenuEntry> {
    vec![
        MenuEntry::new("Edit\u{2026}", |library, id, _, cx| {
            library.edit_world_book(id, cx);
        }),
        MenuEntry::new("Rename", Library::begin_world_book_rename),
        MenuEntry::new("Duplicate", |library, id, _, cx| {
            library.duplicate_world_book(id, cx);
        }),
        MenuEntry::new("Export\u{2026}", |library, id, _, cx| {
            library.export_world_book(id, cx);
        }),
        MenuEntry::new("Delete", |library, id, _, cx| {
            library.delete_world_book(id, cx);
        }),
    ]
}

static WORLD_BOOK_ROWS: RowKind<WorldBookSummary> = RowKind {
    list_id: "library-world-book-list",
    rows_id: "library-world-book-rows",
    stored: "world books",
    rename_error_selector: WORLD_BOOK_RENAME_ERROR_SELECTOR,
    rows: |library| &library.world_books,
    rows_mut: |library| &mut library.world_books,
    row_selector: world_book_row_selector,
    row_label,
    summary: |book| entry_count(book.entries),
    open: Library::open_world_book_row,
    clicked: |library, id, click_count, layout, window, cx| {
        if layout == Layout::Narrow {
            library.open_world_book_row(layout, window, cx);
        } else if click_count == 2 {
            library.edit_world_book(id, cx);
        }
    },
    rename: Library::begin_world_book_rename,
    delete: |library, id, _, cx| library.delete_world_book(id, cx),
    menu: world_book_row_menu,
};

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
        self.world_books.select_id(id);
        cx.notify();
    }

    /// Enter on the list: the editor where the details are already on screen, and the details
    /// where they are not.
    fn open_world_book_row(&mut self, layout: Layout, window: &mut Window, cx: &mut Context<Self>) {
        if self.world_books.renaming.is_some() {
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
        self.end_row_rename(&WORLD_BOOK_ROWS, window, cx);
    }

    pub(crate) fn fail_world_book_rename(&mut self, message: String, cx: &mut Context<Self>) {
        if self.world_books.fail_rename(message) {
            cx.notify();
        }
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

    pub(super) fn world_book_list(
        &self,
        width: Pixels,
        layout: Layout,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        self.row_list(&WORLD_BOOK_ROWS, width, layout, cx)
    }

    /// Runs the list's own keys that work from anywhere in the Library, such as its filter.
    pub(super) fn on_world_book_keys<E: InteractiveElement>(
        &self,
        element: E,
        cx: &Context<Self>,
    ) -> E {
        element
            .on_action(cx.listener(|library, _: &NewItem, window, cx| {
                if library.browsing_world_books() {
                    library.new_world_book(window, cx);
                } else {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|library, _: &DuplicateItem, _, cx| {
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
