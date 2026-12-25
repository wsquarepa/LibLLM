//! Stored portraits, the replacement character picker and composer menu actions.

use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::sync::Arc;

use adamantine_app::characters::{self, CharacterEntry};
use adamantine_app::sessions_store::SessionStoreError;
use adamantine_core::character::CharacterId;
use adamantine_core::text::error_chain;
use adamantine_storage::DbError;
use adamantine_storage::db::Database;
use gpui::{Context, Entity, Image, Window};

use super::AppView;
use super::sessions::SessionWrite;
use super::work::Read;
use crate::composer_chips::{ChipEvent, ComposerChips};
use crate::library::cards::CardSource;
use crate::library::editing::{Arrival, EditorStart};
use crate::library::sampling_editor::PresetDraft;
use crate::library::system_prompt_editor::SystemPromptEditorStart;
use crate::portrait::PortraitId;

/// A stored picture read off the foreground: what it is shown for (a character, a persona, or a
/// session id), its content key, and its bytes or why they cannot be read.
pub(super) struct ReadPicture<K> {
    shown_for: K,
    key: String,
    png: Result<Option<Vec<u8>>, DbError>,
}

impl<K> ReadPicture<K> {
    /// Reads the bytes of the picture `key` of `portrait` and adds the key to `held`, unless
    /// `held` has it: a key that had a live image as the read began, or whose bytes were read
    /// before, takes its image from the cache.
    pub(super) fn read(
        db: &Database,
        portrait: &PortraitId,
        key: String,
        shown_for: K,
        held: &mut HashSet<String>,
    ) -> Self {
        let png = if held.insert(key.clone()) {
            match portrait {
                PortraitId::Character(id) => db.load_character_picture_for_key(id, &key),
                PortraitId::Persona(id) => db.load_persona_picture_for_key(id, &key),
            }
        } else {
            Ok(None)
        };
        Self {
            shown_for,
            key,
            png,
        }
    }
}

/// The pictures of the characters and personas with these ids, as [`ReadPicture::read`] reads
/// them. A picture whose key cannot be read is logged and left out.
pub(super) fn read_pictures<'a, Id>(
    db: &Database,
    ids: impl Iterator<Item = &'a Id>,
    held: &mut HashSet<String>,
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
        Some(ReadPicture::read(db, &portrait, key, id.clone(), held))
    })
    .collect()
}

/// The stored characters with their pictures, as one read found them.
struct ReplacementsRead {
    cards: Vec<CharacterEntry>,
    pictures: Vec<ReadPicture<CharacterId>>,
}

fn read_replacements(
    db: &Database,
    mut live: HashSet<String>,
) -> Result<ReplacementsRead, SessionStoreError> {
    let cards = characters::list_characters(db)?;
    let pictures = read_pictures(db, cards.iter().map(|card| &card.id), &mut live);
    Ok(ReplacementsRead { cards, pictures })
}

