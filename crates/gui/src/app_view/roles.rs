//! The open session's character and persona, the composer chips that pick them, and their
//! pictures.

use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::sync::Arc;

use adamantine_app::characters::{self, CharacterEntry, PersonaEntry};
use adamantine_app::sessions_store::SessionStoreError;
use adamantine_core::character::CharacterId;
use adamantine_core::persona::PersonaId;
use adamantine_core::text::error_chain;
use adamantine_storage::DbError;
use adamantine_storage::db::Database;
use gpui::{Context, Entity, Image, Window};

use super::AppView;
use super::library::LibraryStart;
use super::sessions::SessionWrite;
use super::work::Read;
use crate::composer_chips::{ChipEvent, ComposerChips, RolePictures};
use crate::library::{Arrival, EditorStart, PresetDraft, SystemPromptEditorStart};
use crate::portrait::PortraitId;

/// A stored picture read off the foreground: what it is shown for (a character, a persona, or a
/// session id), its content key, and its bytes or why they cannot be read.
pub(super) struct ReadPicture<K> {
    shown_for: K,
    key: String,
    png: Result<Option<Vec<u8>>, DbError>,
}

impl<K> ReadPicture<K> {
    /// Reads the bytes of the picture `key` of `portrait`, unless `live` holds the key: a key
    /// that had a live image as the read began takes its image from the cache.
    pub(super) fn read(
        db: &Database,
        portrait: &PortraitId,
        key: String,
        shown_for: K,
        live: &HashSet<String>,
    ) -> Self {
        let png = if live.contains(&key) {
            Ok(None)
        } else {
            match portrait {
                PortraitId::Character(id) => db.load_character_picture_for_key(id, &key),
                PortraitId::Persona(id) => db.load_persona_picture_for_key(id, &key),
            }
        };
        Self {
            shown_for,
            key,
            png,
        }
    }
}

/// The pictures of the choices with these ids, as [`ReadPicture::read`] reads them. A picture
/// whose key cannot be read is logged and left out.
pub(super) fn read_pictures<'a, Id>(
    db: &Database,
    ids: impl Iterator<Item = &'a Id>,
    live: &HashSet<String>,
) -> Vec<ReadPicture<Id>>
where
    Id: Clone + Into<PortraitId> + 'a,
{
    ids.filter_map(|id| {
        let portrait: PortraitId = id.clone().into();
        let key = match &portrait {
            PortraitId::Character(id) => db.load_character_picture_key(id),
            PortraitId::Persona(id) => db.load_persona_picture_key(id),
        };
        let key = match key {
            Ok(key) => key?,
            Err(error) => {
                tracing::warn!(id = %portrait.uuid(), error = %error_chain(&error), "app_view.role_picture");
                return None;
            }
        };
        Some(ReadPicture::read(db, &portrait, key, id.clone(), live))
    })
    .collect()
}

/// The stored characters and personas with their pictures, as one read found them.
struct RolesRead {
    cards: Vec<CharacterEntry>,
    personas: Vec<PersonaEntry>,
    character_pictures: Vec<ReadPicture<CharacterId>>,
    persona_pictures: Vec<ReadPicture<PersonaId>>,
}

fn read_roles(db: &Database, live: &HashSet<String>) -> Result<RolesRead, SessionStoreError> {
    let cards = characters::list_characters(db)?;
    let personas = characters::list_personas(db)?;
    let character_pictures = read_pictures(db, cards.iter().map(|card| &card.id), live);
    let persona_pictures = read_pictures(db, personas.iter().map(|persona| &persona.id), live);
    Ok(RolesRead {
        cards,
        personas,
        character_pictures,
        persona_pictures,
    })
}

