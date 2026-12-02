//! The World books chip's menu: a checkbox row per stored book with its entry count and an Edit
//! action, and "+ New world book…" below them. A book attached to every chat is checked and
//! cannot be unchecked here; it keeps its Edit.
//!
//! The chip's label is the number of books that apply to the open session. The rows are a
//! single list, which leaves room above or below them for another section.

use adamantine_app::worldbooks::SessionBook;
use gpui::{AnyElement, App, IntoElement as _, SharedString, WeakEntity, div, prelude::*};
use gpui_component::ActiveTheme as _;
use gpui_kit_assets::IconName as ExtraIcon;
use uuid::Uuid;

use super::menu::{MenuRow, RowInfo, new_row, row_action};
use super::{ChipEvent, ComposerChips, row_text};
use crate::theme::type_scale::SECONDARY_SIZE;

pub const WORLD_BOOK_NEW_SELECTOR: &str = "world-book-new";
const NEW_BOOK_LABEL: &str = "New world book\u{2026}";
const ALL_CHATS: &str = "All chats";

/// Names a world book's menu entry so headless tests can click it.
pub fn world_book_option_selector(id: Uuid) -> String {
    format!("world-book-option-{id}")
}

/// Names a world book's Edit action in the menu.
pub fn world_book_edit_selector(id: Uuid) -> String {
    format!("world-book-edit-{id}")
}

/// Names the "All chats" caption of a world book attached to every chat.
pub fn world_book_all_chats_selector(id: Uuid) -> String {
    format!("world-book-all-chats-{id}")
}

fn entry_count(book: &SessionBook) -> SharedString {
    match book.entries {
        1 => "1 entry".into(),
        count => format!("{count} entries").into(),
    }
}

/// Every row can be highlighted, so that Enter opens the Edit of a book attached to every chat
/// too. The filter matches the name; a screen reader also hears that a global book is attached
/// to every chat.
pub(super) fn info(book: &SessionBook) -> RowInfo {
    let mut info = RowInfo::new(book.name.clone().into(), true);
    if book.global {
        info.announced = Some(format!("{}, attached to every chat", book.name).into());
    }
    info
}

/// One checkbox row per book, in order, checked when the book applies to the open session.
pub(super) fn rows(
    books: &[SessionBook],
    chips: &WeakEntity<ComposerChips>,
    cx: &App,
) -> Vec<MenuRow> {
    books
        .iter()
        .map(|book| {
            let text = row_text(book.name.clone().into(), Some(entry_count(book)), cx);
            let mut content = vec![if book.global {
                text.text_color(cx.theme().muted_foreground)
                    .into_any_element()
            } else {
                text.into_any_element()
            }];
            if book.global {
                content.push(all_chats_caption(book.id, cx));
            }
            content.push(row_action(
                world_book_edit_selector(book.id),
                "Edit",
                ExtraIcon::Pencil,
                &book.name,
                ChipEvent::EditWorldBook(book.id),
                chips.clone(),
                cx,
            ));
            MenuRow {
                info: info(book),
                checked: book.applies(),
                boxed: true,
                selector: world_book_option_selector(book.id),
                content,
            }
        })
        .collect()
}

fn all_chats_caption(id: Uuid, cx: &App) -> AnyElement {
    div()
        .debug_selector(move || world_book_all_chats_selector(id))
        .flex_shrink_0()
        .text_size(SECONDARY_SIZE)
        .text_color(cx.theme().muted_foreground)
        .child(ALL_CHATS)
        .into_any_element()
}

/// The divider and the "+ New world book…" row under the books.
pub(super) fn below_rows(chips: &WeakEntity<ComposerChips>, cx: &App) -> Vec<AnyElement> {
    new_row(
        WORLD_BOOK_NEW_SELECTOR,
        NEW_BOOK_LABEL,
        ChipEvent::NewWorldBook,
        chips,
        cx,
    )
}

impl ComposerChips {
    /// Shows none of the books as attached by the open session itself, for while the books of
    /// another session are read.
    pub(crate) fn forget_attached_world_books(&mut self, cx: &mut gpui::Context<Self>) {
        for book in self.world_books.iter_mut().flatten() {
            book.attached = false;
        }
        cx.notify();
    }

    /// How many of the books apply to the open session.
    pub(super) fn applying_world_books(&self) -> usize {
        self.world_books
            .iter()
            .flatten()
            .filter(|book| book.applies())
            .count()
    }

    /// The event that picking the book in row `row` reports. A book attached to every chat
    /// stays checked, so picking it changes nothing.
    pub(super) fn toggled_world_book(&self, row: usize) -> Option<ChipEvent> {
        let book = self.world_books.as_ref()?.get(row)?;
        (!book.global).then_some(ChipEvent::WorldBook {
            id: book.id,
            attached: !book.attached,
        })
    }

    /// Reports that the book in row `row` is to be edited, and closes the menu.
    pub(super) fn open_row(
        &mut self,
        row: usize,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) {
        if let Some(book) = self.world_books.as_ref().and_then(|books| books.get(row)) {
            let event = ChipEvent::EditWorldBook(book.id);
            self.leave_menu_for(event, window, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use adamantine_app::worldbooks::SessionBook;
    use uuid::Uuid;

    use super::{entry_count, info};

    fn book(name: &str, entries: usize, global: bool) -> SessionBook {
        SessionBook {
            id: Uuid::nil(),
            name: name.to_owned(),
            entries,
            global,
            attached: false,
        }
    }

    #[test]
    fn a_global_book_is_announced_as_attached_to_every_chat_but_filtered_by_its_name() {
        let own = info(&book("Lore", 2, false));
        let global = info(&book("Lore", 2, true));

        assert_eq!(own.announced, None);
        assert_eq!(
            global.announced.as_deref(),
            Some("Lore, attached to every chat")
        );
        assert_eq!(global.label.as_ref(), "Lore");
        assert!(global.pickable, "Enter still opens its Edit");
    }

    #[test]
    fn the_entry_count_is_singular_for_one() {
        for (entries, expected) in [(0, "0 entries"), (1, "1 entry"), (3, "3 entries")] {
            assert_eq!(entry_count(&book("Lore", entries, false)), expected);
        }
    }
}
