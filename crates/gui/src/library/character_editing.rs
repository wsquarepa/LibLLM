//! Opening the character editor, on a stored card from the details, the card's menu or F2, or on
//! a new or duplicated one that only a save stores.

use adamantine_core::character::{CharacterCard, CharacterId};
use gpui::{AppContext as _, Context, Window};

use super::character_editor::{CharacterDraft, CharacterEditor};
use super::draft_identity::{StartingPicture, shown_picture};
use super::editing::EditorForm;
use super::{Arrival, CharacterRequest, Kind, Library, LibraryEvent};
use crate::portrait::PortraitId;

impl Library {
    /// Asks for the stored card `id` to be read and opened in the editor.
    pub(super) fn edit_character(&mut self, id: CharacterId, cx: &mut Context<Self>) {
        if self.editor.is_none() {
            cx.emit(LibraryEvent::Character(CharacterRequest::Edit(id)));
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

    /// Opens the editor on the stored card `id`, which reads as `card`, with the Name field
    /// ready. Finishing leads where `arrival` says: back to the list, or out of the Library.
    /// Does nothing while another editor or an import is open.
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
}
