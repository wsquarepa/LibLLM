//! The database work behind the Library's personas: reading a persona into the editor, and
//! storing the draft. The picture chosen for a draft is the characters' own request.

use adamantine_app::characters::{self, PersonaDraft};
use adamantine_core::persona::PersonaId;
use adamantine_core::text::error_chain;
use gpui::{Context, Entity, Window};

use super::characters::{AfterSave, role_save_refused};
use super::worker::WorkSlot;
use super::{AppView, feedback};
use crate::library::{Arrival, Library, PersonaRequest, PersonaSave};

static PERSONA_WORK: WorkSlot<PersonaWork> = WorkSlot {
    running: |view| &mut view.persona_work,
    busy: "Another change to the personas is under way. Try again once it ends.",
};

/// A read or change of a stored persona, with the persona it is for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum PersonaWork {
    Edit(PersonaId),
    Duplicate(PersonaId),
    /// Overwriting the stored persona.
    Save(PersonaId),
    /// Storing a new persona.
    Create,
}

impl AppView {
    /// Whether a persona is being read or stored.
    #[doc(hidden)]
    pub fn personas_busy(&self) -> bool {
        self.persona_work.is_some()
    }

    pub(super) fn library_persona_request(
        &mut self,
        library: &Entity<Library>,
        request: &PersonaRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match request {
            PersonaRequest::Edit(id) => {
                self.edit_persona(library, id.clone(), Arrival::List, window, cx)
            }
            PersonaRequest::Duplicate(id) => {
                self.duplicate_persona(library, id.clone(), window, cx)
            }
            PersonaRequest::Save(draft) => {
                self.save_persona(library, (**draft).clone(), window, cx)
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
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let library = library.clone();
        let read = id.clone();
        self.request_work(
            &PERSONA_WORK,
            PersonaWork::Edit(id.clone()),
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
            window,
            cx,
        );
    }

    /// Reads the persona `id` and its picture and opens the editor on an unsaved copy of them.
    fn duplicate_persona(
        &mut self,
        library: &Entity<Library>,
        id: PersonaId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let library = library.clone();
        let source = id.clone();
        self.request_work(
            &PERSONA_WORK,
            PersonaWork::Duplicate(id.clone()),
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
            window,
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
        draft: PersonaSave,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let library = library.clone();
        let PersonaSave {
            id,
            persona,
            picture_png,
        } = draft;
        let asked = match &id {
            Some(id) => PersonaWork::Save(id.clone()),
            None => PersonaWork::Create,
        };
        let png = picture_png.clone();
        let saving = id.clone();
        self.request_work(
            &PERSONA_WORK,
            asked,
            move |db| -> anyhow::Result<_> {
                let stored = characters::save_persona(db, id, &persona, picture_png.as_deref())?;
                let picture_key = match picture_png {
                    Some(_) => characters::persona_picture_key(db, &stored),
                    None => Ok(None),
                };
                let entries = characters::list_library(db).map_err(anyhow::Error::new);
                Ok((
                    stored,
                    AfterSave {
                        picture_key,
                        entries,
                    },
                ))
            },
            move |view, saved, window, cx| match saved {
                Ok((id, after)) => view.role_saved(&library, id.into(), png, after, window, cx),
                Err(error) => role_save_refused(&library, saving.as_ref(), &error, window, cx),
            },
            window,
            cx,
        );
    }
}
