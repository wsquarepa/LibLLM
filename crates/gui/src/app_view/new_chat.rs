//! Opening the new-chat wizard, and the database work behind what it offers and creates.

use std::collections::HashMap;
use std::sync::Arc;

use adamantine_app::characters::{self, PersonaEntry};
use adamantine_app::sampling_presets;
use adamantine_app::sessions_store::{self, NewChat, SessionStoreError};
use adamantine_core::config::Config;
use adamantine_core::text::error_chain;
use adamantine_storage::db::Database;
use gpui::{Context, Entity, Image, Window, prelude::*, px};
use gpui_component::WindowExt as _;
use gpui_component::dialog::DialogEntrance;

use super::AppView;
use crate::new_chat::{ChosenChat, DIALOG_WIDTH, NewChatOffer, NewChatWizard, WizardEvent};
use crate::tokio_bridge;

fn read_offer(db: &Database) -> Result<NewChatOffer, SessionStoreError> {
    let library = characters::list_library(db)?;
    Ok(NewChatOffer {
        characters: library.characters,
        cards: characters::list_characters(db)?,
        personas: characters::list_personas(db)?,
        persona_entries: library.personas,
        presets: sampling_presets::list(db)?,
    })
}

/// A stored persona picture: whose it is, its content key, and the bytes or why they cannot be
/// read.
struct PersonaPicture {
    slug: String,
    key: String,
    png: Result<Option<Vec<u8>>, SessionStoreError>,
}

/// The pictures of the personas that have one. One whose key cannot be read is logged and left
/// to its monogram.
fn read_persona_pictures(db: &Database, personas: &[PersonaEntry]) -> Vec<PersonaPicture> {
    personas
        .iter()
        .filter_map(|persona| {
            let slug = persona.slug.clone();
            let key = match characters::persona_picture_key(db, &slug) {
                Ok(key) => key?,
                Err(error) => {
                    tracing::warn!(slug = %slug, error = %error_chain(&error), "app_view.role_picture");
                    return None;
                }
            };
            let png = characters::persona_picture_for_key(db, &slug, &key);
            Some(PersonaPicture { slug, key, png })
        })
        .collect()
}

fn store_chat(
    db: &mut Database,
    saved: &Config,
    chosen: &ChosenChat,
) -> Result<String, SessionStoreError> {
    let template = characters::context_preset(db, saved)?;
    let chat = NewChat {
        character: &chosen.character,
        persona: chosen.persona.as_deref(),
        sampling_preset: chosen.sampling_preset,
    };
    sessions_store::create_chat(db, &chat, &template)
}

impl AppView {
    /// The new-chat wizard, while it is open.
    pub fn new_chat_wizard(&self) -> Option<&Entity<NewChatWizard>> {
        self.new_chat.as_ref()
    }

    /// Opens the wizard in a dialog and reads what it offers off the foreground.
    pub(super) fn open_new_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.new_chat.is_some() {
            return;
        }
        let Some((path, key)) = self.database_location() else {
            return;
        };
        let Some(saved) = self.new_chat_config(cx) else {
            return;
        };
        let reading = tokio_bridge::spawn_blocking(cx, move || {
            let db = Database::open_for_reading(&path, key.as_ref())?;
            let offer = read_offer(&db)?;
            let pictures = read_persona_pictures(&db, &offer.personas);
            Ok::<_, SessionStoreError>((offer, pictures))
        });

