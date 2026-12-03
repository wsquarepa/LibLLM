//! Opening the character editor, from the details, the card's menu or F2, and what its Save
//! leads to.

use adamantine_app::characters::LibraryEntries;
use adamantine_core::character::{CharacterCard, CharacterId};
use gpui::{AppContext as _, Context, EntityId, Pixels, Point, Window};
use gpui_component::menu::PopupMenuItem;

use super::character_editor::{CharacterDraft, CharacterEditor};
use super::editing::EditorForm;
use super::{Arrival, CardGridHost as _, CharacterRequest, Kind, Library, LibraryEvent};
use crate::portrait::PortraitId;

impl Library {
    /// The character at the cursor, while the Library shows Characters.
    fn character_at_cursor(&self) -> Option<CharacterId> {
        if self.kind != Kind::Character {
            return None;
        }
        match self.selected_portrait()? {
            PortraitId::Character(id) => Some(id.clone()),
            PortraitId::Persona(_) => None,
        }
    }

    /// Asks for the stored card `id` to be read and opened in the editor.
    pub(super) fn edit_character(&mut self, id: CharacterId, cx: &mut Context<Self>) {
        if self.editor.is_none() {
            cx.emit(LibraryEvent::Character(CharacterRequest::Edit(id)));
        }
    }

    /// Opens the editor on the character at the cursor, as F2 asks.
    pub(super) fn edit_character_at_cursor(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.character_at_cursor() {
            self.edit_character(id, cx);
        }
    }

    /// Opens the editor on the stored card `id`, which reads as `card`, with the Name field
    /// ready. Finishing returns to the list. Does nothing while another editor is open.
    pub(crate) fn open_character_editor(
        &mut self,
        id: CharacterId,
        card: CharacterCard,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.editor.is_some() {
            return;
        }
        self.close_card_menu(cx);
        let picture = self.picture(&PortraitId::Character(id.clone())).cloned();
        let draft = CharacterDraft { id, card, picture };
        let form = cx.new(|cx| CharacterEditor::new(draft, window, cx));
        let subscription = self.subscribe_to_form(&form, window, cx);
        self.open_editor(
            EditorForm::Character(form),
            Arrival::FromList,
            None,
            subscription,
            window,
            cx,
        );
    }

    /// Shows the picture chosen for the character draft of the editor form `requester`: `Ok(None)`
    /// when the user chose no file, or why the file could not be used. Dropped once that form is
    /// no longer the open editor, so that it never reaches another character's draft.
    pub(crate) fn draft_picture_chosen(
        &mut self,
        requester: EntityId,
        chosen: Result<Option<Vec<u8>>, String>,
        cx: &mut Context<Self>,
    ) {
        let open = self
            .character_editor()
            .filter(|form| form.entity_id() == requester);
        if let Some(form) = open {
            form.update(cx, |form, cx| form.picture_chosen(chosen, cx));
        }
    }

    /// Records that the draft of the character `id` was stored, leaves for where the save was
    /// headed, and lists `entries` as the save left them with the cursor on the character.
    pub(crate) fn character_saved(
        &mut self,
        id: CharacterId,
        entries: LibraryEntries,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(then) = self.finish_save() else {
            return;
        };
        self.leave(then, window, cx);
        self.load(Ok(entries), cx);
        self.select_card(&PortraitId::Character(id), cx);
    }

    /// Keeps the editor open and says at its Name field why the name was refused, or at the foot
    /// of an editor that is not a character's.
    pub(crate) fn character_name_refused(
        &mut self,
        message: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.refuse_save(
            |form, window, cx| match form {
                EditorForm::Character(form) => {
                    form.update(cx, |form, cx| form.fail_name(message, window, cx));
                }
                other => other.fail(message, cx),
            },
            window,
            cx,
        );
    }

    /// Opens the menu of the card at `position` among the listed ones, at `at` in window
    /// coordinates, with the cursor moved onto it. Only characters have one.
    pub(super) fn open_card_menu(
        &mut self,
        position: usize,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_cursor(Some(position), cx);
        let Some(id) = self.character_at_cursor() else {
            return;
        };
        let library = cx.weak_entity();
        let edit = PopupMenuItem::new("Edit\u{2026}").on_click(move |_, _, cx| {
            library
                .update(cx, |library, cx| library.edit_character(id.clone(), cx))
                .ok();
        });
        self.card_menu
            .update(cx, |menu, cx| menu.open(at, vec![edit], window, cx));
    }

    /// Moves the cursor onto the card of `target`, when the filter lists it.
    fn select_card(&mut self, target: &PortraitId, cx: &mut Context<Self>) {
        if let Some(position) = self.grid.position_of(self.all_cards(), target) {
            self.set_cursor(Some(position), cx);
        }
    }

    pub(super) fn close_card_menu(&self, cx: &mut Context<Self>) {
        self.card_menu.update(cx, |menu, cx| menu.close(cx));
    }
}
