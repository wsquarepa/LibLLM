//! Opening the new-chat wizard, and the database work behind what it offers and creates.

use adamantine_app::characters;
use adamantine_app::data_dir::Database;
use adamantine_app::sampling_presets;
use adamantine_app::sessions_store::{self, NewChat, SessionStoreError};
use gpui::{Context, Entity, Window, prelude::*, px};
use gpui_component::WindowExt as _;
use gpui_component::dialog::DialogEntrance;

use super::AppView;
use crate::new_chat::{ChosenChat, DIALOG_WIDTH, NewChatOffer, NewChatWizard, WizardEvent};
use crate::tokio_bridge;

fn read_offer(db: &Database) -> Result<NewChatOffer, SessionStoreError> {
    Ok(NewChatOffer {
        characters: characters::list_library(db)?.characters,
        cards: characters::list_characters(db)?,
        personas: characters::list_personas(db)?,
        presets: sampling_presets::list(db)?,
    })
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
            read_offer(&db)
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
            let offer = match reading.await {
                Ok(read) => read.map_err(|error| error.to_string()),
                Err(error) => Err(error.to_string()),
            };
            if let Err(error) = &offer {
                tracing::error!(error = %error, "app_view.new_chat_offer");
            }
            this.update_in(cx, |view, window, cx| {
                let pictures = match &offer {
                    Ok(offer) => view.role_pictures(&[], &offer.personas).personas,
                    Err(_) => Default::default(),
                };
                loading
                    .update(cx, |wizard, cx| wizard.load(offer, pictures, window, cx))
                    .ok();
            })
            .ok();
        })
        .detach();
    }

    fn forget_new_chat(&mut self) {
        self.new_chat = None;
        self._new_chat_subscription = None;
    }

    /// Stores the chat the wizard asked for, then closes the wizard and opens it. A chat that
    /// cannot be stored leaves the wizard open with the reason.
    fn create_chosen_chat(
        &mut self,
        wizard: &Entity<NewChatWizard>,
        chosen: &ChosenChat,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.store_chat(chosen) {
            Ok(id) => {
                // Closing the dialog this way runs none of its close handlers.
                self.forget_new_chat();
                window.close_dialog(cx);
                if let Some(sessions) = self.list_sessions(cx) {
                    self.open_session(Some(id), sessions, cx);
                }
            }
            Err(message) => {
                tracing::error!(error = %message, "app_view.new_chat");
                wizard.update(cx, |wizard, cx| wizard.fail(message, cx));
            }
        }
    }

    fn store_chat(&mut self, chosen: &ChosenChat) -> Result<String, String> {
        let saved = adamantine_config::load().map_err(|error| error.to_string())?;
        let db = self
            .session
            .database
            .as_mut()
            .ok_or("The data directory is not open.")?;
        let template = characters::context_preset(db, &saved).map_err(|error| error.to_string())?;
        let chat = NewChat {
            character: &chosen.character,
            persona: chosen.persona.as_deref(),
            sampling_preset: chosen.sampling_preset,
        };
        sessions_store::create_chat(db, &chat, &template).map_err(|error| error.to_string())
    }
}