impl AppView {
    /// Stores what the user picked for the open session, or an author's note for the session it
    /// was written in, and shows the result, or opens the Library at what they asked to manage.
    pub(super) fn chip_event(
        &mut self,
        event: ChipEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = match &event {
            ChipEvent::AuthorNote { session_id, .. } => session_id.clone(),
            _ => match self.open_session_id() {
                Some(id) => id.to_owned(),
                None => return,
            },
        };
        match event {
            ChipEvent::Character(character) => self.replace_deleted_character(&id, character, cx),
            ChipEvent::SamplingPreset(preset) => self.set_session_sampling(&id, preset, cx),
            ChipEvent::EditSamplingPreset(preset) => {
                let stored = EditorStart::Stored(preset);
                self.open_library_editing(LibraryStart::Preset(stored, None), window, cx);
            }
            ChipEvent::DuplicateSamplingPreset(preset) => {
                self.open_library_editing(LibraryStart::PresetCopy(preset), window, cx);
            }
            ChipEvent::NewSamplingPreset => {
                let blank = EditorStart::Unsaved(PresetDraft::default());
                self.open_library_editing(LibraryStart::Preset(blank, None), window, cx);
            }
            ChipEvent::SystemPrompt(prompt) => self.set_session_system_prompt(&id, prompt, cx),
            ChipEvent::EditSystemPrompt(prompt) => {
                let start = SystemPromptEditorStart::Stored(prompt);
                self.edit_session_prompt(&id, start, window, cx);
            }
            ChipEvent::DuplicateSystemPrompt(prompt) => {
                let start = SystemPromptEditorStart::Duplicate(prompt);
                self.edit_session_prompt(&id, start, window, cx);
            }
            ChipEvent::NewSystemPrompt => {
                self.edit_session_prompt(&id, SystemPromptEditorStart::New, window, cx);
            }
            ChipEvent::AuthorNote { note, .. } => self.set_session_author_note(id, note, cx),
            ChipEvent::EditStoredCharacter(character) => {
                self.open_library_editing(
                    LibraryStart::Card(character.into(), Arrival::Outside),
                    window,
                    cx,
                );
            }
            ChipEvent::NewCharacter => {
                self.open_library_editing(LibraryStart::NewCharacter, window, cx);
            }
            ChipEvent::EditGroup => self.open_edit_group(&id, window, cx),
            ChipEvent::WorldBook { id: book, attached } => {
                self.set_session_world_book(&id, book, attached, cx);
            }
            ChipEvent::EditWorldBook(book) => {
                let start = LibraryStart::WorldBook {
                    id: book,
                    entry: None,
                };
                self.open_library_editing(start, window, cx);
            }
            ChipEvent::OpenActiveEntry { book, entry } => {
                let start = LibraryStart::WorldBook {
                    id: book,
                    entry: Some(entry),
                };
                self.open_library_editing(start, window, cx);
            }
            ChipEvent::NewWorldBook => self.new_world_book_from_chip(&id, window, cx),
        }
    }

    /// Binds a live character to the open session whose own was deleted, off the foreground,
    /// then shows the session again.
    fn replace_deleted_character(
        &mut self,
        id: &str,
        character: CharacterId,
        cx: &mut Context<Self>,
    ) {
        let id = id.to_owned();
        self.write_sessions(
            "replace_deleted_character",
            SessionWrite::ReplaceDeletedCharacter {
                session: id.clone(),
                character: character.clone(),
            },
            move |db| characters::replace_deleted_character(db, &id, &character),
            |view, (), _, cx| view.refresh_open_session(cx),
            |view, message, _, cx| view.report_chip_failure(message, cx),
            cx,
        );
    }

    /// Shows under the composer chips why a change asked for from one of them failed.
    pub(super) fn report_chip_failure(&mut self, message: String, cx: &mut Context<Self>) {
        self.composer_chips(cx)
            .update(cx, |chips, cx| chips.fail(message, cx));
    }

    pub(super) fn composer_chips(&self, cx: &Context<Self>) -> Entity<ComposerChips> {
        self.chat.read(cx).chips().clone()
    }

    /// The images of `pictures` by what each is shown for, through the shared cache. A picture
    /// that cannot be read draws a monogram, as does one whose live image was dropped while it
    /// was read.
    pub(super) fn cache_pictures<K: Eq + Hash>(
        &mut self,
        pictures: Vec<ReadPicture<K>>,
    ) -> HashMap<K, Arc<Image>> {
        pictures
            .into_iter()
            .filter_map(
                |ReadPicture {
                     shown_for,
                     key,
                     png,
                 }| {
                    let image = self.portraits.get_or_load(&key, || png)?;
                    Some((shown_for, image))
                },
            )
            .collect()
    }

    /// Reads the stored characters and personas with their pictures off the foreground, then
    /// gives them to the composer's chips with the open session's choice. A reading that a later
    /// one overtakes is dropped.
    pub(super) fn publish_roles(&mut self, cx: &mut Context<Self>) {
        if self.session.open.is_none() {
            return;
        }
        let live = self.portraits.live_keys();
        self.read(
            Read::Roles,
            move |db| read_roles(db, &live),
            |view, read, _, cx| view.show_roles(read, cx),
            cx,
        );
    }

    fn show_roles(&mut self, read: anyhow::Result<RolesRead>, cx: &mut Context<Self>) {
        let chosen = self.open.as_ref().map(|open| open.chosen.clone());
        let read = match read {
            Ok(read) => read,
            Err(error) => {
                tracing::error!(error = %error_chain(error.as_ref()), "app_view.list_roles");
                let message = format!("The characters and personas cannot be listed: {error:#}");
                self.composer_chips(cx)
                    .update(cx, |chips, cx| chips.show_unavailable(chosen, message, cx));
                return;
            }
        };
        let pictures = RolePictures {
            characters: self.cache_pictures(read.character_pictures),
            personas: self.cache_pictures(read.persona_pictures),
        };
        self.composer_chips(cx).update(cx, |chips, cx| {
            chips.show(read.cards, read.personas, pictures, chosen, cx);
        });
    }
}
