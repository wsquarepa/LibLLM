//! The database work behind the Library's characters: reading a card into the editor, the
//! picture chosen for its draft, and storing the draft.

use adamantine_app::characters::{self, CharacterDuplicate, CharacterSaveError};
use adamantine_core::character::CharacterId;
use adamantine_core::text::error_chain;
use gpui::{Context, Entity, EntityId, Window};

use super::library::{prompt_for_picture, read_picture_file};
use super::worker::{WorkSlot, run_blocking};
use super::{AppView, feedback};
use crate::library::{CharacterRequest, CharacterSave, Library};
use crate::portrait::PortraitId;

static CHARACTER_WORK: WorkSlot<CharacterWork> = WorkSlot {
    running: |view| &mut view.character_work,
    busy: "Another change to the characters is under way. Try again once it ends.",
};

/// A read or change of a stored character, with the card it is for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum CharacterWork {
    Edit(CharacterId),
    Duplicate(CharacterId),
    /// Overwriting the stored card.
    Save(CharacterId),
    /// Storing a new card.
    Create,
}

/// What the editor says at its Name field about a save that refused the name, or `None` when
/// the save failed for another reason.
fn name_refusal(error: &anyhow::Error) -> Option<String> {
    match error.downcast_ref::<CharacterSaveError>()? {
        CharacterSaveError::NameRequired => Some("Name is required".to_owned()),
        CharacterSaveError::NameTaken { name } => {
            Some(format!("A character named {name} already exists"))
        }
        CharacterSaveError::NotFound { .. }
        | CharacterSaveError::Storage { .. }
        | CharacterSaveError::NotStored { .. } => None,
    }
}

impl AppView {
    /// Whether a character is being read or stored.
    #[doc(hidden)]
    pub fn characters_busy(&self) -> bool {
        self.character_work.is_some()
    }

    pub(super) fn library_character_request(
        &mut self,
        library: &Entity<Library>,
        request: &CharacterRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match request {
            CharacterRequest::Edit(id) => self.edit_character(library, id.clone(), window, cx),
            CharacterRequest::Duplicate(id) => {
                self.duplicate_character(library, id.clone(), window, cx)
            }
            CharacterRequest::ChoosePicture(requester) => {
                self.choose_draft_picture(library, *requester, window, cx)
            }
            CharacterRequest::Save(draft) => {
                self.save_character(library, (**draft).clone(), window, cx)
            }
        }
    }

    /// Reads the card `id` and opens the editor on it.
    fn edit_character(
        &mut self,
        library: &Entity<Library>,
        id: CharacterId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let library = library.clone();
        let read = id.clone();
        self.request_work(
            &CHARACTER_WORK,
            CharacterWork::Edit(id.clone()),
            move |db| db.load_character(&read),
            move |_, loaded, window, cx| match loaded {
                Ok(card) => library.update(cx, |library, cx| {
                    library.open_character_editor(id, card, window, cx);
                }),
                Err(error) => {
                    tracing::warn!(%id, error = %error_chain(error.as_ref()), "app_view.character_edit");
                    feedback::failure(
                        "Could not open the character",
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

    /// Reads the card `id` and its picture and opens the editor on an unsaved copy of them.
    fn duplicate_character(
        &mut self,
        library: &Entity<Library>,
        id: CharacterId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let library = library.clone();
        let source = id.clone();
        self.request_work(
            &CHARACTER_WORK,
            CharacterWork::Duplicate(id.clone()),
            move |db| characters::duplicate_character(db, &source),
            move |_, copy, window, cx| match copy {
                Ok(CharacterDuplicate { card, picture_png }) => {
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
            window,
            cx,
        );
    }

    /// Asks for a picture file and hands it to the draft of the editor form `requester` as PNG
    /// bytes, or says in that editor why it cannot be used.
    fn choose_draft_picture(
        &mut self,
        library: &Entity<Library>,
        requester: EntityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let choosing = prompt_for_picture(cx);
        let library = library.downgrade();
        cx.spawn_in(window, async move |this, cx| {
            let chosen = match choosing.await {
                Ok(Some(file)) => {
                    let Ok(reading) = this.update(cx, |_, cx| {
                        run_blocking(cx, move || read_picture_file(&file))
                    }) else {
                        return;
                    };
                    reading.await.map(Some)
                }
                Ok(None) => Ok(None),
                Err(error) => Err(error),
            };
            let chosen = chosen.map_err(|error| {
                tracing::warn!(error = %error_chain(error.as_ref()), "app_view.draft_picture");
                format!("{error:#}")
            });
            library
                .update(cx, |library, cx| {
                    library.draft_picture_chosen(requester, chosen, cx);
                })
                .ok();
        })
        .detach();
    }

    /// Stores the draft: over its stored card, or as a new one when it has none. The Library then
    /// lists the characters as the save left them, with the cursor on the character, and the
    /// sidebar its sessions, which a rename names anew. A refused name is shown at the editor's
    /// Name field, and the editor stays open.
    fn save_character(
        &mut self,
        library: &Entity<Library>,
        draft: CharacterSave,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let library = library.clone();
        let CharacterSave {
            id,
            card,
            picture_png,
        } = draft;
        let asked = match &id {
            Some(id) => CharacterWork::Save(id.clone()),
            None => CharacterWork::Create,
        };
        let png = picture_png.clone();
        let saving = id.clone();
        self.request_work(
            &CHARACTER_WORK,
            asked,
            move |db| -> anyhow::Result<_> {
                let stored = match id {
                    Some(id) => {
                        characters::update_character(db, &id, &card, picture_png.as_deref())?;
                        id
                    }
                    None => characters::create_character(db, &card, picture_png.as_deref())?,
                };
                let picture_key = match picture_png {
                    Some(_) => characters::character_picture_key(db, &stored)?,
                    None => None,
                };
                Ok((stored, characters::list_library(db)?, picture_key))
            },
            move |view, saved, window, cx| match saved {
                Ok((id, entries, picture_key)) => {
                    if let (Some(key), Some(png)) = (picture_key, png) {
                        let picture = view.portraits.get_or_load(&key, || Ok(Some(png)));
                        let target = PortraitId::Character(id.clone());
                        library.update(cx, |library, cx| {
                            library.show_changed_picture(target, picture, cx);
                        });
                    }
                    library.update(cx, |library, cx| {
                        library.character_saved(id, entries, window, cx);
                    });
                    view.relist_sessions(cx);
                }
                Err(error) => {
                    tracing::warn!(id = ?saving, error = %error_chain(error.as_ref()), "app_view.character_save");
                    library.update(cx, |library, cx| match name_refusal(&error) {
                        Some(message) => library.character_name_refused(message, window, cx),
                        None => library.draft_save_failed(format!("{error:#}"), window, cx),
                    });
                }
            },
            window,
            cx,
        );
    }
}
