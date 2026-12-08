//! Opening Edit group… for the open group, and the database work behind what it shows and
//! stores.

use std::collections::HashSet;

use adamantine_app::characters;
use adamantine_app::sessions_store::{self, GroupEdit, SessionStoreError};
use adamantine_core::character::CharacterId;
use adamantine_core::text::error_chain;
use adamantine_storage::db::Database;
use gpui::{AppContext as _, Context, Entity, Window};
use gpui_component::WindowExt as _;

use super::AppView;
use super::roles::{StoredPicture, read_pictures};
use super::worker::read_database;
use crate::dialog_controls::modal_frame;
use crate::edit_group::{EditGroupDialog, EditGroupEvent, GroupChoices, StoredGroup};
use crate::new_chat::DIALOG_MINIMUM_SIZE;

/// The stored group `id` as the dialog opens with it, without its pictures, and the pictures of
/// every stored character. A deleted member, which only a group stored before a deletion left
/// every cast can hold, is left out and logged, so a Save takes it out of the cast.
fn read_group(
    db: &Database,
    id: &str,
    live: &HashSet<String>,
) -> Result<(StoredGroup, Vec<StoredPicture<CharacterId>>), SessionStoreError> {
    let session = db.load_session_cast(id)?;
    let mut members = Vec::with_capacity(session.characters.len());
    for member in &session.characters {
        let card = db.resolve_character(&member.id)?;
        if card.deleted {
            tracing::warn!(session_id = id, character_id = %member.id, "app_view.cast_member_deleted");
            continue;
        }
        members.push((member.id.clone(), card.name, member.talkativeness));
    }
    let characters = characters::list_characters(db)?;
    let pictures = read_pictures(db, characters.iter().map(|entry| &entry.id), live);
    let group = StoredGroup {
        members,
        chat_mode: session.chat_mode,
        scenario: session.scenario.unwrap_or_default(),
        characters,
        pictures: Default::default(),
    };
    Ok((group, pictures))
}

impl AppView {
    /// The Edit group… dialog, while it is open.
    pub fn edit_group_dialog(&self) -> Option<&Entity<EditGroupDialog>> {
        self.edit_group.as_ref()
    }

    /// Opens Edit group… for the group `id` and reads the group into it off the foreground. A
    /// request made while the dialog is open is dropped.
    pub(super) fn open_edit_group(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.edit_group.is_some() {
            return;
        }
        let Some(location) = self.database_location() else {
            return;
        };
        let live = self.portraits.live_keys();
        let session_id = id.to_owned();
        let reading = read_database(cx, location, move |db| read_group(db, &session_id, &live));

        let dialog = cx.new(|cx| EditGroupDialog::new(window, cx));
        let session_id = id.to_owned();
        self._edit_group_subscription = Some(cx.subscribe_in(
            &dialog,
            window,
            move |view, dialog, event: &EditGroupEvent, window, cx| match event {
                EditGroupEvent::Save(choices) => {
                    view.store_group_edit(dialog, &session_id, choices.clone(), cx);
                }
                EditGroupEvent::Cancel => view.close_edit_group(dialog, window, cx),
            },
        ));
        let content = dialog.clone();
        let leaving = dialog.downgrade();
        let this = cx.weak_entity();
        window.open_dialog(cx, move |frame, window, cx| {
            let closed = this.clone();
            let leaving = leaving.clone();
            modal_frame(frame, DIALOG_MINIMUM_SIZE, content.clone(), window, cx)
                .on_cancel(move |_, window, cx| {
                    leaving
                        .update(cx, |dialog, cx| dialog.dismissed(window, cx))
                        .unwrap_or(true)
                })
                .on_close(move |_, _, cx| {
                    closed.update(cx, |view, _| view.forget_edit_group()).ok();
                })
        });
        window.focus(&dialog.read(cx).initial_focus(cx), cx);
        let loading = dialog.downgrade();
        self.edit_group = Some(dialog);
        cx.spawn_in(window, async move |this, cx| {
            let read = reading.await;
            if let Err(error) = &read {
                tracing::error!(error = %error_chain(error.as_ref()), "app_view.edit_group_read");
            }
            this.update_in(cx, |view, window, cx| {
                let stored = read.map(|(mut group, pictures)| {
                    group.pictures = view.cache_pictures(pictures);
                    group
                });
                loading
                    .update(cx, |dialog, cx| dialog.load(stored, window, cx))
                    .ok();
            })
            .ok();
        })
        .detach();
    }

    fn forget_edit_group(&mut self) {
        self.edit_group = None;
        self._edit_group_subscription = None;
    }

    /// Closes `dialog` if it is still the one open.
    fn close_edit_group(
        &mut self,
        dialog: &Entity<EditGroupDialog>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.edit_group.as_ref() == Some(dialog) {
            // Closing the dialog this way runs none of its close handlers.
            self.forget_edit_group();
            window.close_dialog(cx);
        }
    }

    /// Stores what `dialog` asks for as the cast and settings of the group `id`, then closes it
    /// and shows the group again. A change that cannot be stored leaves the dialog open with the
    /// reason. The write is a session write, so a request the chat starts meanwhile waits for it,
    /// and a running turn chain picks it up at its next speaker choice.
    fn store_group_edit(
        &mut self,
        dialog: &Entity<EditGroupDialog>,
        id: &str,
        choices: GroupChoices,
        cx: &mut Context<Self>,
    ) {
        let id = id.to_owned();
        let stored = dialog.downgrade();
        let failed = dialog.downgrade();
        self.write_sessions(
            "edit_group",
            move |db| {
                let edit = GroupEdit {
                    members: &choices.members,
                    talkativeness: &choices.talkativeness,
                    chat_mode: choices.chat_mode,
                    scenario: Some(&choices.scenario),
                };
                sessions_store::edit_group(db, &id, &edit)
            },
            move |view, (), cx| {
                if let Some(dialog) = stored.upgrade() {
                    view.close_stored_edit_group(&dialog, cx);
                }
                view.refresh_open_session(cx);
            },
            move |_, message, cx| {
                failed
                    .update(cx, |dialog, cx| dialog.fail(message, cx))
                    .ok();
            },
            cx,
        );
    }

    fn close_stored_edit_group(
        &mut self,
        dialog: &Entity<EditGroupDialog>,
        cx: &mut Context<Self>,
    ) {
        if self.edit_group.as_ref() != Some(dialog) {
            return;
        }
        self.forget_edit_group();
        // Closing the dialog this way runs none of its close handlers.
        cx.update_window(self.window, |_, window, cx| window.close_dialog(cx))
            .ok();
    }
}
