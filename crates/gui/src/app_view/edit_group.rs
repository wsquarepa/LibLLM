//! Opening Edit group… for the open group, and the database work behind what it shows and
//! stores.

use std::collections::HashSet;

use adamantine_app::characters;
use adamantine_app::sessions_store::{self, GroupEdit, SessionStoreError};
use adamantine_core::character::CharacterId;
use adamantine_core::text::error_chain;
use adamantine_storage::db::Database;
use gpui::{AppContext as _, Context, Entity, FocusHandle, Window};
use gpui_component::WindowExt as _;

use super::roles::{StoredPicture, read_pictures};
use super::sessions::SessionWrite;
use super::work::Read;
use super::{AppView, feedback};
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

    /// Reads the group `id` off the foreground, then opens Edit group… on it, so that the
    /// dialog's first frame is complete. A group that cannot be read says why in a toast. A
    /// request made while the dialog is open is dropped.
    pub(super) fn open_edit_group(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.edit_group.is_some() || self.session.open.is_none() {
            return;
        }
        let returns_focus = self.focus_after_modal(window, cx);
        let live = self.portraits.live_keys();
        let session_id = id.to_owned();
        let read_id = session_id.clone();
        self.read(
            Read::EditGroup,
            move |db| read_group(db, &read_id, &live),
            move |view, read, window, cx| match read {
                Ok((group, pictures)) => {
                    view.show_edit_group(session_id, group, pictures, &returns_focus, window, cx);
                }
                Err(error) => {
                    tracing::error!(error = %error_chain(error.as_ref()), "app_view.edit_group_read");
                    feedback::failure("Could not open the group", format!("{error:#}"), window, cx);
                }
            },
            cx,
        );
    }

    /// Opens the dialog on `group`, unless another dialog or session took over while it was
    /// read.
    fn show_edit_group(
        &mut self,
        session_id: String,
        mut group: StoredGroup,
        pictures: Vec<StoredPicture<CharacterId>>,
        returns_focus: &FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if window.has_active_dialog(cx) || self.open_session_id() != Some(session_id.as_str()) {
            return;
        }
        group.pictures = self.cache_pictures(pictures);
        let dialog = cx.new(|cx| EditGroupDialog::new(group, window, cx));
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
        // The dialog hands the focus back to whatever holds it as it opens.
        window.focus(returns_focus, cx);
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
        self.edit_group = Some(dialog);
    }

    pub(super) fn forget_edit_group(&mut self) {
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
    /// reason, which a toast gives when the dialog was closed meanwhile. The write is a session
    /// write, so a request the chat starts meanwhile waits for it, and a running turn chain picks
    /// it up at its next speaker choice.
    fn store_group_edit(
        &mut self,
        dialog: &Entity<EditGroupDialog>,
        id: &str,
        choices: GroupChoices,
        cx: &mut Context<Self>,
    ) {
        let id = id.to_owned();
        let stored = dialog.clone();
        let failed = dialog.clone();
        let asked = SessionWrite::EditGroup {
            session: id.clone(),
            choices: choices.clone(),
        };
        self.write_sessions(
            "edit_group",
            asked,
            move |db| {
                let edit = GroupEdit {
                    members: &choices.members,
                    talkativeness: &choices.talkativeness,
                    chat_mode: choices.chat_mode,
                    scenario: Some(&choices.scenario),
                };
                sessions_store::edit_group(db, &id, &edit)
            },
            move |view, (), window, cx| {
                view.close_edit_group(&stored, window, cx);
                view.refresh_open_session(cx);
            },
            move |view, message, window, cx| {
                if view.edit_group.as_ref() == Some(&failed) {
                    failed.update(cx, |dialog, cx| dialog.fail(message, window, cx));
                } else {
                    feedback::failure("Could not save the group", message, window, cx);
                }
            },
            cx,
        );
    }
}
