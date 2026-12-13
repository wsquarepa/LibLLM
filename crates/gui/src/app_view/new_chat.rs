//! Opening the new-chat wizard, and the database work behind what it offers and creates.

use std::collections::HashMap;
use std::sync::Arc;

use adamantine_app::characters::{self, LibraryEntries};
use adamantine_app::group_cast::validate_cast;
use adamantine_app::sampling_presets;
use adamantine_app::sessions_store::{self, NewChat, NewGroup, SessionStoreError};
use adamantine_core::character::CharacterId;
use adamantine_core::persona::PersonaId;
use adamantine_core::text::error_chain;
use adamantine_storage::db::Database;
use gpui::{Context, Entity, Image, Window, prelude::*};
use gpui_component::WindowExt as _;

use super::roles::read_pictures;
use super::sessions::Opening;
use super::worker::{read_database, run_blocking};
use super::{AppView, feedback};
use crate::dialog_controls::modal_frame;
use crate::library::{EditorStart, PresetDraft};
use crate::new_chat::{
    ChosenCast, ChosenChat, DIALOG_MINIMUM_SIZE, NewChatOffer, NewChatWizard, WizardEvent,
};

fn read_offer(db: &Database) -> Result<NewChatOffer, SessionStoreError> {
    let library = characters::list_library(db)?;
    Ok(NewChatOffer {
        characters: library.characters,
        unreadable: unreadable_cards(db)?,
        personas: characters::list_personas(db)?,
        persona_entries: library.personas,
        presets: sampling_presets::list(db)?,
    })
}

/// Why a card cannot be read, for each one that cannot.
fn unreadable_cards(db: &Database) -> Result<HashMap<CharacterId, String>, SessionStoreError> {
    Ok(characters::list_characters(db)?
        .into_iter()
        .filter_map(|card| Some((card.id, card.problem?)))
        .collect())
}

fn store_chat(db: &mut Database, chosen: &ChosenChat) -> Result<String, SessionStoreError> {
    let persona = chosen.persona.as_ref();
    let sampling_preset = chosen.sampling_preset;
    match &chosen.cast {
        ChosenCast::Character(character) => {
            let chat = NewChat {
                character,
                persona,
                sampling_preset,
            };
            sessions_store::create_chat(db, &chat)
        }
        ChosenCast::Group {
            members,
            talkativeness,
            chat_mode,
            scenario,
        } => {
            let group = NewGroup {
                members,
                talkativeness,
                chat_mode: *chat_mode,
                scenario: Some(scenario),
                persona,
                sampling_preset,
            };
            sessions_store::create_group(db, &group)
        }
    }
}

impl AppView {
    /// The new-chat wizard, while it is open.
    pub fn new_chat_wizard(&self) -> Option<&Entity<NewChatWizard>> {
        self.new_chat.as_ref()
    }

