//! The selected World book's details: its name, entry and chat counts, the switch that attaches
//! it to every chat, and its actions.

use adamantine_app::worldbooks::WorldBookSummary;
use gpui::{AnyElement, Context, Role, SharedString, div, prelude::*};
use gpui_component::button::ButtonVariants as _;
use gpui_component::switch::Switch;
use gpui_component::{ActiveTheme as _, Icon, h_flex};
use gpui_kit_assets::IconName;
use uuid::Uuid;

use super::detail::marked;
use super::world_book_list::entry_count;
use super::{Layout, Library, LibraryEvent, WorldBookRequest};
use crate::detail_panel;
use crate::dialog_controls::{icon_button, labelled_button};
use crate::theme::type_scale::SUPPORTING_SIZE;
use crate::tooltip::tooltipped;

pub const WORLD_BOOK_GLOBAL_SELECTOR: &str = "library-world-book-global";
pub const WORLD_BOOK_NOTE_SELECTOR: &str = "library-world-book-note";
pub const WORLD_BOOK_EDIT_SELECTOR: &str = "library-world-book-edit";
pub const WORLD_BOOK_DUPLICATE_SELECTOR: &str = "library-world-book-duplicate";
pub const WORLD_BOOK_EXPORT_SELECTOR: &str = "library-world-book-export";
pub const WORLD_BOOK_DELETE_SELECTOR: &str = "library-world-book-delete";

fn counts_line(book: &WorldBookSummary) -> String {
    format!("{}, {} enabled", entry_count(book.entries), book.enabled)
}

fn chats_line(book: &WorldBookSummary) -> String {
    match book.chats {
        1 => "Used in 1 chat".to_owned(),
        count => format!("Used in {count} chats"),
    }
}

fn switch_label(book: &WorldBookSummary) -> String {
    format!("Attach {} to every chat", book.name)
}

impl Library {
    /// What the panel says about the World book at the cursor: its entry counts, its chat count
    /// and the accessible label of its switch.
    pub fn world_book_details(&self) -> Option<[String; 3]> {
        let book = self.world_books.rows.selected()?;
        Some([counts_line(book), chats_line(book), switch_label(book)])
    }

    /// Why the last change asked of the selected World book did nothing.
    pub fn world_book_note(&self) -> Option<&str> {
        self.world_books.note.as_deref()
    }

    /// Asks for the book `id` to be attached to every chat, or not, dismissing why the last
    /// change asked of it failed.
    fn set_world_book_global(&mut self, id: Uuid, global: bool, cx: &mut Context<Self>) {
        self.world_books.note = None;
        cx.emit(LibraryEvent::WorldBook(WorldBookRequest::SetGlobal {
            id,
            global,
        }));
        cx.notify();
    }

    /// Shows at the switch why the configuration could not be changed for the book `id`. Returns
    /// whether it did: only while that book is the one at the cursor.
    pub(crate) fn note_world_book_switch(
        &mut self,
        id: Uuid,
        reason: String,
        cx: &mut Context<Self>,
    ) -> bool {
        let at_cursor = self.selected_world_book() == Some(id);
        if at_cursor {
            self.world_books.note = Some(reason.into());
            cx.notify();
        }
        at_cursor
    }

    /// What the panel holds for the World book at the cursor: its details, and below them its
    /// actions. `None` without a book there. In the narrow layout, a view of its own, the
    /// details start with Back.
    pub(super) fn world_book_detail(
        &self,
        layout: Layout,
        cx: &Context<Self>,
    ) -> Option<[AnyElement; 2]> {
        let book = self.world_books.rows.selected()?;
        let id = book.id;
        let muted = cx.theme().muted_foreground;
        let line = |text: String| {
            div()
                .text_size(SUPPORTING_SIZE)
                .text_color(muted)
                .child(text)
                .into_any_element()
        };
        let mut contents = Vec::new();
        if layout == Layout::Narrow {
            contents.push(self.detail_back(cx).into_any_element());
        }
        contents.push(detail_panel::heading(&book.name).into_any_element());
        contents.push(line(counts_line(book)));
        contents.push(line(chats_line(book)));
        let global = book.global;
        contents.push(
            marked(
                WORLD_BOOK_GLOBAL_SELECTOR,
                Switch::new("library-world-book-global-switch")
                    .checked(global)
                    .label("Attach to every chat")
                    .accessibility_label(switch_label(book))
                    .on_click(cx.listener(move |library, checked: &bool, _, cx| {
                        library.set_world_book_global(id, *checked, cx);
                    })),
            )
            .into_any_element(),
        );
        if let Some(note) = self.world_books.note.clone() {
            contents.push(
                div()
                    .id("library-world-book-note")
                    .debug_selector(|| WORLD_BOOK_NOTE_SELECTOR.to_owned())
                    .role(Role::Alert)
                    .text_size(SUPPORTING_SIZE)
                    .text_color(cx.theme().danger)
                    .child(note)
                    .into_any_element(),
            );
        }

        let edit = labelled_button(
            WORLD_BOOK_EDIT_SELECTOR,
            Some(IconName::Pencil),
            "Edit\u{2026}",
            None,
        )
        .secondary()
        .on_click(cx.listener(move |library, _, _, cx| {
            library.edit_world_book(id, cx);
        }));
        let duplicate = icon_button(
            WORLD_BOOK_DUPLICATE_SELECTOR,
            Icon::new(IconName::Copy).text_color(muted),
            "Duplicate",
        )
        .secondary()
        .on_click(cx.listener(move |library, _, _, cx| {
            library.duplicate_world_book(id, cx);
        }));
        let export = labelled_button(
            WORLD_BOOK_EXPORT_SELECTOR,
            Some(IconName::Upload),
            "Export\u{2026}",
            None,
        )
        .secondary()
        .on_click(cx.listener(move |library, _, _, cx| {
            library.export_world_book(id, cx);
        }));
        let delete = icon_button(
            WORLD_BOOK_DELETE_SELECTOR,
            Icon::new(IconName::Trash).text_color(cx.theme().danger),
            "Delete",
        )
        .ghost()
        .on_click(cx.listener(move |library, _, _, cx| {
            library.delete_world_book(id, cx);
        }));
        // Delete is held apart from the other actions.
        let actions = detail_panel::footer()
            .child(marked(WORLD_BOOK_EDIT_SELECTOR, edit))
            .child(tooltipped(
                WORLD_BOOK_DUPLICATE_SELECTOR,
                Some("Duplicate".into()),
                duplicate,
            ))
            .child(marked(WORLD_BOOK_EXPORT_SELECTOR, export))
            .child(h_flex().flex_1())
            .child(tooltipped(
                WORLD_BOOK_DELETE_SELECTOR,
                Some("Delete".into()),
                delete,
            ));
        let scroll = SharedString::from(format!("library-world-book-scroll-{id}"));
        Some([
            detail_panel::scrolled(scroll, contents).into_any_element(),
            actions.into_any_element(),
        ])
    }
}
