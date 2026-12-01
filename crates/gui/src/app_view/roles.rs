//! The open session's character and persona, the composer chips that pick them, and their
//! pictures.

use std::collections::HashMap;
use std::sync::Arc;

use adamantine_app::characters::{self, CharacterEntry, PersonaEntry};
use adamantine_app::sessions_store::SessionStoreError;
use adamantine_core::text::error_chain;
use gpui::{Context, Entity, Image, Window};

use super::AppView;
use crate::composer_chips::{ChipEvent, ComposerChips, RolePictures};
use crate::library::{EditorStart, PresetDraft};
use crate::portrait::PortraitCache;

/// The pictures of the choices with these slugs, reading a picture's bytes only when its content
/// key has no live image. A picture that cannot be read is logged and left out.
fn pictures_by_slug<'a>(
    portraits: &mut PortraitCache,
    slugs: impl Iterator<Item = &'a str>,
    key_of: impl Fn(&str) -> Result<Option<String>, SessionStoreError>,
    png_of: impl Fn(&str, &str) -> Result<Option<Vec<u8>>, SessionStoreError>,
) -> HashMap<String, Arc<Image>> {
    slugs
        .filter_map(|slug| {
            let key = match key_of(slug) {
                Ok(key) => key?,
                Err(error) => {
                    tracing::warn!(slug = %slug, error = %error_chain(&error), "app_view.role_picture");
                    return None;
                }
            };
            let image = portraits.get_or_load(&key, || png_of(slug, &key))?;
            Some((slug.to_owned(), image))
        })
        .collect()
}

/// A new character or persona for the open session, by slug, or none.
enum RoleChange {
    Character(Option<String>),
    Persona(Option<String>),
}

impl AppView {
    /// Stores what the user picked for the open session and shows the result, or opens the
    /// Library at what they asked to manage.
    pub(super) fn chip_event(
        &mut self,
        event: ChipEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.open_session_id().map(str::to_owned) else {
            return;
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
        }
    }

    /// Stores the open session's new character or persona off the foreground, with the context
    /// preset of the saved config for a character's greeting, then shows the session again.
    fn set_session_role(&mut self, id: &str, change: RoleChange, cx: &mut Context<Self>) {
        let id = id.to_owned();
        let config_path = adamantine_config::config_path();
        self.write_sessions(
            "set_role",
            move |db| -> anyhow::Result<()> {
                match change {
                    RoleChange::Character(slug) => {
                        let saved = adamantine_config::load_at(&config_path)?;
                        let template = characters::context_preset(db, &saved)?;
                        characters::set_session_character(db, &id, slug.as_deref(), &template)?;
                    }
                    RoleChange::Persona(slug) => {
                        characters::set_session_persona(db, &id, slug.as_deref())?;
                    }
                }
                Ok(())
            },
            |view, (), cx| view.refresh_open_session(cx),
            Self::report_role_failure,
            cx,
        );
    }

    pub(super) fn report_role_failure(&mut self, message: String, cx: &mut Context<Self>) {
        self.composer_chips(cx)
            .update(cx, |chips, cx| chips.fail(message, cx));
    }

    pub(super) fn composer_chips(&self, cx: &Context<Self>) -> Entity<ComposerChips> {
        self.chat.read(cx).chips().clone()
    }

    /// The pictures of the listed characters and personas. A choice without one draws a
    /// monogram.
    fn role_pictures(
        &mut self,
        cards: &[CharacterEntry],
        personas: &[PersonaEntry],
    ) -> RolePictures {
        let Some(open) = &self.session.open else {
            return RolePictures::default();
        };
        let db = &open.database;
        let portraits = &mut self.portraits;
        RolePictures {
            characters: pictures_by_slug(
                portraits,
                cards.iter().map(|card| card.slug.as_str()),
                |slug| characters::character_picture_key(db, slug),
                |slug, key| characters::character_picture_for_key(db, slug, key),
            ),
            personas: pictures_by_slug(
                portraits,
                personas.iter().map(|persona| persona.slug.as_str()),
                |slug| characters::persona_picture_key(db, slug),
                |slug, key| characters::persona_picture_for_key(db, slug, key),
            ),
        }
    }

    /// Gives the composer's chips the stored characters and personas, and the open session's
    /// choice.
    pub(super) fn publish_roles(&mut self, cx: &mut Context<Self>) {
        let Some(db) = self.database() else {
            return;
        };
        let listed = characters::list_characters(db)
            .and_then(|cards| characters::list_personas(db).map(|personas| (cards, personas)));
        let chosen = self.open.as_ref().map(|open| open.chosen.clone());
        let (cards, personas) = match listed {
            Ok(listed) => listed,
            Err(error) => {
                tracing::error!(error = %error_chain(&error), "app_view.list_roles");
                let message = format!(
                    "The characters and personas cannot be listed: {}",
                    error_chain(&error)
                );
                self.composer_chips(cx)
                    .update(cx, |chips, cx| chips.show_unavailable(chosen, message, cx));
                return;
            }
        };
        let pictures = self.role_pictures(&cards, &personas);
        self.composer_chips(cx).update(cx, |chips, cx| {
            chips.show(cards, personas, pictures, chosen, cx);
        });
    }
}
