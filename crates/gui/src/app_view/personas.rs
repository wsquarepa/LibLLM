//! The database work behind the Library's personas: reading a persona into the editor, and
//! storing the draft. The picture chosen for a draft is the characters' own request.

use adamantine_app::characters::{self, RoleDraft};
use adamantine_core::persona::PersonaId;
use adamantine_core::text::error_chain;
use gpui::{Context, Entity};

use super::work::Read;
use super::{AppView, feedback};
use crate::library::{Arrival, Library, PersonaRequest};

impl AppView {
    pub(super) fn library_persona_request(
        &mut self,
        library: &Entity<Library>,
        request: &PersonaRequest,
        cx: &mut Context<Self>,
    ) {
        match request {
            PersonaRequest::Edit(id) => self.edit_persona(library, id.clone(), Arrival::List, cx),
            PersonaRequest::Duplicate(id) => self.duplicate_persona(library, id.clone(), cx),
        }
    }

    /// Reads the persona `id` with its picture and opens the editor on it, leaving for where
    /// `arrival` says.
    pub(super) fn edit_persona(
        &mut self,
        library: &Entity<Library>,
        id: PersonaId,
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
                    document: persona,
                    picture_png,
                }) => {
                    library.update(cx, |library, cx| {
                        library.open_persona_editor(id, persona, picture_png, arrival, window, cx);
                    });
                    view.reveal_library(&library, window, cx);
                }
                Err(error) => {
                    tracing::warn!(%id, error = %error_chain(error.as_ref()), "app_view.persona_edit");
                    feedback::failure(
                        "Could not open the persona",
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

    /// Reads the persona `id` and its picture and opens the editor on an unsaved copy of them.
    fn duplicate_persona(
        &mut self,
        library: &Entity<Library>,
        id: PersonaId,
        cx: &mut Context<Self>,
    ) {
        let library = library.clone();
        let source = id.clone();
        self.read(
            Read::OpensNext,
            move |db| characters::duplicate(db, &source),
            move |_, copy, window, cx| match copy {
                Ok(RoleDraft {
                    document: persona,
                    picture_png,
                }) => library.update(cx, |library, cx| {
                    library.open_persona_duplicate(persona, picture_png, window, cx);
                }),
                Err(error) => {
                    tracing::warn!(%id, error = %error_chain(error.as_ref()), "app_view.persona_duplicate");
                    feedback::failure(
                        "Could not duplicate the persona",
                        format!("{error:#}"),
                        window,
                        cx,
                    );
                }
            },
            cx,
        );
    }
}
