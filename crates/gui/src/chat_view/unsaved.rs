//! What the chat holds that is not stored: the text of the open edit, and a reply that could not
//! be stored. The chat refuses what would take an edit's place, and the owner asks before it shows
//! another session or closes the window over either. A reply still goes, unasked, with the next
//! request or a branch switch.

use adamantine_app::chat::UnsavedReply;
use adamantine_app::chat::turn::Ask;
use adamantine_core::session::Role;
use gpui::{App, Context, Window};

use super::ChatView;
use super::composer::SAVING_EDIT_REASON;
use super::row_edit::Editing;

/// Why the chat does not do what would take the place of the open edit.
pub const EDIT_IS_OPEN: &str = "Save or cancel the open edit first.";

/// What is not stored, at least one of the two.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Unsaved {
    edit: Option<String>,
    reply: Option<UnsavedReply>,
}

impl Unsaved {
    pub(crate) fn title(&self) -> &'static str {
        match (&self.edit, &self.reply) {
            (Some(_), Some(_)) => "The edit and the reply are not saved",
            (Some(_), None) => "The edit is not saved",
            (None, _) => "The reply is not saved",
        }
    }

    /// How to keep it, for a window that did not close because of it.
    pub(crate) fn kept_by(&self) -> String {
        let edit = self
            .edit
            .as_ref()
            .map(|_| "To keep the edit, save or send it in the chat. ");
        let reply = self
            .reply
            .as_ref()
            .map(|_| "To keep the reply, choose Save under it in the chat. ");
        [edit, reply].into_iter().flatten().collect()
    }
}

impl ChatView {
    /// What is not stored of the session shown, if anything.
    pub(crate) fn unsaved(&self, cx: &App) -> Option<Unsaved> {
        let (edit, reply) = (self.unsaved_edit(cx), self.unsaved_reply.clone());
        (edit.is_some() || reply.is_some()).then_some(Unsaved { edit, reply })
    }

    /// Drops what [`Self::unsaved`] names.
    pub(crate) fn discard_unsaved(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editing = None;
        self.end_composer_edit(window, cx);
        self.forget_draft();
        cx.notify();
    }

    /// What is not stored and no close of the window was refused for yet.
    pub(crate) fn refuses_close(&self, cx: &App) -> Option<Unsaved> {
        self.unsaved(cx)
            .filter(|unsaved| self.refused_close.as_ref() != Some(unsaved))
    }

    pub(crate) fn close_was_refused(&mut self, unsaved: Unsaved) {
        self.refused_close = Some(unsaved);
    }

    pub(crate) fn has_unsaved_edit(&self, cx: &App) -> bool {
        self.unsaved_edit(cx).is_some()
    }

    /// The text of the open edit, when it differs from what is stored.
    fn unsaved_edit(&self, cx: &App) -> Option<String> {
        self.editing
            .as_ref()
            .and_then(|editing| editing.unsaved_text(cx))
            .or_else(|| self.unsaved_composer_edit(cx))
    }

    /// Whether the open edit has changed, and so nothing may take its place, which a note then
    /// says.
    pub(super) fn keeps_open_edit(&mut self, cx: &mut Context<Self>) -> bool {
        let kept = self.has_unsaved_edit(cx);
        if kept {
            let saving = self.editing.as_ref().is_some_and(Editing::is_saving);
            let reason = if saving {
                SAVING_EDIT_REASON
            } else {
                EDIT_IS_OPEN
            };
            self.show_note(reason, cx);
        }
        kept
    }

    /// Whether `ask` would replace the message being edited, whose edit has changed. A note then
    /// says why it is not asked.
    pub(super) fn keeps_edit_from(&mut self, ask: &Ask, cx: &mut Context<Self>) -> bool {
        let edited = self
            .editing
            .as_ref()
            .map(|editing| editing.node_id)
            .or_else(|| self.composer_edit_node())
            .and_then(|node_id| self.row_of(node_id));
        let replaced = self.first_replaced(ask);
        edited
            .zip(replaced)
            .is_some_and(|(edited, replaced)| edited >= replaced)
            && self.keeps_open_edit(cx)
    }

    /// The first of the messages shown that `ask` takes off the branch, with all after it.
    pub(super) fn first_replaced(&self, ask: &Ask) -> Option<usize> {
        match ask {
            Ask::RetryReply(node_id) | Ask::Edit { node_id, .. } => self.row_of(*node_id),
            Ask::Continue => self
                .messages()
                .len()
                .checked_sub(1)
                .filter(|last| self.messages()[*last].role == Role::Assistant),
            Ask::Send { .. } | Ask::Answer { .. } => None,
        }
    }
}