impl AppView {
    /// Stores what the user picked for the open session, or an author's note for the session it
    /// was written in, and shows the result, or opens the Library at what they asked to manage.
    pub(super) fn chip_event(&mut self, event: ChipEvent, cx: &mut Context<Self>) {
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
                self.open_preset_editor(EditorStart::Stored(preset), None, cx);
            }
            ChipEvent::DuplicateSamplingPreset(preset) => {
                self.open_preset_copy(preset, cx);
            }
            ChipEvent::NewSamplingPreset => {
                self.open_preset_editor(EditorStart::Unsaved(PresetDraft::default()), None, cx);
            }
            ChipEvent::SystemPrompt(prompt) => self.set_session_system_prompt(&id, prompt, cx),
            ChipEvent::EditSystemPrompt(prompt) => {
                let start = SystemPromptEditorStart::Stored(prompt);
                self.edit_session_prompt(id, start, cx);
            }
            ChipEvent::DuplicateSystemPrompt(prompt) => {
                let start = SystemPromptEditorStart::Duplicate(prompt);
                self.edit_session_prompt(id, start, cx);
            }
            ChipEvent::NewSystemPrompt => {
                self.edit_session_prompt(id, SystemPromptEditorStart::New, cx);
            }
            ChipEvent::AuthorNote { note, .. } => self.set_session_author_note(id, note, cx),
            ChipEvent::EditStoredCharacter(character) => {
                self.open_card(CardSource::Stored(character.into()), Arrival::Outside, cx);
            }
            ChipEvent::NewCharacter => self.open_new_character(cx),
            ChipEvent::WorldBook { id: book, attached } => {
                self.set_session_world_book(&id, book, attached, cx);
            }
            ChipEvent::EditWorldBook(book) => {
                self.edit_world_book(book, None, Arrival::Outside, cx);
            }
            ChipEvent::OpenActiveEntry { book, entry } => {
                self.edit_world_book(book, Some(entry), Arrival::Outside, cx);
            }
            ChipEvent::NewWorldBook => self.new_world_book_from_chip(id, cx),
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
            |view, (), _, cx| {
                view.chip_change_stored(cx);
                view.refresh_open_session(cx);
            },
            |view, message, _, cx| view.report_chip_failure(message, cx),
            cx,
        );
    }

    /// Takes back what [`Self::report_chip_failure`] said, as a change asked for since is stored.
    pub(super) fn chip_change_stored(&mut self, cx: &mut Context<Self>) {
        self.composer_chips(cx)
            .update(cx, |chips, cx| chips.forget_refusal(cx));
    }

    /// Shows under the composer chips why a change asked for from one of them failed.
    pub(super) fn report_chip_failure(&mut self, message: String, cx: &mut Context<Self>) {
        self.composer_chips(cx)
            .update(cx, |chips, cx| chips.fail(message, cx));
    }

    pub(super) fn composer_chips(&self, cx: &Context<Self>) -> Entity<ComposerChips> {
        self.chat.read(cx).chips().clone()
    }

    /// [`Self::read`] for a `read` of pictures, which gets the content keys of the live images and
    /// reads no bytes for them. Those images are held until `show` returns, because the view that
    /// shows one may close meanwhile and the cache alone keeps none.
    pub(super) fn read_with_pictures<T, E>(
        &mut self,
        key: Read,
        read: impl FnOnce(&Database, HashSet<String>) -> Result<T, E> + Send + 'static,
        show: impl FnOnce(&mut Self, anyhow::Result<T>, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) where
        T: Send + 'static,
        E: From<DbError> + Into<anyhow::Error> + 'static,
    {
        let live = self.portraits.live();
        let live_keys = live.keys().cloned().collect();
        self.read(
            key,
            move |db| read(db, live_keys),
            move |view, outcome, window, cx| {
                show(view, outcome, window, cx);
                drop(live);
            },
            cx,
        );
    }

    /// The images of `pictures` by what each is shown for, through the shared cache. A picture
    /// that cannot be read draws a monogram.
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

    /// Reads the stored characters with their pictures off the foreground, then offers them in
    /// place of the open session's deleted one. Any other session needs no such list, so none is
    /// read, and a reading under way is dropped, as is one that a later one overtakes.
    pub(super) fn publish_replacements(&mut self, cx: &mut Context<Self>) {
        let wanted = self
            .open
            .as_ref()
            .is_some_and(|open| open.character_deleted);
        if self.session.open.is_none() || !wanted {
            self.work.forget_read(&Read::Replacements);
            return;
        }
        self.read_with_pictures(
            Read::Replacements,
            read_replacements,
            |view, read, _, cx| view.show_replacements(read, cx),
            cx,
        );
    }

    fn show_replacements(
        &mut self,
        read: anyhow::Result<ReplacementsRead>,
        cx: &mut Context<Self>,
    ) {
        let read = match read {
            Ok(read) => read,
            Err(error) => {
                tracing::error!(error = %error_chain(error.as_ref()), "app_view.list_replacements");
                let message = format!("The characters cannot be listed: {error:#}");
                self.composer_chips(cx)
                    .update(cx, |chips, cx| chips.show_unavailable(message, cx));
                return;
            }
        };
        let pictures = self.cache_pictures(read.pictures);
        self.composer_chips(cx)
            .update(cx, |chips, cx| chips.show(read.cards, pictures, cx));
    }
}