        let wizard = cx.new(|cx| NewChatWizard::new(saved.default_persona, window, cx));
        self._new_chat_subscription = Some(cx.subscribe_in(
            &wizard,
            window,
            |view, wizard, event: &WizardEvent, window, cx| match event {
                WizardEvent::LoadPictures(requests) => {
                    view.load_card_pictures(wizard, requests.clone(), cx)
                        .detach();
                }
                WizardEvent::Create(chosen) => {
                    view.create_chosen_chat(wizard, chosen, window, cx);
                }
            },
        ));
        let content = wizard.clone();
        let this = cx.weak_entity();
        window.open_dialog(cx, move |dialog, _, _| {
            let content = content.clone();
            let closed = this.clone();
            dialog
                .w(DIALOG_WIDTH)
                .p(px(0.))
                .centered()
                .entrance(DialogEntrance::None)
                .overlay_closable(false)
                .close_button(false)
                // Enter activates the focused control and never closes the wizard.
                .on_ok(|_, _, _| false)
                .content(move |body, _, _| body.child(content.clone()))
                .on_close(move |_, _, cx| {
                    closed.update(cx, |view, _| view.forget_new_chat()).ok();
                })
        });
        window.focus(&wizard.read(cx).step_focus(cx), cx);
        let loading = wizard.downgrade();
        self.new_chat = Some(wizard);
        cx.spawn_in(window, async move |this, cx| {
            let read = match reading.await {
                Ok(read) => read.map_err(|error| error_chain(&error)),
                Err(error) => Err(error_chain(&error)),
            };
            if let Err(error) = &read {
                tracing::error!(error = %error, "app_view.new_chat_offer");
            }
            this.update_in(cx, |view, window, cx| {
                let (offer, pictures) = match read {
                    Ok((offer, pictures)) => (Ok(offer), view.cache_persona_pictures(pictures)),
                    Err(error) => (Err(error), HashMap::new()),
                };
                loading
                    .update(cx, |wizard, cx| wizard.load(offer, pictures, window, cx))
                    .ok();
            })
            .ok();
        })
        .detach();
    }

    /// Whether the wizard's chat is still being stored.
    #[doc(hidden)]
    pub fn new_chat_is_storing(&self) -> bool {
        self.creating_chat
    }

    fn cache_persona_pictures(
        &mut self,
        pictures: Vec<PersonaPicture>,
    ) -> HashMap<String, Arc<Image>> {
        pictures
            .into_iter()
            .filter_map(|PersonaPicture { slug, key, png }| {
                let picture = self.portraits.get_or_load(&key, || png)?;
                Some((slug, picture))
            })
            .collect()
    }

    fn forget_new_chat(&mut self) {
        self.new_chat = None;
        self._new_chat_subscription = None;
    }

    /// Stores the chat the wizard asked for off the foreground, then closes the wizard and opens
    /// it. A chat that cannot be stored leaves the wizard open with the reason. A request made
    /// while a chat is being stored is dropped, so a repeated key adds one chat.
    fn create_chosen_chat(
        &mut self,
        wizard: &Entity<NewChatWizard>,
        chosen: &ChosenChat,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.creating_chat {
            return;
        }
        let saved = match adamantine_config::load() {
            Ok(saved) => saved,
            Err(error) => return fail_new_chat(wizard, error_chain(&error), cx),
        };
        let Some((path, key)) = self.database_location() else {
            return fail_new_chat(wizard, "The data directory is not open.".to_owned(), cx);
        };
        self.creating_chat = true;
        let chosen = chosen.clone();
        let storing = tokio_bridge::spawn_blocking(cx, move || -> Result<_, SessionStoreError> {
            let mut db = Database::open_current(&path, key.as_ref())?;
            store_chat(&mut db, &saved, &chosen)
        });
        let wizard = wizard.clone();
        cx.spawn_in(window, async move |this, cx| {
            let stored = match storing.await {
                Ok(stored) => stored.map_err(|error| error_chain(&error)),
                Err(error) => Err(error_chain(&error)),
            };
            this.update_in(cx, |view, window, cx| {
                view.creating_chat = false;
                match stored {
                    Ok(id) => view.open_new_chat_stored(&wizard, id, window, cx),
                    Err(message) => fail_new_chat(&wizard, message, cx),
                }
            })
            .ok();
        })
        .detach();
    }

    fn open_new_chat_stored(
        &mut self,
        wizard: &Entity<NewChatWizard>,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The wizard may have been cancelled while its chat was being stored.
        if self.new_chat.as_ref() == Some(wizard) {
            // Closing the dialog this way runs none of its close handlers.
            self.forget_new_chat();
            window.close_dialog(cx);
        }
        if let Some(sessions) = self.list_sessions(cx) {
            self.open_session(Some(id), sessions, cx);
        }
    }
}

fn fail_new_chat(wizard: &Entity<NewChatWizard>, message: String, cx: &mut Context<AppView>) {
    tracing::error!(error = %message, "app_view.new_chat");
    wizard.update(cx, |wizard, cx| wizard.fail(message, cx));
}
