//! The database work behind the Library's characters and personas: reading a card into the
//! editor, duplicating one, the picture chosen for its draft, storing the draft as a new or
//! changed card, and deleting a card.

use std::path::PathBuf;

use adamantine_app::characters::{
    self, CharacterDuplicate, CharacterUsage, LibraryEntries, PersonaUsage, RoleId, RoleSaveError,
};
use adamantine_app::sessions_store::SessionStoreError;
use adamantine_core::character::CharacterId;
use adamantine_core::text::error_chain;
use gpui::{Context, Entity, EntityId, Window};

use super::library::{prompt_for_picture, read_picture_file};
use super::work::Read;
use super::{AppView, feedback};
use crate::confirm::{self, Reported};
use crate::library::{Arrival, CharacterRequest, CharacterSave, EditorId, Library, PersonaSave};
use crate::portrait::PortraitId;

/// A change to the stored characters and personas, with everything it stores.
#[derive(PartialEq)]
pub(super) enum CardWrite {
    SaveCharacter(EditorId, Box<CharacterSave>),
    SavePersona(EditorId, PersonaSave),
    /// Store the picture in this file.
    ChangePicture(PortraitId, PathBuf),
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

/// What a save of a character or persona left: the picture it stored, if any, with its content
/// key, and the Library read again once it had committed. Each read fails on its own, not the
/// save.
pub(super) struct AfterSave {
    pub(super) picture: Option<SavedPicture>,
    pub(super) entries: anyhow::Result<LibraryEntries>,
}

pub(super) struct SavedPicture {
    pub(super) png: Vec<u8>,
    pub(super) key: Result<Option<String>, SessionStoreError>,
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

    /// Reads the card `id` and opens the editor on it, leaving for where `arrival` says.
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
        let choosing = prompt_for_picture(cx);
        let library = library.downgrade();
        cx.spawn(async move |this, cx| {
            let chosen = choosing.await;
            this.update(cx, |view, cx| {
                view.read_files(
                    Read::DraftPicture(requester),
                    move || chosen?.map(|file| read_picture_file(&file)).transpose(),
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
        editor: EditorId,
        draft: CharacterSave,
        cx: &mut Context<Self>,
    ) {
        let library = library.clone();
        let asked = CardWrite::SaveCharacter(editor, Box::new(draft.clone()));
        let CharacterSave {
            id,
            card,
            picture_png,
        } = draft;
        let saving = id.clone();
        self.write(
            asked,
            move |db| -> anyhow::Result<_> {
                let stored = characters::save_character(db, id, &card, picture_png.as_deref())?;
                let picture = picture_png.map(|png| SavedPicture {
                    png,
                    key: characters::character_picture_key(db, &stored),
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

    /// Shows the committed save of the character or persona `card` that `editor` asked for: the
    /// Library shows the picture it stored and lists the cards as the save left them, with the
    /// cursor on `card`, and the sidebar its sessions, which a rename names anew. A read after the
    /// save that fails is logged, and the list says why it is missing.
    pub(super) fn role_saved(
        &mut self,
        library: &Entity<Library>,
        editor: EditorId,
        card: PortraitId,
        after: AfterSave,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let AfterSave { picture, entries } = after;
        if let Err(error) = &entries {
            tracing::warn!(?card, error = %error_chain(error.as_ref()), "app_view.role_relist");
        }
        match picture.map(|SavedPicture { png, key }| (png, key)) {
            Some((png, Ok(Some(key)))) => {
                let picture = self.portraits.get_or_load(&key, || Ok(Some(png)));
                let target = card.clone();
                library.update(cx, |library, cx| {
                    library.show_changed_picture(target, picture, cx);
                });
            }
            Some((_, Err(error))) => {
                tracing::warn!(?card, error = %error_chain(&error), "app_view.role_picture_key");
            }
            Some((_, Ok(None))) | None => {}
        }
        self.relist_new_chat(&entries, window, cx);
        library.update(cx, |library, cx| {
            library.role_saved(editor, card, entries, window, cx);
        });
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
        let config_path = adamantine_config::config_path();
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
    /// sidebar its sessions, whose open chat shows what became of its character or persona. A
    /// default persona the deletion cleared from `config.toml` is cleared from the config
    /// Settings shows too.
    fn delete_card(
        &mut self,
        library: &Entity<Library>,
        card: PortraitId,
        reported: Reported,
        cx: &mut Context<Self>,
    ) {
        let library = library.clone();
        let config_path = adamantine_config::config_path();
        let deleted = card.clone();
        self.write(
            CardWrite::Delete(card),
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
                        if view.library.as_ref() == Some(&library) {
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
    library.update(cx, |library, cx| match name_refusal::<Id>(error) {
        Some(message) => library.role_name_refused(editor, message, window, cx),
        None => library.draft_save_failed(editor, format!("{error:#}"), window, cx),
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
