//! The Character and Persona chips' Edit action on each stored row and the "New …" row below
//! them, which open the Library at the editor. Both are buttons in the menu's Tab order, and
//! F2 and Ctrl/Cmd+N do the same on the highlighted row and for a new one.

use gpui::{
    AnyElement, App, Div, InteractiveElement as _, IntoElement, ParentElement as _, WeakEntity,
    Window, actions, div,
};
use gpui_kit_assets::IconName as ExtraIcon;
use uuid::Uuid;

use super::menu::{leave_for, new_row, row_action};
use super::{ChipEvent, ComposerChips, RoleKind};
use crate::keyboard::ROLE_MENU_CONTEXT;
use crate::portrait::PortraitId;

actions!(role_menu, [EditChoice, NewChoice]);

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

/// Adds the keys that edit the highlighted row and start a new one to the menu of `kind`.
pub(super) fn with_actions(
    menu: Div,
    kind: RoleKind,
    chips: &WeakEntity<ComposerChips>,
) -> impl IntoElement + use<> {
    let editing = chips.clone();
    let creating = chips.clone();
    let new = match kind {
        RoleKind::Character => ChipEvent::NewCharacter,
        RoleKind::Persona => ChipEvent::NewPersona,
    };
    div()
        .key_context(ROLE_MENU_CONTEXT)
        .on_action(move |_: &EditChoice, window: &mut Window, cx: &mut App| {
            let event = editing
                .update(cx, |chips, _| chips.highlighted_edit(kind))
                .ok()
                .flatten();
            if let Some(event) = event {
                leave_for(&editing, event, window, cx);
            }
        })
        .on_action(move |_: &NewChoice, window: &mut Window, cx: &mut App| {
            leave_for(&creating, new.clone(), window, cx);
        })
        .child(menu)
}

impl ComposerChips {
    /// The event that opens the editor of the highlighted row of the menu of `kind`, unless the
    /// row is the one for no choice, has no card, or holds a card that cannot be read.
    fn highlighted_edit(&self, kind: RoleKind) -> Option<ChipEvent> {
        let row = self.menu.as_ref()?.state.highlighted?;
        let choice = self.choices(kind).into_iter().nth(row)?;
        if choice.problem.is_some() {
            return None;
        }
        Some(match choice.id.stored()? {
            PortraitId::Character(id) => ChipEvent::EditStoredCharacter(id),
            PortraitId::Persona(id) => ChipEvent::EditStoredPersona(id),
        })
    }
}
