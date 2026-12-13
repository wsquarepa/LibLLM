//! Opening Edit group… for the open group, and the database work behind what it shows and
//! stores.

use std::collections::HashSet;

use adamantine_app::characters;
use adamantine_app::sessions_store::{self, GroupEdit, SessionStoreError};
use adamantine_core::character::CharacterId;
use adamantine_core::text::error_chain;
use adamantine_storage::db::Database;
use gpui::{AppContext as _, Context, Entity, EntityId, FocusHandle, Window};
use gpui_component::WindowExt as _;

use super::modals::Modal;
use super::roles::{ReadPicture, read_pictures};
use super::sessions::SessionWrite;
use super::work::Read;
use super::{AppView, feedback};
use crate::edit_group::{EditGroupDialog, EditGroupEvent, GroupChoices, Next, StoredGroup};

/// The stored group `id` as the dialog opens with it, without its pictures, and the pictures of
/// every stored character. A deleted member, which only a group stored before a deletion left
/// every cast can hold, is left out and logged, so a Save takes it out of the cast.
fn read_group(
    db: &Database,
    id: &str,
    live: &HashSet<String>,
) -> Result<(StoredGroup, Vec<ReadPicture<CharacterId>>), SessionStoreError> {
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
    /// Reads the group `id` off the foreground, then opens Edit group… on it, so that the
    /// dialog's first frame is complete. A group that cannot be read says why in a toast. A
    /// request made while the dialog is open is dropped.
    pub(super) fn open_edit_group(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.edit_group_dialog().is_some() || self.session.open.is_none() {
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
                    view.show_edit_group(session_id, group, pictures, returns_focus, window, cx);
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
        pictures: Vec<ReadPicture<CharacterId>>,
        returns_focus: FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let taken = !self.modals.is_empty() || window.has_active_dialog(cx);
        if taken || self.open_session_id() != Some(session_id.as_str()) {
            return;
        }
        group.pictures = self.cache_pictures(pictures);
        let dialog = cx.new(|cx| EditGroupDialog::new(group, window, cx));
        let events = cx.subscribe_in(
            &dialog,
            window,
            move |view, dialog, event: &EditGroupEvent, window, cx| match event {
                EditGroupEvent::Save(choices, next) => {
                    view.store_group_edit(dialog, &session_id, choices.clone(), next.clone(), cx);
                }
                EditGroupEvent::Discard(next) => {
                    view.leave_edit_group(dialog.entity_id(), next.as_ref(), window, cx);
                }
            },
        );
        self.hold_modal(Modal::EditGroup(dialog.clone()), returns_focus, events);
        self.show_modal(dialog.entity_id(), window, cx);
        window.focus(&dialog.read(cx).initial_focus(cx), cx);
    }

    /// Goes on to `next` from the dialog whose view is `id`, if it is still open, and closes it
    /// unless something took its place.
    fn leave_edit_group(
        &mut self,
        id: EntityId,
        next: Option<&Next>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let open = self.edit_group_dialog().map(Entity::entity_id);
        if open != Some(id) {
            return;
        }
        if let Some(next) = next {
            next(self, window, cx);
        }
        self.close_modal(id, window, cx);
    }

    /// Goes on to `next`, which closes Edit group… or opens something in its place, once the
    /// unsaved-changes guard has asked about a change in it.
    pub(super) fn after_edit_group(
        &mut self,
        next: Next,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.group_asks_before(next.clone(), window, cx) {
            next(self, window, cx);
        }
    }

    /// Whether the unsaved-changes guard asks about a change in Edit group… first, and goes on to
    /// `next` itself. See [`EditGroupDialog::asks_before`]. It never asks while
    /// [`Self::holds_screen`]: the question would be over what must not be dismissed.
    pub(super) fn group_asks_before(
        &self,
        next: Next,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.holds_screen(cx) {
            return false;
        }
        self.edit_group_dialog().is_some_and(|dialog| {
            dialog.update(cx, |dialog, cx| dialog.asks_before(Some(next), window, cx))
        })
    }

    /// Stores what `dialog` asks for as the cast and settings of the group `id`, then shows the
    /// group again and leaves the dialog for `next`. A change that cannot be stored leaves the
    /// dialog open with the reason, which a toast gives when the dialog was closed meanwhile. The
    /// write is a session write, so a request the chat starts meanwhile waits for it, and a running
    /// turn chain picks it up at its next speaker choice.
    fn store_group_edit(
        &mut self,
        dialog: &Entity<EditGroupDialog>,
        id: &str,
        choices: GroupChoices,
        next: Option<Next>,
        cx: &mut Context<Self>,
    ) {
        let id = id.to_owned();
        let stored = dialog.entity_id();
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
                view.refresh_open_session(cx);
                view.leave_edit_group(stored, next.as_ref(), window, cx);
            },
            move |view, message, window, cx| {
                if view.edit_group_dialog() == Some(&failed) {
                    failed.update(cx, |dialog, cx| dialog.fail(message, window, cx));
                } else {
                    feedback::failure("Could not save the group", message, window, cx);
                }
            },
            cx,
        );
    }
}
