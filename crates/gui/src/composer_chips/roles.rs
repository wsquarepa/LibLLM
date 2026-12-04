//! The Character chip's Edit action on each stored row and the "New character" row below them,
//! which open the Library at the editor. Both are buttons in the menu's Tab order, and F2 and
//! Ctrl/Cmd+N do the same on the highlighted row and for a new one. Only the menu that replaces
//! a deleted character has these rows: the Persona chip opens no menu.

use adamantine_core::character::CharacterId;
use gpui::{
    AnyElement, App, Div, InteractiveElement as _, IntoElement, ParentElement as _, WeakEntity,
    Window, actions, div,
};
use gpui_kit_assets::IconName as ExtraIcon;
use uuid::Uuid;

use super::menu::{leave_for, new_row, row_action};
use super::{ChipEvent, ComposerChips, RoleChoice, RoleKind};
use crate::keyboard::ROLE_MENU_CONTEXT;

actions!(role_menu, [EditChoice, NewChoice]);

pub const CHARACTER_NEW_SELECTOR: &str = "character-chip-new";
const NEW_CHARACTER_LABEL: &str = "New character\u{2026}";

/// Names a character's Edit action in the menu.
pub fn character_edit_selector(id: Uuid) -> String {
    format!("character-chip-edit-{id}")
}

/// The Edit action of the stored character `id`, named `name`.
pub(super) fn edit_action(
    id: CharacterId,
    name: &str,
    chips: &WeakEntity<ComposerChips>,
    cx: &App,
) -> AnyElement {
    row_action(
        character_edit_selector(id.uuid()),
        "Edit",
        ExtraIcon::Pencil,
        name,
        ChipEvent::EditStoredCharacter(id),
        chips.clone(),
        cx,
    )
}

/// The divider and the "New character" row under the characters.
pub(super) fn below_rows(chips: &WeakEntity<ComposerChips>, cx: &App) -> Vec<AnyElement> {
    new_row(
        CHARACTER_NEW_SELECTOR,
        NEW_CHARACTER_LABEL,
        ChipEvent::NewCharacter,
        chips,
        cx,
    )
}

/// Adds the keys that edit the highlighted row and start a new one to the character menu.
pub(super) fn with_actions(
    menu: Div,
    chips: &WeakEntity<ComposerChips>,
) -> impl IntoElement + use<> {
    let editing = chips.clone();
    let creating = chips.clone();
    div()
        .key_context(ROLE_MENU_CONTEXT)
        .on_action(move |_: &EditChoice, window: &mut Window, cx: &mut App| {
            let event = editing
                .update(cx, |chips, _| chips.highlighted_edit())
                .ok()
                .flatten();
            if let Some(event) = event {
                leave_for(&editing, event, window, cx);
            }
        })
        .on_action(move |_: &NewChoice, window: &mut Window, cx: &mut App| {
            leave_for(&creating, ChipEvent::NewCharacter, window, cx);
        })
        .child(menu)
}

impl ComposerChips {
    /// The event that opens the editor of the highlighted row of the character menu, unless the
    /// row has no card or holds a card that cannot be read.
    fn highlighted_edit(&self) -> Option<ChipEvent> {
        let row = self.menu.as_ref()?.state.highlighted?;
        let choice = self.choices(RoleKind::Character).into_iter().nth(row)?;
        if choice.problem.is_some() {
            return None;
        }
        match choice.id {
            RoleChoice::Character(id) => id.map(ChipEvent::EditStoredCharacter),
            RoleChoice::Persona(_) => None,
        }
    }
}