    /// Reads the saved config and what the wizard offers off the foreground, then opens the
    /// wizard with both, so that its first frame is complete, unless another dialog took over
    /// meanwhile. A config that cannot be read refuses the chat in the sidebar, and an offer
    /// that cannot be read says why in a toast. A request made while they are read, or while the
    /// wizard is open, is dropped.
    pub(super) fn open_new_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.new_chat.is_some() || self.new_chat_reading.is_some() {
            return;
        }
        let Some(location) = self.database_location() else {
            return;
        };
        let returns_focus = self.focus_after_modal(window, cx);
        let config_path = adamantine_config::config_path();
        let configuring = run_blocking(cx, move || adamantine_config::load_at(&config_path));
        let live = self.portraits.live_keys();
        let offering = read_database(cx, location, move |db| {
            let offer = read_offer(db)?;
            let pictures =
                read_pictures(db, offer.personas.iter().map(|persona| &persona.id), &live);
            Ok::<_, SessionStoreError>((offer, pictures))
        });
        self.new_chat_reading = Some(cx.spawn_in(window, async move |this, cx| {
            let saved = configuring.await;
            let offered = offering.await;
            this.update_in(cx, |view, window, cx| {
                view.new_chat_reading = None;
                match (saved, offered) {
                    (Err(error), _) => {
                        tracing::error!(error = %error_chain(error.as_ref()), "app_view.new_chat_config");
                        view.fail_in_sidebar(format!("{error:#}"), cx);
                    }
                    (Ok(_), Err(error)) => {
                        tracing::error!(error = %error_chain(error.as_ref()), "app_view.new_chat_offer");
                        feedback::failure(
                            "Could not start a new session",
                            format!("{error:#}"),
                            window,
                            cx,
                        );
                    }
                    (Ok(saved), Ok((offer, pictures))) => {
                        let pictures = view.cache_pictures(pictures);
                        // The dialog hands the focus back to whatever holds it as it opens.
                        if !window.has_active_dialog(cx) {
                            window.focus(&returns_focus, cx);
                            view.show_new_chat(saved.default_persona, offer, pictures, window, cx);
                        }
                    }
                }
            })
            .ok();
        }));
    }

    /// Opens the wizard in a dialog.
    fn show_new_chat(
        &mut self,
        default_persona: Option<PersonaId>,
        offer: NewChatOffer,
        persona_pictures: HashMap<PersonaId, Arc<Image>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let operations = self.data_operations.clone();
        let wizard = cx.new(|cx| {
            NewChatWizard::new(
                offer,
                persona_pictures,
                default_persona,
                operations,
                window,
                cx,
            )
        });
        self._new_chat_subscription = Some(cx.subscribe_in(
            &wizard,
            window,
            |view, wizard, event: &WizardEvent, window, cx| match event {
                WizardEvent::LoadPictures(requests) => {
                    view.load_card_pictures(wizard, requests.clone(), cx)
                        .detach();
                }
                WizardEvent::CheckCast(members) => {
                    view.check_wizard_cast(wizard, members.clone(), cx);
                }
                WizardEvent::Create(chosen) => {
                    view.create_chosen_chat(wizard, chosen, window, cx);
                }
                WizardEvent::StartWithoutCharacter => {
                    view.close_new_chat(wizard, window, cx);
                    view.create_session(cx);
                }
                WizardEvent::ImportCharacter => view.choose_import_files(None, window, cx),
                WizardEvent::CreateCharacter => view.open_new_character_editor(window, cx),
                WizardEvent::NewSamplingPreset => {
                    view.preset_for_wizard = Some(wizard.downgrade());
                    let blank = EditorStart::Unsaved(PresetDraft::default());
                    view.open_preset_editor(blank, window, cx);
                }
            },
        ));
        let content = wizard.clone();
        let this = cx.weak_entity();
        window.open_dialog(cx, move |dialog, window, cx| {
            let closed = this.clone();
            modal_frame(dialog, DIALOG_MINIMUM_SIZE, content.clone(), window, cx).on_close(
                move |_, _, cx| {
                    closed.update(cx, |view, _| view.forget_new_chat()).ok();
                },
            )
        });
        window.focus(&wizard.read(cx).step_focus(cx), cx);
        self.new_chat = Some(wizard);
    }

    /// Reads the cards of `members` off the foreground and tells the wizard whether they can
    /// make a group.
    fn check_wizard_cast(
        &mut self,
        wizard: &Entity<NewChatWizard>,
        members: Vec<CharacterId>,
        cx: &mut Context<Self>,
    ) {
        let Some(location) = self.database_location() else {
            return;
        };
        let checked = members.clone();
        let checking = read_database(cx, location, move |db| {
            validate_cast(db, &checked, &HashMap::new())?;
            Ok::<_, SessionStoreError>(())
        });
        let wizard = wizard.downgrade();
        cx.spawn(async move |_, cx| {
            let problem = checking.await.err().map(|error| {
                let refused = matches!(
                    error.downcast_ref::<SessionStoreError>(),
                    Some(SessionStoreError::Cast(cast)) if cast.is_refusal()
                );
                if refused {
                    tracing::info!(error = %error_chain(error.as_ref()), result = "refused", "app_view.new_chat_cast");
                } else {
                    tracing::error!(error = %error_chain(error.as_ref()), "app_view.new_chat_cast");
                }
                format!("{error:#}")
            });
            wizard
                .update(cx, |wizard, cx| wizard.cast_checked(&members, problem, cx))
                .ok();
        })
        .detach();
    }

    /// Whether the wizard's chat is still being stored.
    #[doc(hidden)]
    pub fn new_chat_is_storing(&self) -> bool {
        self.creating_chat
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
        let Some((path, key)) = self.database_location() else {
            let closed = anyhow::Error::msg("The data directory is not open.");
            return fail_new_chat(wizard, &closed, cx);
        };
        self.creating_chat = true;
        let chosen = chosen.clone();
        let storing = run_blocking(cx, move || -> anyhow::Result<_> {
            let mut db = Database::open_current(&path, key.as_ref())?;
            Ok(store_chat(&mut db, &chosen)?)
        });
        let wizard = wizard.clone();
        cx.spawn_in(window, async move |this, cx| {
            let stored = storing.await;
            this.update_in(cx, |view, window, cx| {
                view.creating_chat = false;
                match stored {
                    Ok(id) => view.open_new_chat_stored(&wizard, id, window, cx),
                    Err(error) => fail_new_chat(&wizard, &error, cx),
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
        self.close_new_chat(wizard, window, cx);
        self.show_sessions(Opening::Session(id), cx);
    }

    /// Closes `wizard` for the chat it led to, unless it was cancelled while the chat was being
    /// stored.
    fn close_new_chat(
        &mut self,
        wizard: &Entity<NewChatWizard>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.new_chat.as_ref() == Some(wizard) {
            // Closing the dialog this way runs none of its close handlers.
            self.forget_new_chat();
            window.close_dialog(cx);
            self.focus_shown_chat(window, cx);
        }
    }

    /// Reads again which cards an open wizard refuses, since an import can replace one that
    /// cannot be read. Neither a save nor a deletion can make such a card readable.
    pub(super) fn recheck_new_chat_cards(&self, cx: &mut Context<Self>) {
        let (Some(wizard), Some(location)) = (&self.new_chat, self.database_location()) else {
            return;
        };
        let reading = read_database(cx, location, unreadable_cards);
        let wizard = wizard.downgrade();
        cx.spawn(async move |_, cx| match reading.await {
            Ok(unreadable) => {
                wizard
                    .update(cx, |wizard, cx| wizard.refuse_cards(unreadable, cx))
                    .ok();
            }
            Err(error) => {
                tracing::error!(error = %error_chain(error.as_ref()), "app_view.new_chat_cards");
            }
        })
        .detach();
    }

    /// Lists the characters among `entries` in an open wizard, which the Library covers while it
    /// changes them.
    pub(super) fn relist_new_chat(
        &self,
        entries: &anyhow::Result<LibraryEntries>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let (Some(wizard), Ok(entries)) = (&self.new_chat, entries) {
            let characters = entries.characters.clone();
            wizard.update(cx, |wizard, cx| {
                wizard.list_characters(characters, window, cx);
            });
        }
    }
}

fn fail_new_chat(wizard: &Entity<NewChatWizard>, error: &anyhow::Error, cx: &mut Context<AppView>) {
    tracing::error!(error = %error_chain(error.as_ref()), "app_view.new_chat");
    wizard.update(cx, |wizard, cx| wizard.fail(format!("{error:#}"), cx));
}
