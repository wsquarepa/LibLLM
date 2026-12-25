//! The World books chip's menu: a checkbox row per stored book with its entry count and an Edit
//! action, and "+ New World book…" below them. With no book stored the menu has no filter. A book
//! attached to every session is checked and cannot be unchecked here; it keeps its Edit. Under
//! them, the "Active in last turn" section
//! lists the open session's Active entries, each with Open, when the last turn had any.
//!
//! The chip shows how many books apply to the open session. Its tooltip also gives the active
//! entry count.

use adamantine_app::prompt::Activation;
use adamantine_app::worldbooks::SessionBook;
use gpui::{
    AnyElement, App, Div, IntoElement as _, Pixels, Role, SharedString, WeakEntity, div,
    prelude::*, px,
};
use gpui_component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit_assets::IconName as ExtraIcon;
use uuid::Uuid;

use super::menu::{
    Check, Footer, Menu, NewRow, ROW_CONTENT_GAP, ROW_PADDING_X, Row, RowAction, divider,
    leave_for, row_action, section_heading,
};
use super::{ChipEvent, ComposerChips, row_text};
use crate::library::world_book_draft::entry_name;
use crate::theme::type_scale::SECONDARY_SIZE;

pub const WORLD_BOOK_NEW_SELECTOR: &str = "world-book-new";
/// Names the "Active in last turn" section of the menu.
pub const ACTIVE_ENTRIES_SELECTOR: &str = "world-book-active-entries";
const ACTIVE_HEADING: &str = "Active in last turn";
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

/// Names the "All sessions" caption of a World book attached to every session.
pub fn world_book_every_session_selector(id: Uuid) -> String {
    format!("world-book-every-session-{id}")
}

fn entry_count(book: &SessionBook) -> SharedString {
    match book.entries {
        1 => "1 entry".into(),
        count => format!("{count} entries").into(),
    }
}

/// One checkbox row per book, in order, checked when the book applies to the open session, then
/// the section of the `active` entries when there are any.
pub(super) fn menu(books: &[SessionBook], active: &[Activation]) -> Menu {
    Menu {
        heading: "World books in this session",
        filter: (!books.is_empty()).then_some("Filter World books"),
        multi_select: true,
        rows: books.iter().map(row).collect(),
        new: Some(NewRow {
            selector: WORLD_BOOK_NEW_SELECTOR,
            label: "New World book\u{2026}",
            event: ChipEvent::NewWorldBook,
        }),
        footer: if active.is_empty() {
            Footer::None
        } else {
            Footer::ActiveEntries(active.to_vec())
        },
    }
}

/// A book attached to every session stays checked, so its row picks nothing. It can still be opened,
/// and a screen reader hears why it cannot be unchecked.
fn row(book: &SessionBook) -> Row {
    let row = Row {
        selector: world_book_option_selector(book.id),
        label: book.name.clone().into(),
        second: Some(entry_count(book)),
        edit: Some(RowAction {
            button: world_book_edit_selector(book.id),
            event: ChipEvent::EditWorldBook(book.id),
        }),
        ..Row::default()
    };
    if book.global {
        Row {
            announced: Some(format!("{}, attached to every session", book.name).into()),
            check: Check::Fixed,
            every_session: Some(book.id),
            ..row
        }
    } else {
        Row {
            check: Check::when(book.attached),
            pick: Some(ChipEvent::WorldBook {
                id: book.id,
                attached: !book.attached,
            }),
            ..row
        }
    }
}

pub(super) fn every_session_mark(book: Uuid, cx: &App) -> Div {
    div()
        .debug_selector(move || world_book_every_session_selector(book))
        .text_size(SECONDARY_SIZE)
        .text_color(cx.theme().muted_foreground)
        .child("All sessions")
}

/// The details appended to the World books chip's title in its tooltip and accessible name.
pub(super) fn label(applying: usize, active: usize) -> String {
    let count = format!("{applying} in this session");
    match active {
        0 => count,
        1 => format!("{count}, 1 entry active in the last turn"),
        active => format!("{count}, {active} entries active in the last turn"),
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

/// "Active in last turn (N)" over the entries in injection order.
pub(super) fn active_section(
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
    let event = ChipEvent::OpenActiveEntry {
        book: active.book,
        entry: active.entry,
    };
    let clicked = chips.clone();
    let open = event.clone();
    let theme = cx.theme();
    h_flex()
        .id(("world-book-active-row", position))
        .role(Role::ListItem)
        .aria_label(announced(active))
        .flex_shrink_0()
        .h(ACTIVE_ROW_HEIGHT)
        .px(ROW_PADDING_X)
        .gap(ROW_CONTENT_GAP)
        .items_center()
        .rounded(theme.radius)
        .hover(|row| row.bg(theme.accent))
        .cursor_pointer()
        .on_click(move |_, window, cx| leave_for(&clicked, open.clone(), window, cx))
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
            event,
            chips.clone(),
            cx,
        ))
        .into_any_element()
}

impl ComposerChips {
    /// Shows the World books chip as loading, for while the books of another session are read,
    /// and closes its menu.
    pub(crate) fn forget_world_books(&mut self, cx: &mut gpui::Context<Self>) {
        self.world_books.reload();
        self.close_disabled_menu(cx);
        cx.notify();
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
}

#[cfg(test)]
mod tests {
    use adamantine_app::worldbooks::SessionBook;
    use uuid::Uuid;

    use super::entry_count;

    #[test]
    fn the_entry_count_is_singular_for_one() {
        for (entries, expected) in [(0, "0 entries"), (1, "1 entry"), (3, "3 entries")] {
            let book = SessionBook {
                id: Uuid::nil(),
                name: "Lore".to_owned(),
                entries,
                global: false,
                attached: false,
            };
            assert_eq!(entry_count(&book), expected);
        }
    }
}
