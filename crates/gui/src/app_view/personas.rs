//! The database work behind the Library's personas: reading a persona into the editor, and
//! storing the draft. The picture chosen for a draft is the characters' own request.

use adamantine_app::characters::{self, PersonaDuplicate, PersonaSaveError};
use adamantine_core::persona::{PersonaFile, PersonaId};
use adamantine_core::text::error_chain;
use gpui::{Context, Entity, Window};

use super::worker::WorkSlot;
use super::{AppView, feedback};
use crate::library::{Arrival, Library, PersonaRequest, PersonaSave};
use crate::portrait::PortraitId;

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

/// What the editor says at its Name field about a save that refused the name, or `None` when
/// the save failed for another reason.
fn name_refusal(error: &anyhow::Error) -> Option<String> {
    match error.downcast_ref::<PersonaSaveError>()? {
        PersonaSaveError::NameRequired => Some("Name is required".to_owned()),
        PersonaSaveError::NameTaken { name } => {
            Some(format!("A persona named {name} already exists"))
        }
        PersonaSaveError::NotFound { .. }
        | PersonaSaveError::Storage { .. }
        | PersonaSaveError::NotStored { .. } => None,
    }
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
                self.edit_persona(library, id.clone(), Arrival::FromList, window, cx)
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
            move |db| -> anyhow::Result<_> {
                Ok((db.load_persona(&read)?, db.load_persona_picture(&read)?))
            },
            move |_, loaded, window, cx| match loaded {
                Ok((persona, picture_png)) => library.update(cx, |library, cx| {
                    library.open_persona_editor(id, persona, picture_png, arrival, window, cx);
                }),
                Err(error) => {
                    tracing::warn!(%id, error = %error_chain(error.as_ref()), "app_view.persona_edit");
                    feedback::failure(
                        "Could not open the persona",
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
                Ok(PersonaDuplicate {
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
                let stored = store_persona(db, id, &persona, picture_png.as_deref())?;
                let picture_key = match picture_png {
                    Some(_) => characters::persona_picture_key(db, &stored)?,
                    None => None,
                };
                Ok((stored, characters::list_library(db)?, picture_key))
            },
            move |view, saved, window, cx| match saved {
                Ok((id, entries, picture_key)) => {
                    if let (Some(key), Some(png)) = (picture_key, png) {
                        let picture = view.portraits.get_or_load(&key, || Ok(Some(png)));
                        let target = PortraitId::Persona(id.clone());
                        library.update(cx, |library, cx| {
                            library.show_changed_picture(target, picture, cx);
                        });
                    }
                    library.update(cx, |library, cx| {
                        library.persona_saved(id, entries, window, cx);
                    });
                    view.relist_sessions(cx);
                }
                Err(error) => {
                    tracing::warn!(id = ?saving, error = %error_chain(error.as_ref()), "app_view.persona_save");
                    library.update(cx, |library, cx| match name_refusal(&error) {
                        Some(message) => library.persona_name_refused(message, window, cx),
                        None => library.draft_save_failed(format!("{error:#}"), window, cx),
                    });
                }
            },
            window,
            cx,
        );
    }
}

/// Overwrites the stored persona `id`, or stores `persona` as a new one when there is none.
fn store_persona(
    db: &adamantine_storage::db::Database,
    id: Option<PersonaId>,
    persona: &PersonaFile,
    picture_png: Option<&[u8]>,
) -> Result<PersonaId, PersonaSaveError> {
    match id {
        Some(id) => {
            characters::update_persona(db, &id, persona, picture_png)?;
            Ok(id)
        }
        None => characters::create_persona(db, persona, picture_png),
    }
}
