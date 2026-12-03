//! The World books chip's menu: a checkbox row per stored book with its entry count and an Edit
//! action, and "+ New World book…" below them. A book attached to every chat is checked and
//! cannot be unchecked here; it keeps its Edit. Under them, the "Active in last turn" section
//! lists the open session's Active entries, each with Open, when the last turn had any.
//!
//! The chip's label is the number of books that apply to the open session, then how many
//! entries are active.

use adamantine_app::prompt::Activation;
use adamantine_app::worldbooks::SessionBook;
use gpui::{
    AnyElement, App, IntoElement as _, Pixels, Role, SharedString, WeakEntity, div, prelude::*, px,
};
use gpui_component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit_assets::IconName as ExtraIcon;
use uuid::Uuid;

use super::menu::{
    Check, MenuRow, ROW_CONTENT_GAP, ROW_PADDING_X, RowInfo, divider, new_row, row_action,
    section_heading,
};
use super::{ChipEvent, ComposerChips, WorldBooksState, row_text};
use crate::library::entry_name;
use crate::theme::type_scale::SECONDARY_SIZE;

pub const WORLD_BOOK_NEW_SELECTOR: &str = "world-book-new";
/// Names the "Active in last turn" section of the menu.
pub const ACTIVE_ENTRIES_SELECTOR: &str = "world-book-active-entries";
const NEW_BOOK_LABEL: &str = "New World book\u{2026}";
const ALL_CHATS: &str = "All chats";
const ACTIVE_HEADING: &str = "ACTIVE IN LAST TURN";
const ACTIVE_ROW_HEIGHT_PX: f32 = 44.;
const ACTIVE_ROW_HEIGHT: Pixels = px(ACTIVE_ROW_HEIGHT_PX);
/// The Active entries scroll past this many rows, so the books above them stay in view.
const ACTIVE_VISIBLE_ROWS: f32 = 3.;
const ACTIVE_LIST_MAX_HEIGHT: Pixels = px(ACTIVE_VISIBLE_ROWS * ACTIVE_ROW_HEIGHT_PX);

/// Names a World book's menu entry so headless tests can click it.
pub fn world_book_option_selector(id: Uuid) -> String {
    format!("world-book-option-{id}")
}

/// Names a World book's Edit action in the menu.
pub fn world_book_edit_selector(id: Uuid) -> String {
    format!("world-book-edit-{id}")
}

/// Names the Open action of the Active entry at `position` in the menu's section.
pub fn active_entry_open_selector(position: usize) -> String {
    format!("world-book-active-open-{position}")
}

/// Names the "All chats" caption of a World book attached to every chat.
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
                check: if book.global {
                    Check::Fixed
                } else {
                    Check::when(book.applies())
                },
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

/// The chip's text: how many books apply, then how many entries are active when any are.
pub(super) fn label(applying: usize, active: usize) -> String {
    match active {
        0 => applying.to_string(),
        active => format!("{applying} \u{b7} {active} active"),
    }
}

/// What the row of an Active entry announces: the entry's name, then its book's.
pub(super) fn announced(active: &Activation) -> String {
    format!(
        "{}, {}",
        entry_name(&active.title, &active.keys),
        active.book_name
    )
}

/// The divider and the "+ New World book…" row under the books, then the section of the
/// `active` entries when there are any.
pub(super) fn below_rows(
    active: &[Activation],
    chips: &WeakEntity<ComposerChips>,
    cx: &App,
) -> Vec<AnyElement> {
    let mut below = new_row(
        WORLD_BOOK_NEW_SELECTOR,
        NEW_BOOK_LABEL,
        ChipEvent::NewWorldBook,
        chips,
        cx,
    );
    if !active.is_empty() {
        below.push(active_section(active, chips, cx));
    }
    below
}

/// "Active in last turn (N)" over the entries in injection order.
fn active_section(
    active: &[Activation],
    chips: &WeakEntity<ComposerChips>,
    cx: &App,
) -> AnyElement {
    let rows = active
        .iter()
        .enumerate()
        .map(|(position, active)| active_row(position, active, chips, cx));
    v_flex()
        .debug_selector(|| ACTIVE_ENTRIES_SELECTOR.to_owned())
        .child(divider(cx))
        .child(section_heading(
            format!("{ACTIVE_HEADING} ({})", active.len()),
            cx,
        ))
        .child(
            v_flex()
                .id("world-book-active-rows")
                .role(Role::List)
                .max_h(ACTIVE_LIST_MAX_HEIGHT)
                .overflow_y_scroll()
                .children(rows),
        )
        .into_any_element()
}

fn active_row(
    position: usize,
    active: &Activation,
    chips: &WeakEntity<ComposerChips>,
    cx: &App,
) -> AnyElement {
    let name = entry_name(&active.title, &active.keys);
    h_flex()
        .id(("world-book-active-row", position))
        .role(Role::ListItem)
        .aria_label(announced(active))
        .flex_shrink_0()
        .h(ACTIVE_ROW_HEIGHT)
        .px(ROW_PADDING_X)
        .gap(ROW_CONTENT_GAP)
        .items_center()
        .child(row_text(
            name.clone().into(),
            Some(active.book_name.clone().into()),
            cx,
        ))
        .child(row_action(
            active_entry_open_selector(position),
            "Open",
            ExtraIcon::ArrowRight,
            &name,
            ChipEvent::OpenActiveEntry {
                book: active.book,
                entry: active.entry,
            },
            chips.clone(),
            cx,
        ))
        .into_any_element()
}

impl ComposerChips {
    /// Shows the World books chip as loading, for while the books of another session are read,
    /// and closes its menu.
    pub(crate) fn forget_world_books(&mut self, cx: &mut gpui::Context<Self>) {
        self.world_books = WorldBooksState::Loading;
        self.close_disabled_menu(cx);
        cx.notify();
    }

    /// Whether the open session's books are still being read.
    pub(super) fn world_books_loading(&self) -> bool {
        self.chosen.is_some() && matches!(self.world_books, WorldBooksState::Loading)
    }

    /// Shows `active` as the open session's Active entries, in injection order.
    pub(crate) fn show_active_entries(
        &mut self,
        active: Vec<Activation>,
        cx: &mut gpui::Context<Self>,
    ) {
        self.active = active;
        cx.notify();
    }

    /// What each row of the "Active in last turn" section announces, in order.
    pub fn active_entry_labels(&self) -> Vec<String> {
        self.active.iter().map(announced).collect()
    }

    /// How many of the books apply to the open session.
    pub(super) fn applying_world_books(&self) -> usize {
        self.world_books()
            .unwrap_or_default()
            .iter()
            .filter(|book| book.applies())
            .count()
    }

    /// The event that picking the book in row `row` reports. A book attached to every chat
    /// stays checked, so picking it changes nothing.
    pub(super) fn toggled_world_book(&self, row: usize) -> Option<ChipEvent> {
        let book = self.world_books()?.get(row)?;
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
        if let Some(book) = self.world_books().and_then(|books| books.get(row)) {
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
