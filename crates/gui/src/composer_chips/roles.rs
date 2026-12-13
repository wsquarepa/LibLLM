//! The menu of the Character chip of a chat whose character was deleted, which offers the stored
//! characters in its place: each with its Edit action, and "New character…" below them. A card
//! that cannot be read is listed but neither chosen nor edited.

use adamantine_app::characters::CharacterEntry;
use uuid::Uuid;

use super::menu::{Footer, Menu, NewRow, Picture, Row, RowAction, SecondLine};
use super::{ChipEvent, Roles};

pub const CHARACTER_NEW_SELECTOR: &str = "character-chip-new";

/// Names a character's menu entry so headless tests can click it.
pub fn character_option_selector(id: Uuid) -> String {
    format!("character-option-{id}")
}

/// Names a character's Edit action in the menu.
pub fn character_edit_selector(id: Uuid) -> String {
    format!("character-chip-edit-{id}")
}

/// One row per stored character, in order. None is checked, because the chat's own is deleted.
pub(super) fn menu(roles: &Roles) -> Menu {
    let row = |entry: &CharacterEntry| {
        let uuid = entry.id.uuid();
        let readable = entry.problem.is_none();
        Row {
            selector: character_option_selector(uuid),
            label: entry.name.clone().into(),
            picture: Some(Picture(roles.pictures.characters.get(&entry.id).cloned())),
            second: entry
                .problem
                .as_ref()
                .map(|problem| SecondLine::Text(format!("Unreadable: {problem}").into())),
            pick: readable.then(|| ChipEvent::Character(entry.id.clone())),
            edit: readable.then(|| RowAction {
                button: Some(character_edit_selector(uuid)),
                event: ChipEvent::EditStoredCharacter(entry.id.clone()),
            }),
            ..Row::default()
        }
    };
    Menu {
        heading: "CHARACTER",
        filter: Some("Filter characters"),
        multi_select: false,
        rows: roles.characters.iter().map(row).collect(),
        new: Some(NewRow {
            selector: CHARACTER_NEW_SELECTOR,
            label: "New character\u{2026}",
            event: ChipEvent::NewCharacter,
        }),
        footer: Footer::None,
    }
}
