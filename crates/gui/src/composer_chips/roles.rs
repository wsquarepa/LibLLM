//! The Character and Persona chips' Edit action on each stored row and the "New …" row below
//! them, which open the Library at the editor. Both are buttons in the menu's Tab order.

use gpui::{AnyElement, App, WeakEntity};
use gpui_kit_assets::IconName as ExtraIcon;
use uuid::Uuid;

use super::menu::{new_row, row_action};
use super::{ChipEvent, ComposerChips, RoleKind};
use crate::portrait::PortraitId;

pub const CHARACTER_NEW_SELECTOR: &str = "character-chip-new";
pub const PERSONA_NEW_SELECTOR: &str = "persona-chip-new";
const NEW_CHARACTER_LABEL: &str = "New character\u{2026}";
const NEW_PERSONA_LABEL: &str = "New persona\u{2026}";

/// Names a character's Edit action in the menu.
pub fn character_edit_selector(id: Uuid) -> String {
    format!("character-chip-edit-{id}")
}

/// Names a persona's Edit action in the menu.
pub fn persona_edit_selector(id: Uuid) -> String {
    format!("persona-chip-edit-{id}")
}

/// The Edit action of the stored character or persona `target`, named `name`.
pub(super) fn edit_action(
    target: PortraitId,
    name: &str,
    chips: &WeakEntity<ComposerChips>,
    cx: &App,
) -> AnyElement {
    let (selector, event) = match target {
        PortraitId::Character(id) => (
            character_edit_selector(id.uuid()),
            ChipEvent::EditStoredCharacter(id),
        ),
        PortraitId::Persona(id) => (
            persona_edit_selector(id.uuid()),
            ChipEvent::EditStoredPersona(id),
        ),
    };
    row_action(
        selector,
        "Edit",
        ExtraIcon::Pencil,
        name,
        event,
        chips.clone(),
        cx,
    )
}

/// The divider and the "New …" row under the choices of `kind`.
pub(super) fn below_rows(
    kind: RoleKind,
    chips: &WeakEntity<ComposerChips>,
    cx: &App,
) -> Vec<AnyElement> {
    let (selector, label, event) = match kind {
        RoleKind::Character => (
            CHARACTER_NEW_SELECTOR,
            NEW_CHARACTER_LABEL,
            ChipEvent::NewCharacter,
        ),
        RoleKind::Persona => (
            PERSONA_NEW_SELECTOR,
            NEW_PERSONA_LABEL,
            ChipEvent::NewPersona,
        ),
    };
    new_row(selector, label, event, chips, cx)
}
