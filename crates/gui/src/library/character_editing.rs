//! Opening the character editor, on a stored card from the details, the card's menu or F2, or on
//! a new or duplicated one that only a save stores, and what its Save leads to; and the card's
//! menu itself. The card menu and the cursor's Edit and Duplicate serve personas too, by handing
//! them to their own editor, and the menu's Delete serves both kinds.

use adamantine_app::characters::LibraryEntries;
use adamantine_core::character::{CharacterCard, CharacterId};
use gpui::{AppContext as _, Context, EntityId, Pixels, Point, Window};
use gpui_component::menu::PopupMenuItem;

use super::character_editor::{CharacterDraft, CharacterEditor};
use super::draft_identity::{StartingPicture, shown_picture};
use super::editing::EditorForm;
use super::{Arrival, CardGridHost as _, CharacterRequest, Kind, Library, LibraryEvent};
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

    /// Asks for the stored card `id` to be read and opened in the editor.
    pub(super) fn edit_character(&mut self, id: CharacterId, cx: &mut Context<Self>) {
        if self.editor.is_none() {
            cx.emit(LibraryEvent::Character(CharacterRequest::Edit(id)));
        }
    }

    /// Opens the editor on the card at the cursor, as F2 asks.
    pub(super) fn edit_card_at_cursor(&mut self, cx: &mut Context<Self>) {
        if let Some(target) = self.card_at_cursor() {
            self.edit_card(target, cx);
        }
    }

    /// Opens the editor on an empty new character, which nothing stores until it is saved.
    pub(super) fn new_character(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_new_character(Arrival::List, window, cx);
    }

    /// Opens the editor on an empty new character, which nothing stores until it is saved.
    /// Finishing leads where `arrival` says. Does nothing while another editor or an import is
    /// open.
    pub(crate) fn open_new_character(
        &mut self,
        arrival: Arrival,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let blank = CharacterDraft {
            id: None,
            card: CharacterCard::default(),
            picture: None,
        };
        self.open_character_draft(blank, arrival, window, cx);
    }

    /// Asks for a copy of the stored card `id` to be read and opened in the editor.
    pub(super) fn duplicate_character(&mut self, id: CharacterId, cx: &mut Context<Self>) {
        if !self.holds_editor_or_import() {
            cx.emit(LibraryEvent::Character(CharacterRequest::Duplicate(id)));
        }
    }

    /// Opens the editor on a copy of the card at the cursor, as Ctrl/Cmd+D asks.
    pub(super) fn duplicate_card_at_cursor(&mut self, cx: &mut Context<Self>) {
        if let Some(target) = self.card_at_cursor() {
            self.duplicate_card(target, cx);
        }
    }

    /// Opens the editor on the stored card `id`, which reads as `card`, with the Name field
    /// ready. Finishing leads where `arrival` says: back to the list, or out of the Library.
    /// Does nothing while another editor is open.
    pub(crate) fn open_character_editor(
        &mut self,
        id: CharacterId,
        card: CharacterCard,
        arrival: Arrival,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let picture = self.picture(&PortraitId::Character(id.clone())).cloned();
        let draft = CharacterDraft {
            id: Some(id),
            card,
            picture: picture.map(StartingPicture::Stored),
        };
        self.open_character_draft(draft, arrival, window, cx);
    }

    /// Opens the editor on a copy `card` of a character, with its PNG `picture_png`, which
    /// nothing stores until it is saved. Does nothing while another editor or an import is open.
    pub(crate) fn open_duplicate_editor(
        &mut self,
        card: CharacterCard,
        picture_png: Option<Vec<u8>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let draft = CharacterDraft {
            id: None,
            card,
            picture: picture_png.map(|png| StartingPicture::Unstored(shown_picture(png))),
        };
        self.open_character_draft(draft, Arrival::List, window, cx);
    }

    fn open_character_draft(
        &mut self,
        draft: CharacterDraft,
        arrival: Arrival,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.holds_editor_or_import() {
            return;
        }
        self.switch_kind(Kind::Character, window, cx);
        self.close_card_menu(cx);
        let form = cx.new(|cx| CharacterEditor::new(draft, window, cx));
        let subscription = self.subscribe_to_form(&form, window, cx);
        self.open_editor(
            EditorForm::Character(form),
            arrival,
            None,
            subscription,
            window,
            cx,
        );
    }

    /// Shows the picture chosen for the character or persona draft of the editor form `requester`: `Ok(None)`
    /// when the user chose no file, or why the file could not be used. Dropped once that form is
    /// no longer the open editor, so that it never reaches another draft.
    pub(crate) fn draft_picture_chosen(
        &mut self,
        requester: EntityId,
        chosen: Result<Option<Vec<u8>>, String>,
        cx: &mut Context<Self>,
    ) {
        if let Some(form) = self
            .character_editor()
            .filter(|form| form.entity_id() == requester)
        {
            form.update(cx, |form, cx| form.picture_chosen(chosen, cx));
        } else if let Some(form) = self
            .persona_editor()
            .filter(|form| form.entity_id() == requester)
        {
            form.update(cx, |form, cx| form.picture_chosen(chosen, cx));
        }
    }

    /// Records that the draft was stored as the character or persona `card`, leaves for where
    /// the save was headed, and lists `entries` as the save left them with the cursor on the card,
    /// or says why they could not be read after the save.
    pub(crate) fn role_saved(
        &mut self,
        card: PortraitId,
        entries: anyhow::Result<LibraryEntries>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(then) = self.finish_save() else {
            return;
        };
        self.leave(then, window, cx);
        self.load(entries, cx);
        self.select_card(&card, cx);
    }

    /// Keeps the editor open and says at its Name field why the name was refused, or at the foot
    /// of an editor that is neither a character's nor a persona's.
    pub(crate) fn role_name_refused(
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
                EditorForm::Persona(form) => {
                    form.update(cx, |form, cx| form.fail_name(message, window, cx));
                }
                other => other.fail(message, cx),
            },
            window,
            cx,
        );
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
    pub(super) fn select_card(&mut self, target: &PortraitId, cx: &mut Context<Self>) {
        if let Some(position) = self.grid.position_of(self.all_cards(), target) {
            self.set_cursor(Some(position), cx);
        }
    }

    pub(super) fn close_card_menu(&self, cx: &mut Context<Self>) {
        self.card_menu.update(cx, |menu, cx| menu.close(cx));
    }
}
