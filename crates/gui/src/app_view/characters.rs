//! The database work behind the Library's characters and personas: reading a card into the
//! editor, duplicating one, the picture chosen for its draft, storing the draft as a new or
//! changed card, and deleting a card.

use adamantine_app::characters::{
    self, CharacterUsage, LibraryEntries, PersonaUsage, RoleDraft, RoleId, RoleSaveError, SavedRole,
};
use adamantine_core::character::CharacterId;
use adamantine_core::text::error_chain;
use adamantine_storage::db::StoredPicture;
use gpui::{Context, Entity, EntityId, Window};

use super::library::refusal;
use super::work::Read;
use super::{AppView, feedback};
use crate::confirm::{self, Reported};
use crate::library::{
    Arrival, BadName, CharacterEditor, CharacterRequest, CharacterSave, EditorId, Library,
    LibraryEditor, PersonaSave, Refusal, RoleSave,
};
use crate::portrait::PortraitId;

/// A change to the stored characters and personas, with everything it stores.
#[derive(PartialEq)]
pub(super) enum CardWrite {
    SaveCharacter(EditorId, Box<CharacterSave>),
    SavePersona(EditorId, PersonaSave),
    /// Store this PNG.
    ChangePicture(PortraitId, Vec<u8>),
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

/// What the editor says about a save of a character or persona that failed with `error`.
fn role_refusal<Id: RoleId + Send + Sync + 'static>(error: &anyhow::Error) -> Refusal {
    match error.downcast_ref::<RoleSaveError<Id>>() {
        Some(RoleSaveError::NameRequired) => {
            Refusal::Name(BadName::Missing, "Name is required".to_owned())
        }
        Some(RoleSaveError::NameTaken { name }) => {
            let reason = format!("A {} named {name} already exists", Id::KIND);
            Refusal::Name(BadName::Taken, reason)
        }
        Some(
            RoleSaveError::NotFound { .. }
            | RoleSaveError::Storage { .. }
            | RoleSaveError::NotStored { .. },
        )
        | None => refusal(error),
    }
}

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
            CharacterRequest::Save(editor, draft) => {
                self.save_character(library, *editor, (**draft).clone(), cx);
            }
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
            Read::NextCard,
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
            Read::NextCard,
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

    /// Stores the draft: over its stored card, or as a new one when it has none. The Library then
    /// lists the characters as the save left them, with the cursor on the character, and the
    /// sidebar its sessions, which a rename names anew. A refused name is shown at the editor's
    /// Name field, and the editor stays open.
    fn save_character(
        &mut self,
        library: &Entity<Library>,
        editor: EditorId,
        draft: CharacterSave,
        cx: &mut Context<Self>,
    ) {
        let asked = CardWrite::SaveCharacter(editor, Box::new(draft.clone()));
        self.save_role::<CharacterEditor, _>(library, editor, asked, draft, cx);
    }

    /// Stores `save` and answers the `editor` that asked for it. The Library shows the picture the
    /// save stored and lists the cards as it left them, with the cursor on the card. `asked` is the
    /// write as the queue compares it.
    pub(super) fn save_role<E, Id>(
        &mut self,
        library: &Entity<Library>,
        editor: EditorId,
        asked: CardWrite,
        save: RoleSave<Id>,
        cx: &mut Context<Self>,
    ) where
        E: LibraryEditor<Stored = RoleSave<Id>>,
        Id: RoleId + Into<PortraitId> + Send + Sync + 'static,
        Id::Document: Clone + Send + 'static,
    {
        let library = library.clone();
        let RoleSave {
            id,
            document,
            picture_png,
        } = save.clone();
        if let (Some(id), Some(_)) = (&id, &picture_png) {
            self.drop_picture_change(&library, id.clone().into(), cx);
        }
        self.write(
            asked,
            move |db| -> anyhow::Result<_> {
                let saved = characters::save(db, id, &document, picture_png)?;
                let entries = characters::list_library(db).map_err(anyhow::Error::new);
                Ok((saved, entries))
            },
            move |view, saved, window, cx| match saved {
                Ok((SavedRole { id, picture }, entries)) => {
                    let card = id.clone().into();
                    view.show_saved_role(&library, &card, picture, entries, window, cx);
                    let stored = RoleSave {
                        id: Some(id),
                        ..save
                    };
                    library.update(cx, |library, cx| {
                        library.saved::<E>(
                            editor,
                            stored,
                            |library, _, cx| library.select_card(&card, cx),
                            window,
                            cx,
                        );
                    });
                }
                Err(error) => {
                    role_save_refused(&library, editor, save.id.as_ref(), &error, window, cx)
                }
            },
            cx,
        );
    }

    /// Shows the cards as the save of `card` left them: the `picture` it stored, and the sidebar's
    /// sessions, which a rename names anew. `entries` is the Library read again once the save had
    /// committed; when that read failed it is logged, and the list says why it is missing.
    fn show_saved_role(
        &mut self,
        library: &Entity<Library>,
        card: &PortraitId,
        picture: Option<StoredPicture>,
        entries: anyhow::Result<LibraryEntries>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Err(error) = &entries {
            tracing::warn!(?card, error = %error_chain(error.as_ref()), "app_view.role_relist");
        }
        if let Some(StoredPicture { key, png }) = picture {
            let picture = self.portraits.get_or_load(&key, || Ok(Some(png)));
            library.update(cx, |library, cx| {
                library.show_changed_picture(card.clone(), picture, cx);
            });
        }
        self.relist_new_chat(&entries, window, cx);
        library.update(cx, |library, cx| library.load(entries, cx));
        self.relist_sessions(cx);
    }

    /// Asks before deleting the character or persona `card`, naming the chats that use it.
    pub(super) fn confirm_card_deletion(
        &mut self,
        library: &Entity<Library>,
        card: PortraitId,
        cx: &mut Context<Self>,
    ) {
        let library = library.clone();
        let config_path = self.config_path(cx);
        let read = card.clone();
        self.read(
            Read::NextCard,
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
                        move |reported, _, cx| {
                            this.update(cx, |view, cx| {
                                view.delete_card(&library, card.clone(), reported, cx);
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
            cx,
        );
    }

    /// Deletes `card` and answers the confirmation: it closes, or says in place why the card
    /// could not be deleted. The Library then lists the cards the deletion left, and the
    /// sidebar its sessions, whose open chat shows what became of its character or persona.
    fn delete_card(
        &mut self,
        library: &Entity<Library>,
        card: PortraitId,
        reported: Reported,
        cx: &mut Context<Self>,
    ) {
        let library = library.clone();
        let config_path = self.config_path(cx);
        let deleted = card.clone();
        self.write(
            CardWrite::Delete(card),
            move |db| -> anyhow::Result<_> {
                // `config.toml` again, when the deletion cleared the default persona in it.
                let outcome: anyhow::Result<Option<_>> = match &deleted {
                    PortraitId::Character(id) => characters::delete_character(db, id)
                        .map(|_| None)
                        .map_err(anyhow::Error::new),
                    PortraitId::Persona(id) => characters::delete_persona(db, &config_path, id)
                        .map(|deletion| {
                            deletion
                                .default_cleared
                                .then(|| adamantine_config::load_at(&config_path))
                        })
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
                            Ok(settings) => {
                                if let Some(settings) = settings {
                                    view.settings_read(settings, window, cx);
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
                        if view.shows_library(&library) {
                            library.update(cx, |library, cx| library.close_detail_view(window, cx));
                        }
                    }
                    Some(error) => {
                        tracing::warn!(error = %error_chain(error.as_ref()), "app_view.card_delete");
                        reported.fail(format!("{error:#}"), window, cx);
                    }
                }
            },
            cx,
        );
    }
}

/// Says in `editor`, which asked, why a save of the character or persona `saving`, or of a new one
/// when it is `None`, failed: at its Name field for a refused name, else at its foot.
pub(super) fn role_save_refused<Id: RoleId + Send + Sync + 'static>(
    library: &Entity<Library>,
    editor: EditorId,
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
    library.update(cx, |library, cx| {
        library.refused(editor, role_refusal::<Id>(error), window, cx);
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
