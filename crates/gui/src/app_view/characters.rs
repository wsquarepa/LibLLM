//! The work behind the editors of the Library's characters and personas: the card one opens on, and
//! the picture chosen for its draft.

use adamantine_app::characters;
use adamantine_app::sessions_store::SessionStoreError;
use adamantine_core::text::error_chain;
use adamantine_storage::db::Database;
use gpui::{Context, Entity, EntityId};

use super::AppView;
use super::work::Read;
use crate::library::Library;
use crate::library::cards::{CardSource, CardStart};
use crate::library::draft_identity::RoleStart;
use crate::library::editing::Arrival;
use crate::portrait::PortraitId;

fn read_card(db: &Database, source: &CardSource) -> Result<CardStart, SessionStoreError> {
    Ok(match source {
        CardSource::Stored(PortraitId::Character(id)) => {
            let start = RoleStart::stored(id.clone(), characters::to_edit(db, id)?);
            CardStart::Character(Box::new(start))
        }
        CardSource::Stored(PortraitId::Persona(id)) => {
            CardStart::Persona(RoleStart::stored(id.clone(), characters::to_edit(db, id)?))
        }
        CardSource::CopyOf(PortraitId::Character(id)) => {
            let start = RoleStart::copy(characters::duplicate(db, id)?);
            CardStart::Character(Box::new(start))
        }
        CardSource::CopyOf(PortraitId::Persona(id)) => {
            CardStart::Persona(RoleStart::copy(characters::duplicate(db, id)?))
        }
    })
}

impl AppView {
    /// Opens the Library at the editor of `source`, read with its picture, leaving for where
    /// `arrival` says.
    pub(super) fn open_card(
        &mut self,
        source: CardSource,
        arrival: Arrival,
        cx: &mut Context<Self>,
    ) {
        let failed = match &source {
            CardSource::Stored(PortraitId::Character(_)) => "Could not open the character",
            CardSource::Stored(PortraitId::Persona(_)) => "Could not open the persona",
            CardSource::CopyOf(PortraitId::Character(_)) => "Could not duplicate the character",
            CardSource::CopyOf(PortraitId::Persona(_)) => "Could not duplicate the persona",
        };
        self.open_library_on(
            failed,
            move |db| read_card(db, &source),
            move |library, start, window, cx| library.open_card(start, arrival, window, cx),
            cx,
        );
    }

    /// Opens the Library at the editor of a new character.
    pub(super) fn open_new_character(&mut self, cx: &mut Context<Self>) {
        self.open_library(
            |library, window, cx| library.new_character(Arrival::Outside, window, cx),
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
