//! The open session's character and persona, the composer chips that pick them, and their
//! pictures.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use adamantine_app::characters::{self, CharacterEntry, PersonaEntry};
use adamantine_app::sessions_store::SessionStoreError;
use adamantine_core::text::error_chain;
use adamantine_storage::db::Database;
use gpui::{Context, Entity, Image, Window};

use super::AppView;
use super::worker::read_database;
use crate::composer_chips::{ChipEvent, ComposerChips, RolePictures};
use crate::library::{EditorStart, PresetDraft, SystemPromptEditorStart};

/// Whose stored picture is read: a character's or a persona's.
#[derive(Clone, Copy)]
pub(super) enum PictureOwner {
    Character,
    Persona,
}

/// A stored picture read off the foreground: what it is shown for (a slug, or a session id), its
/// content key, and its bytes or why they cannot be read.
pub(super) struct StoredPicture {
    shown_for: String,
    key: String,
    png: Result<Option<Vec<u8>>, SessionStoreError>,
}

impl StoredPicture {
    /// Reads the bytes of the picture `key` of `owner`'s `slug`, unless `live` holds the key: a
    /// key that had a live image as the read began takes its image from the cache.
    pub(super) fn read(
        db: &Database,
        owner: PictureOwner,
        slug: &str,
        key: String,
        shown_for: String,
        live: &HashSet<String>,
    ) -> Self {
        let png = if live.contains(&key) {
            Ok(None)
        } else {
            match owner {
                PictureOwner::Character => characters::character_picture_for_key(db, slug, &key),
                PictureOwner::Persona => characters::persona_picture_for_key(db, slug, &key),
            }
        };
        Self {
            shown_for,
            key,
            png,
        }
    }
}

/// The pictures of `owner`'s choices with these slugs, as [`StoredPicture::read`] reads them. A
/// picture whose key cannot be read is logged and left out.
pub(super) fn read_pictures<'a>(
    db: &Database,
    owner: PictureOwner,
    slugs: impl Iterator<Item = &'a str>,
    live: &HashSet<String>,
) -> Vec<StoredPicture> {
    slugs
        .filter_map(|slug| {
            let key = match owner {
                PictureOwner::Character => characters::character_picture_key(db, slug),
                PictureOwner::Persona => characters::persona_picture_key(db, slug),
            };
            let key = match key {
                Ok(key) => key?,
                Err(error) => {
                    tracing::warn!(slug = %slug, error = %error_chain(&error), "app_view.role_picture");
                    return None;
                }
            };
            Some(StoredPicture::read(db, owner, slug, key, slug.to_owned(), live))
        })
        .collect()
}

/// The stored characters and personas with their pictures, as one read found them.
struct RolesRead {
    cards: Vec<CharacterEntry>,
    personas: Vec<PersonaEntry>,
    character_pictures: Vec<StoredPicture>,
    persona_pictures: Vec<StoredPicture>,
}

fn read_roles(db: &Database, live: &HashSet<String>) -> Result<RolesRead, SessionStoreError> {
    let cards = characters::list_characters(db)?;
    let personas = characters::list_personas(db)?;
    let character_pictures = read_pictures(
        db,
        PictureOwner::Character,
        cards.iter().map(|card| card.slug.as_str()),
        live,
    );
    let persona_pictures = read_pictures(
        db,
        PictureOwner::Persona,
        personas.iter().map(|persona| persona.slug.as_str()),
        live,
    );
    Ok(RolesRead {
        cards,
        personas,
        character_pictures,
        persona_pictures,
    })
}

/// A new character or persona for the open session, by slug, or none.
enum RoleChange {
    Character(Option<String>),
    Persona(Option<String>),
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
            ChipEvent::Character(character) => {
                self.set_session_role(&id, RoleChange::Character(character), cx);
            }
            ChipEvent::Persona(persona) => {
                self.set_session_role(&id, RoleChange::Persona(persona), cx);
            }
            ChipEvent::SamplingPreset(preset) => self.set_session_sampling(&id, preset, cx),
            ChipEvent::EditSamplingPreset(preset) => {
                self.open_preset_editor(EditorStart::Stored(preset), window, cx);
            }
            ChipEvent::DuplicateSamplingPreset(preset) => {
                self.edit_preset_copy(preset, window, cx);
            }
            ChipEvent::NewSamplingPreset => {
                let blank = EditorStart::Unsaved(PresetDraft::default());
                self.open_preset_editor(blank, window, cx);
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
            // A stand-in until the character editor exists: this opens the Library's Characters
            // view, not the card's own editor. Once v4-character-editor lands, open the editor of
            // the session's card instead.
            ChipEvent::EditCharacter => self.open_library(window, cx),
            ChipEvent::WorldBook { id: book, attached } => {
                self.set_session_world_book(&id, book, attached, cx);
            }
            ChipEvent::EditWorldBook(book) => {
                self.edit_world_book_from_chip(book, None, window, cx);
            }
            ChipEvent::OpenActiveEntry { book, entry } => {
                self.edit_world_book_from_chip(book, Some(entry), window, cx);
            }
            ChipEvent::NewWorldBook => self.new_world_book_from_chip(&id, window, cx),
        }
    }

    /// Stores the open session's new character or persona off the foreground, then shows the
    /// session again.
    fn set_session_role(&mut self, id: &str, change: RoleChange, cx: &mut Context<Self>) {
        let id = id.to_owned();
        self.write_sessions(
            "set_role",
            move |db| -> anyhow::Result<()> {
                match change {
                    RoleChange::Character(slug) => {
                        characters::set_session_character(db, &id, slug.as_deref())?;
                    }
                    RoleChange::Persona(slug) => {
                        characters::set_session_persona(db, &id, slug.as_deref())?;
                    }
                }
                Ok(())
            },
            |view, (), cx| view.refresh_open_session(cx),
            Self::report_chip_failure,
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
    pub(super) fn cache_pictures(
        &mut self,
        pictures: Vec<StoredPicture>,
    ) -> HashMap<String, Arc<Image>> {
        pictures
            .into_iter()
            .filter_map(
                |StoredPicture {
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
        let Some(location) = self.database_location() else {
            return;
        };
        let live = self.portraits.live_keys();
        let reading = read_database(cx, location, move |db| read_roles(db, &live));
        self.roles_reading = Some(cx.spawn(async move |this, cx| {
            let read = reading.await;
            this.update(cx, |view, cx| {
                view.roles_reading = None;
                view.show_roles(read, cx);
            })
            .ok();
        }));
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
