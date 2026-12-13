//! The database work behind the Library's characters and personas: reading a card into the
//! editor, duplicating one, the picture chosen for its draft, storing the draft as a new or
//! changed card, and deleting a card.

use adamantine_app::characters::{
    self, CharacterDuplicate, CharacterUsage, LibraryEntries, PersonaUsage, RoleId, RoleSaveError,
};
use adamantine_app::sessions_store::SessionStoreError;
use adamantine_core::character::CharacterId;
use adamantine_core::text::error_chain;
use gpui::{Context, Entity, EntityId, Window};

use super::library::{prompt_for_picture, read_picture_file};
use super::work::run_blocking;
use super::worker::WorkSlot;
use super::{AppView, feedback};
use crate::confirm::{self, Reported};
use crate::library::{Arrival, CharacterRequest, CharacterSave, Library};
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
    /// Reading what the confirmation of a deletion names.
    AskDelete(PortraitId),
    Delete(PortraitId),
}

/// What the deletion of a card of one kind says.
struct DeletionWords {
    /// The confirmation's title and danger button.
    verb: &'static str,
    /// The title of the failure to ask.
    failed: &'static str,
}

fn deletion_words(card: &PortraitId) -> DeletionWords {
    match card {
        PortraitId::Character(_) => DeletionWords {
            verb: "Delete character",
            failed: "Could not delete the character",
        },
        PortraitId::Persona(_) => DeletionWords {
            verb: "Delete persona",
            failed: "Could not delete the persona",
        },
    }
}

/// `N chat` or `N chats`.
fn chats(count: usize) -> String {
    match count {
        1 => "1 chat".to_owned(),
        count => format!("{count} chats"),
    }
}

/// The question that confirms deleting a character.
fn character_deletion_question(usage: &CharacterUsage) -> String {
    let mut question = format!(
        "Delete \"{}\"? The card and its picture are removed for good. Chats that used it keep \
         their messages.",
        usage.name
    );
    if usage.chats > 0 {
        question.push_str(&format!(" Used by {}.", chats(usage.chats)));
    }
    question
}

/// The question that confirms deleting a persona.
fn persona_deletion_question(usage: &PersonaUsage) -> String {
    let mut question = format!(
        "Delete \"{}\"? The persona and its picture are removed for good.",
        usage.name
    );
    match usage.chats {
        0 => {}
        1 => question.push_str(" Used by 1 chat; it continues without a persona."),
        count => question.push_str(&format!(
            " Used by {count} chats; they continue without a persona."
        )),
    }
    if usage.is_default {
        question.push_str(" It is also the default persona for new chats.");
    }
    question
}

/// What the editor says at its Name field about a save of a character or persona that refused
/// the name, or `None` when the save failed for another reason.
fn name_refusal<Id: RoleId + Send + Sync + 'static>(error: &anyhow::Error) -> Option<String> {
    match error.downcast_ref::<RoleSaveError<Id>>()? {
        RoleSaveError::NameRequired => Some("Name is required".to_owned()),
        RoleSaveError::NameTaken { name } => {
            Some(format!("A {} named {name} already exists", Id::KIND))
        }
        RoleSaveError::NotFound { .. }
        | RoleSaveError::Storage { .. }
        | RoleSaveError::NotStored { .. } => None,
    }
}

