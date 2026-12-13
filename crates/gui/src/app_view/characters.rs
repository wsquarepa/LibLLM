//! The database work behind the Library's characters and personas: reading a card into the
//! editor, duplicating one, the picture chosen for its draft, storing the draft as a new or
//! changed card, and deleting a card.

use adamantine_app::characters::{self, RoleDraft};
use adamantine_core::character::CharacterId;
use adamantine_core::text::error_chain;
use gpui::{Context, Entity, EntityId};

use super::work::Read;
use super::{AppView, feedback};
use crate::library::{Arrival, CharacterRequest, Library};

impl AppView {
    pub(super) fn library_character_request(
        &mut self,
        library: &Entity<Library>,
        request: &CharacterRequest,
        cx: &mut Context<Self>,
    ) {
        match request {
            CharacterRequest::Edit(id) => {
                self.edit_character(library, id.clone(), Arrival::List, cx)
            }
            CharacterRequest::Duplicate(id) => self.duplicate_character(library, id.clone(), cx),
        }
    }

    /// Reads the card `id` and its picture and opens the editor on them, leaving for where `arrival` says.
    pub(super) fn edit_character(
        &mut self,
        library: &Entity<Library>,
        id: CharacterId,
        arrival: Arrival,
        cx: &mut Context<Self>,
    ) {
        let library = library.clone();
        let read = id.clone();
        self.read(
            Read::OpensNext,
            move |db| characters::to_edit(db, &read),
            move |view, loaded, window, cx| match loaded {
                Ok(RoleDraft {
                    document: card,
                    picture_png,
                }) => {
                    library.update(cx, |library, cx| {
                        library.open_character_editor(id, card, picture_png, arrival, window, cx);
                    });
                    view.reveal_library(&library, window, cx);
                }
                Err(error) => {
                    tracing::warn!(%id, error = %error_chain(error.as_ref()), "app_view.character_edit");
                    feedback::failure(
                        "Could not open the character",
                        format!("{error:#}"),
                        window,
                        cx,
                    );
                    view.abandon_hidden_library(&library, window, cx);
                }
            },
            cx,
        );
    }

    /// Reads the card `id` and its picture and opens the editor on an unsaved copy of them.
    fn duplicate_character(
        &mut self,
        library: &Entity<Library>,
        id: CharacterId,
        cx: &mut Context<Self>,
    ) {
        let library = library.clone();
        let source = id.clone();
        self.read(
            Read::OpensNext,
            move |db| characters::duplicate(db, &source),
            move |_, copy, window, cx| match copy {
                Ok(RoleDraft {
                    document: card,
                    picture_png,
                }) => {
                    library.update(cx, |library, cx| {
                        library.open_duplicate_editor(card, picture_png, window, cx);
                    })
                }
                Err(error) => {
                    tracing::warn!(%id, error = %error_chain(error.as_ref()), "app_view.character_duplicate");
                    feedback::failure(
                        "Could not duplicate the character",
                        format!("{error:#}"),
                        window,
                        cx,
                    );
                }
            },
            cx,
        );
    }

    /// Asks for a picture file and hands it to the draft of the editor form `requester` as PNG
    /// bytes, or says in that editor why it cannot be used.
    pub(super) fn choose_draft_picture(
        &mut self,
        library: &Entity<Library>,
        requester: EntityId,
        cx: &mut Context<Self>,
    ) {
        let library = library.downgrade();
        self.choose_picture(
            Read::DraftPicture(requester),
            move |_, chosen, _, cx| {
                let chosen = chosen.map_err(|error| {
                    tracing::warn!(error = %error_chain(error.as_ref()), "app_view.draft_picture");
                    format!("{error:#}")
                });
                library
                    .update(cx, |library, cx| {
                        library.draft_picture_chosen(requester, chosen, cx);
                    })
                    .ok();
            },
            cx,
        );
    }
}
