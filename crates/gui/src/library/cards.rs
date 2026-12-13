//! What character and persona cards share: the card's menu, the cursor's Edit and Duplicate,
//! which hand each card to its own editor, and the picture chosen for a draft.

use gpui::{Context, EntityId, Pixels, Point, Window};
use gpui_component::menu::PopupMenuItem;

use super::character_editor::CharacterEditor;
use super::persona_editor::PersonaEditor;
use super::{CardGridHost as _, Library};
use crate::portrait::PortraitId;

impl Library {
    /// The card at the cursor, while the Library shows Characters or Personas.
    fn card_at_cursor(&self) -> Option<PortraitId> {
        self.kind.cards()?;
        self.selected_portrait().cloned()
    }

    /// Asks for the stored card `target` to be read and opened in its editor.
    fn edit_card(&mut self, target: PortraitId, cx: &mut Context<Self>) {
        match target {
            PortraitId::Character(id) => self.edit_character(id, cx),
            PortraitId::Persona(id) => self.edit_persona(id, cx),
        }
    }

    /// Asks for a copy of the stored card `target` to be read and opened in its editor.
    fn duplicate_card(&mut self, target: PortraitId, cx: &mut Context<Self>) {
        match target {
            PortraitId::Character(id) => self.duplicate_character(id, cx),
            PortraitId::Persona(id) => self.duplicate_persona(id, cx),
        }
    }

    /// Opens the editor on the card at the cursor, as F2 asks.
    pub(super) fn edit_card_at_cursor(&mut self, cx: &mut Context<Self>) {
        if let Some(target) = self.card_at_cursor() {
            self.edit_card(target, cx);
        }
    }

    /// Opens the editor on a copy of the card at the cursor, as Ctrl/Cmd+D asks.
    pub(super) fn duplicate_card_at_cursor(&mut self, cx: &mut Context<Self>) {
        if let Some(target) = self.card_at_cursor() {
            self.duplicate_card(target, cx);
        }
    }

    /// Shows the picture chosen for the character or persona draft of the editor form
    /// `requester`: `Ok(None)` when the user chose no file, or why the file could not be used. Dropped once that form is
    /// no longer the open editor, so that it never reaches another draft.
    pub(crate) fn draft_picture_chosen(
        &mut self,
        requester: EntityId,
        chosen: Result<Option<Vec<u8>>, String>,
        cx: &mut Context<Self>,
    ) {
        if let Some(form) = self
            .editor::<CharacterEditor>()
            .filter(|form| form.entity_id() == requester)
        {
            form.update(cx, |form, cx| form.picture_chosen(chosen, cx));
        } else if let Some(form) = self
            .editor::<PersonaEditor>()
            .filter(|form| form.entity_id() == requester)
        {
            form.update(cx, |form, cx| form.picture_chosen(chosen, cx));
        }
    }

    /// Opens the menu of the card at `position` among the listed ones, at `at` in window
    /// coordinates, with the cursor moved onto it.
    pub(super) fn open_card_menu(
        &mut self,
        position: usize,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_cursor(Some(position), cx);
        let Some(target) = self.card_at_cursor() else {
            return;
        };
        let library = cx.weak_entity();
        let edit = PopupMenuItem::new("Edit\u{2026}").on_click({
            let (library, target) = (library.clone(), target.clone());
            move |_, _, cx| {
                library
                    .update(cx, |library, cx| library.edit_card(target.clone(), cx))
                    .ok();
            }
        });
        let duplicate = PopupMenuItem::new("Duplicate").on_click({
            let target = target.clone();
            move |_, _, cx| {
                library
                    .update(cx, |library, cx| library.duplicate_card(target.clone(), cx))
                    .ok();
            }
        });
        let delete = self.delete_menu_item(target, cx);
        self.card_menu.update(cx, |menu, cx| {
            menu.open(at, vec![edit, duplicate, delete], window, cx)
        });
    }

    /// Moves the cursor onto the card of `target`, when the filter lists it.
    pub(crate) fn select_card(&mut self, target: &PortraitId, cx: &mut Context<Self>) {
        if let Some(position) = self.grid.position_of(self.all_cards(), target) {
            self.set_cursor(Some(position), cx);
        }
    }

    pub(super) fn close_card_menu(&self, cx: &mut Context<Self>) {
        self.card_menu.update(cx, |menu, cx| menu.close(cx));
    }
}
