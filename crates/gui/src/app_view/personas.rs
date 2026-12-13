//! The database work behind the Library's personas: reading a persona into the editor, and
//! storing the draft. The picture chosen for a draft is the characters' own request.

use adamantine_app::characters::{self, PersonaDraft};
use adamantine_core::persona::PersonaId;
use adamantine_core::text::error_chain;
use gpui::{Context, Entity};

use super::characters::{AfterSave, CardWrite, SavedPicture, role_save_refused};
use super::work::Read;
use super::{AppView, feedback};
use crate::library::{Arrival, EditorId, Library, PersonaRequest, PersonaSave};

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
            PersonaRequest::Save(editor, draft) => {
                self.save_persona(library, *editor, (**draft).clone(), cx);
            }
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
            Read::NextCard,
            move |db| characters::persona_to_edit(db, &read),
            move |view, loaded, window, cx| match loaded {
                Ok(PersonaDraft {
                    persona,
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
                    view.abandon_hidden_library(&library);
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
            Read::NextCard,
            move |db| characters::duplicate_persona(db, &source),
            move |_, copy, window, cx| match copy {
                Ok(PersonaDraft {
                    persona,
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

    /// Stores the draft: over its stored persona, or as a new one when it has none. The Library
    /// then lists the personas as the save left them, with the cursor on the persona, and the
    /// sidebar its sessions and the chips their choices. A refused name is shown at the editor's
    /// Name field, and the editor stays open.
    fn save_persona(
        &mut self,
        library: &Entity<Library>,
        editor: EditorId,
        draft: PersonaSave,
        cx: &mut Context<Self>,
    ) {
        let library = library.clone();
        let asked = CardWrite::SavePersona(editor, draft.clone());
        let PersonaSave {
            id,
            persona,
            picture_png,
        } = draft;
        let saving = id.clone();
        if let (Some(id), Some(_)) = (&id, &picture_png) {
            self.drop_picture_change(&library, id.clone().into(), cx);
        }
        self.write(
            asked,
            move |db| -> anyhow::Result<_> {
                let stored = characters::save_persona(db, id, &persona, picture_png.as_deref())?;
                let picture = picture_png.map(|png| SavedPicture {
                    png,
                    key: characters::persona_picture_key(db, &stored),
                });
                let entries = characters::list_library(db).map_err(anyhow::Error::new);
                Ok((stored, AfterSave { picture, entries }))
            },
            move |view, saved, window, cx| match saved {
                Ok((id, after)) => view.role_saved(&library, editor, id.into(), after, window, cx),
                Err(error) => {
                    role_save_refused(&library, editor, saving.as_ref(), &error, window, cx)
                }
            },
            cx,
        );
    }
}
