//! Opening the new-chat wizard, and the database work behind what it offers and creates.

use std::collections::HashMap;
use std::sync::Arc;

use adamantine_app::characters::{self, LibraryEntries};
use adamantine_app::group_cast::validate_cast;
use adamantine_app::sessions_store::{self, NewChat, NewGroup, SessionStoreError};
use adamantine_config::ConfigError;
use adamantine_core::character::CharacterId;
use adamantine_core::persona::PersonaId;
use adamantine_core::text::error_chain;
use adamantine_storage::db::Database;
use gpui::{Context, Entity, Image, Window, prelude::*};
use gpui_component::WindowExt as _;

use super::roles::read_pictures;
use super::sessions::{Opening, SessionWrite};
use super::work::Read;
use super::{AppView, Modal, feedback};
use crate::dialog_controls::modal_frame;
use crate::library::{EditorStart, PresetDraft};
use crate::new_chat::{
    ChosenCast, ChosenChat, DIALOG_MINIMUM_SIZE, NewChatOffer, NewChatWizard, WizardEvent,
};

const NOT_STARTED: &str = "Could not start a new session";

fn read_offer(db: &Database) -> Result<NewChatOffer, SessionStoreError> {
    let library = characters::list_library(db)?;
    Ok(NewChatOffer {
        characters: library.characters,
        unreadable: unreadable_cards(db)?,
        personas: characters::list_personas(db)?,
        persona_entries: library.personas,
        presets: db.list_sampling_presets()?,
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
        self.new_chat.as_ref().map(|modal| &modal.view)
    }

    /// Reads the saved config and what the wizard offers off the foreground, then opens the
    /// wizard with both, so that its first frame is complete, unless another dialog took over
    /// meanwhile. A config that cannot be read refuses the chat in the sidebar, and an offer
    /// that cannot be read says why in a toast. A request made while the wizard is open is
    /// dropped.
    pub(super) fn open_new_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.new_chat.is_some() || self.session.open.is_none() {
            return;
        }
        let returns_focus = self.focus_after_modal(window, cx);
        let config_path = self.config_path(cx);
        let live = self.portraits.live_keys();
        self.read(
            Read::NewChat,
            move |db| -> anyhow::Result<_> {
                let saved = adamantine_config::load_at(&config_path)?;
                let offer = read_offer(db)?;
                let pictures =
                    read_pictures(db, offer.personas.iter().map(|persona| &persona.id), &live);
                Ok((saved.default_persona, offer, pictures))
            },
            move |view, read, window, cx| match read {
                Ok((default_persona, offer, pictures)) => {
                    let pictures = view.cache_pictures(pictures);
                    // The dialog hands the focus back to whatever holds it as it opens.
                    if !window.has_active_dialog(cx) {
                        window.focus(&returns_focus, cx);
                        view.show_new_chat(default_persona, offer, pictures, window, cx);
                    }
                }
                Err(error) if error.is::<ConfigError>() => {
                    tracing::error!(error = %error_chain(error.as_ref()), "app_view.new_chat_config");
                    view.fail_in_sidebar(format!("{error:#}"), cx);
                }
                Err(error) => {
                    tracing::error!(error = %error_chain(error.as_ref()), "app_view.new_chat_offer");
                    feedback::failure(
                        NOT_STARTED,
                        format!("{error:#}"),
                        window,
                        cx,
                    );
                }
            },
            cx,
        );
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
        let events = cx.subscribe_in(
            &wizard,
            window,
            |view, wizard, event: &WizardEvent, window, cx| match event {
                WizardEvent::LoadPictures(requests) => {
                    view.load_card_pictures(wizard, requests.clone(), cx);
                }
                WizardEvent::CheckCast(members) => {
                    view.check_wizard_cast(wizard, members.clone(), cx);
                }
                WizardEvent::Create(chosen) => {
                    let (wizard, chosen) = (wizard.clone(), chosen.clone());
                    view.leave_session(
                        move |view, window, cx| {
                            view.create_chosen_chat(&wizard, chosen.clone(), window, cx);
                        },
                        window,
                        cx,
                    );
                }
                WizardEvent::StartWithoutCharacter => {
                    let wizard = wizard.clone();
                    view.leave_session(
                        move |view, window, cx| {
                            view.close_new_chat(&wizard, window, cx);
                            view.create_session(cx);
                        },
                        window,
                        cx,
                    );
                }
                WizardEvent::ImportCharacter => view.choose_import_files(None, window, cx),
                WizardEvent::CreateCharacter => view.open_new_character_editor(window, cx),
                WizardEvent::NewSamplingPreset => {
                    view.preset_for_wizard = Some(wizard.downgrade());
                    let blank = EditorStart::Unsaved(PresetDraft::default());
                    view.open_preset_editor(blank, window, cx);
                }
            },
        );
        let content = wizard.clone();
        let this = cx.weak_entity();
        let dialog = window.open_dialog(cx, move |dialog, window, cx| {
            let closed = this.clone();
            modal_frame(dialog, DIALOG_MINIMUM_SIZE, content.clone(), window, cx).on_close(
                move |_, _, cx| {
                    closed.update(cx, |view, _| view.new_chat = None).ok();
                },
            )
        });
        window.focus(&wizard.read(cx).step_focus(cx), cx);
        self.new_chat = Some(Modal {
            view: wizard,
            dialog,
            _events: events,
        });
    }

    /// Reads the cards of `members` off the foreground and tells the wizard whether they can
    /// make a group.
    fn check_wizard_cast(
        &mut self,
        wizard: &Entity<NewChatWizard>,
        members: Vec<CharacterId>,
        cx: &mut Context<Self>,
    ) {
        if self.session.open.is_none() {
            return;
        }
        let checked = members.clone();
        let wizard = wizard.downgrade();
        self.read(
            Read::WizardCast,
            move |db| {
                validate_cast(db, &checked, &HashMap::new())?;
                Ok::<_, SessionStoreError>(())
            },
            move |_, checked, _, cx| {
                let problem = checked.err().map(|error| {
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
            },
            cx,
        );
    }

    /// Stores the chat the wizard asked for off the foreground, then closes the wizard and opens
    /// it. A chat that cannot be stored leaves the wizard open with the reason, which a toast gives
    /// when the wizard was closed meanwhile.
    fn create_chosen_chat(
        &mut self,
        wizard: &Entity<NewChatWizard>,
        chosen: ChosenChat,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        wizard.update(cx, |wizard, cx| wizard.wait_for_chat(window, cx));
        let stored = wizard.clone();
        let failed = wizard.clone();
        self.write_sessions(
            "create_chat",
            SessionWrite::CreateChat(wizard.entity_id()),
            move |db| store_chat(db, &chosen),
            move |view, id, window, cx| view.open_new_chat_stored(&stored, id, window, cx),
            move |view, message, window, cx| {
                if view.new_chat_wizard() == Some(&failed) {
                    failed.update(cx, |wizard, cx| wizard.fail(message, window, cx));
                } else {
                    feedback::failure(NOT_STARTED, message, window, cx);
                }
            },
            cx,
        );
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
        if let Some(modal) = self.new_chat.take_if(|modal| modal.view == *wizard) {
            modal.close(window, cx);
            self.focus_shown_chat(window, cx);
        }
    }

    /// Reads again which cards an open wizard refuses, since an import can replace one that
    /// cannot be read. Neither a save nor a deletion can make such a card readable.
    pub(super) fn recheck_new_chat_cards(&mut self, cx: &mut Context<Self>) {
        if self.session.open.is_none() {
            return;
        }
        let Some(wizard) = self.new_chat_wizard().map(Entity::downgrade) else {
            return;
        };
        self.read(
            Read::UnreadableCards,
            unreadable_cards,
            move |_, unreadable, _, cx| match unreadable {
                Ok(unreadable) => {
                    wizard
                        .update(cx, |wizard, cx| wizard.refuse_cards(unreadable, cx))
                        .ok();
                }
                Err(error) => {
                    tracing::error!(error = %error_chain(error.as_ref()), "app_view.new_chat_cards");
                }
            },
            cx,
        );
    }

    /// Lists the characters among `entries` in an open wizard, which the Library covers while it
    /// changes them.
    pub(super) fn relist_new_chat(
        &self,
        entries: &anyhow::Result<LibraryEntries>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let (Some(wizard), Ok(entries)) = (self.new_chat_wizard(), entries) {
            let characters = entries.characters.clone();
            wizard.update(cx, |wizard, cx| {
                wizard.list_characters(characters, window, cx);
            });
        }
    }
}
