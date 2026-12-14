//! What character and persona cards share: the card's menu, opening the editor on a stored card, a
//! copy or a new one, and the picture chosen for a draft.

use adamantine_core::character::{CharacterCard, CharacterId};
use adamantine_core::persona::{PersonaFile, PersonaId};
use gpui::{Context, EntityId, Pixels, Point, Window};

use super::actions::{Act, Action};
use super::character_editor::CharacterEditor;
use super::draft_identity::RoleStart;
use super::editing::Arrival;
use super::grid::CardGridHost as _;
use super::persona_editor::PersonaEditor;
use super::request::ItemId;
use super::{Library, LibraryEvent};
use crate::portrait::PortraitId;

/// The stored card an editor is filled from.
#[derive(Clone)]
pub(crate) enum CardSource {
    Stored(PortraitId),
    /// The editor opens on an unsaved copy.
    CopyOf(PortraitId),
}

/// What the editor of a character or persona opens on.
pub(crate) enum CardStart {
    Character(Box<RoleStart<CharacterId>>),
    Persona(RoleStart<PersonaId>),
}

/// What can be done with `card`, in the order its menu lists it.
pub(super) fn card_actions(card: &PortraitId) -> Vec<Action> {
    let open = |act, source| Action::asks(act, LibraryEvent::OpenCard(source));
    vec![
        open(Act::Edit, CardSource::Stored(card.clone())),
        open(Act::Duplicate, CardSource::CopyOf(card.clone())),
        Action::deletes(ItemId::Card(card.clone())),
    ]
}

impl Library {
    /// Opens the editor on an empty new character, which nothing stores until it is saved.
    pub(crate) fn new_character(
        &mut self,
        arrival: Arrival,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let blank = RoleStart::blank(CharacterCard::default());
        self.open_card(CardStart::Character(Box::new(blank)), arrival, window, cx);
    }

    /// Opens the editor on an empty new persona, which nothing stores until it is saved.
    pub(super) fn new_persona(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let blank = RoleStart::blank(PersonaFile {
            name: String::new(),
            persona: String::new(),
        });
        self.open_card(CardStart::Persona(blank), Arrival::List, window, cx);
    }

    /// Opens the editor on `start` with the Name field ready. Finishing leads where `arrival` says:
    /// back to the list, or out of the Library. Does nothing while another editor or an import is
    /// open.
    pub(crate) fn open_card(
        &mut self,
        start: CardStart,
        arrival: Arrival,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match start {
            CardStart::Character(start) => self.open_editor(arrival, window, cx, |window, cx| {
                CharacterEditor::new(*start, window, cx)
            }),
            CardStart::Persona(start) => self.open_editor(arrival, window, cx, |window, cx| {
                PersonaEditor::new(start, window, cx)
            }),
        };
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
        let items = self.menu_items(cx);
        self.browser.open_menu(None, at, items, window, cx);
    }

    /// Moves the cursor onto the card of `target`, when the filter lists it.
    pub(crate) fn select_card(&mut self, target: &PortraitId, cx: &mut Context<Self>) {
        if let Some(position) = self.grid.position_of(self.all_cards(), target) {
            self.set_cursor(Some(position), cx);
        }
    }
}