/// What a save of a character or persona reads once it has committed: the stored picture's
/// content key when the save stored a picture, and the Library as the save left them. Each read
/// fails on its own, not the save.
pub(super) struct AfterSave {
    pub(super) picture_key: Result<Option<String>, SessionStoreError>,
    pub(super) entries: anyhow::Result<LibraryEntries>,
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
            CharacterRequest::Edit(id) => {
                self.edit_character(library, id.clone(), Arrival::List, window, cx)
            }
            CharacterRequest::Duplicate(id) => {
                self.duplicate_character(library, id.clone(), window, cx)
            }
            CharacterRequest::Save(draft) => {
                self.save_character(library, (**draft).clone(), window, cx)
            }
        }
    }

    /// Reads the card `id` and opens the editor on it, leaving for where `arrival` says.
    pub(super) fn edit_character(
        &mut self,
        library: &Entity<Library>,
        id: CharacterId,
        arrival: Arrival,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let library = library.clone();
        let read = id.clone();
        self.request_work(
            &CHARACTER_WORK,
            CharacterWork::Edit(id.clone()),
            move |db| characters::character_to_edit(db, &read),
            move |view, loaded, window, cx| match loaded {
                Ok(card) => {
                    library.update(cx, |library, cx| {
                        library.open_character_editor(id, card, arrival, window, cx);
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
                    view.abandon_hidden_library(&library);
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
    pub(super) fn choose_draft_picture(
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
                let stored = characters::save_character(db, id, &card, picture_png.as_deref())?;
                let picture_key = match picture_png {
                    Some(_) => characters::character_picture_key(db, &stored),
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

    /// Shows a committed save of the character or persona `card`, whose draft held the picture
    /// `png` when it stored one: the Library shows the picture and lists the cards as the save
    /// left them, with the cursor on `card`, and the sidebar its sessions, which a rename names
    /// anew. A read after the save that fails is logged, and the list says why it is missing.
    pub(super) fn role_saved(
        &mut self,
        library: &Entity<Library>,
        card: PortraitId,
        png: Option<Vec<u8>>,
        after: AfterSave,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let AfterSave {
            picture_key,
            entries,
        } = after;
        let picture_key = picture_key.unwrap_or_else(|error| {
            tracing::warn!(?card, error = %error_chain(&error), "app_view.role_picture_key");
            None
        });
        if let Err(error) = &entries {
            tracing::warn!(?card, error = %error_chain(error.as_ref()), "app_view.role_relist");
        }
        if let (Some(key), Some(png)) = (picture_key, png) {
            let picture = self.portraits.get_or_load(&key, || Ok(Some(png)));
            let target = card.clone();
            library.update(cx, |library, cx| {
                library.show_changed_picture(target, picture, cx);
            });
        }
        self.relist_new_chat(&entries, window, cx);
        library.update(cx, |library, cx| {
            library.role_saved(card, entries, window, cx);
        });
        self.relist_sessions(cx);
    }

    /// Asks before deleting the character or persona `card`, naming the chats that use it.
    pub(super) fn confirm_card_deletion(
        &mut self,
        library: &Entity<Library>,
        card: PortraitId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let library = library.clone();
        let config_path = adamantine_config::config_path();
        let read = card.clone();
        self.request_work(
            &CHARACTER_WORK,
            CharacterWork::AskDelete(card.clone()),
            move |db| -> anyhow::Result<String> {
                Ok(match &read {
                    PortraitId::Character(id) => {
                        character_deletion_question(&characters::character_usage(db, id)?)
                    }
                    PortraitId::Persona(id) => {
                        persona_deletion_question(&characters::persona_usage(db, &config_path, id)?)
                    }
                })
            },
            move |_, asked, window, cx| match asked {
                Ok(question) => {
                    let this = cx.weak_entity();
                    let verb = deletion_words(&card).verb;
                    confirm::destructive_reported(
                        verb,
                        question,
                        verb,
                        window,
                        cx,
                        move |reported, window, cx| {
                            this.update(cx, |view, cx| {
                                view.delete_card(&library, card.clone(), reported, window, cx);
                            })
                            .ok();
                        },
                    );
                }
                Err(error) => {
                    tracing::warn!(error = %error_chain(error.as_ref()), "app_view.card_delete");
                    let failed = deletion_words(&card).failed;
                    feedback::failure(failed, format!("{error:#}"), window, cx);
                }
            },
            window,
            cx,
        );
    }

    /// Deletes `card` and answers the confirmation: it closes, or says in place why the card
    /// could not be deleted. The Library then lists the cards the deletion left, and the
    /// sidebar its sessions, whose open chat shows what became of its character or persona. A
    /// default persona the deletion cleared from `config.toml` is cleared from the config
    /// Settings shows too.
    fn delete_card(
        &mut self,
        library: &Entity<Library>,
        card: PortraitId,
        reported: Reported,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.character_work.is_some() {
            reported.refuse(CHARACTER_WORK.busy, window, cx);
            return;
        }
        let library = library.clone();
        let config_path = adamantine_config::config_path();
        let deleted = card.clone();
        self.request_work(
            &CHARACTER_WORK,
            CharacterWork::Delete(card),
            move |db| -> anyhow::Result<_> {
                // Whether the deletion cleared the default persona in `config.toml`.
                let outcome: anyhow::Result<bool> = match &deleted {
                    PortraitId::Character(id) => characters::delete_character(db, id)
                        .map(|_| false)
                        .map_err(anyhow::Error::new),
                    PortraitId::Persona(id) => characters::delete_persona(db, &config_path, id)
                        .map(|deletion| deletion.default_cleared)
                        .map_err(anyhow::Error::new),
                };
                Ok((outcome, characters::list_library(db).map_err(anyhow::Error::new)))
            },
            move |view, done, window, cx| {
                let failure = match done {
                    Ok((outcome, entries)) => {
                        view.relist_new_chat(&entries, window, cx);
                        library.update(cx, |library, cx| library.card_deleted(entries, cx));
                        view.relist_sessions(cx);
                        match outcome {
                            Ok(default_cleared) => {
                                if default_cleared {
                                    view.saved_config.default_persona = None;
                                }
                                None
                            }
                            Err(error) => Some(error),
                        }
                    }
                    Err(error) => Some(error),
                };
                match failure {
                    None => {
                        reported.finish(window, cx);
                        // Closing the confirmation gives the focus back to the grid, which
                        // neither an emptied kind nor the card details view draws.
                        library.update(cx, |library, cx| library.close_detail_view(window, cx));
                    }
                    Some(error) => {
                        tracing::warn!(error = %error_chain(error.as_ref()), "app_view.card_delete");
                        reported.fail(format!("{error:#}"), window, cx);
                    }
                }
            },
            window,
            cx,
        );
    }
}

/// Says in the open editor why a save of the character or persona `saving`, or of a new one when
/// it is `None`, failed: at its Name field for a refused name, else at its foot.
pub(super) fn role_save_refused<Id: RoleId + Send + Sync + 'static>(
    library: &Entity<Library>,
    saving: Option<&Id>,
    error: &anyhow::Error,
    window: &mut Window,
    cx: &mut gpui::App,
) {
    tracing::warn!(
        kind = %Id::KIND,
        id = ?saving,
        error = %error_chain(error.as_ref()),
        "app_view.role_save"
    );
    library.update(cx, |library, cx| match name_refusal::<Id>(error) {
        Some(message) => library.role_name_refused(message, window, cx),
        None => library.draft_save_failed(format!("{error:#}"), window, cx),
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_character_question_names_its_chats_only_when_it_has_some() {
        let usage = |chats| CharacterUsage {
            name: "Ada".to_owned(),
            chats,
        };
        let base = "Delete \"Ada\"? The card and its picture are removed for good. Chats that \
                    used it keep their messages.";
        assert_eq!(character_deletion_question(&usage(0)), base);
        assert_eq!(
            character_deletion_question(&usage(1)),
            format!("{base} Used by 1 chat.")
        );
        assert_eq!(
            character_deletion_question(&usage(3)),
            format!("{base} Used by 3 chats.")
        );
    }

    #[test]
    fn a_persona_question_names_its_chats_and_whether_it_is_the_default() {
        let usage = |chats, is_default| PersonaUsage {
            name: "Charles".to_owned(),
            chats,
            is_default,
        };
        let base = "Delete \"Charles\"? The persona and its picture are removed for good.";
        assert_eq!(persona_deletion_question(&usage(0, false)), base);
        assert_eq!(
            persona_deletion_question(&usage(2, false)),
            format!("{base} Used by 2 chats; they continue without a persona.")
        );
        assert_eq!(
            persona_deletion_question(&usage(1, true)),
            format!(
                "{base} Used by 1 chat; it continues without a persona. It is also the default \
                 persona for new chats."
            )
        );
    }
}
