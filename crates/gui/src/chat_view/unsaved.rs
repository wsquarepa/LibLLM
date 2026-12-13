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
use super::turn;

/// Why the chat does not do what would take the place of the open edit.
pub const EDIT_IS_OPEN: &str = "Save or cancel the open edit first.";

/// Something that is not stored.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Unsaved {
    /// What the open edit reads.
    Edit(String),
    Reply(Box<UnsavedReply>),
}

impl Unsaved {
    pub(crate) fn title(&self) -> &'static str {
        match self {
            Self::Edit(_) => "The edit is not saved",
            Self::Reply(_) => "The reply is not saved",
        }
    }

    /// How to keep it, for a window that did not close because of it.
    pub(crate) fn kept_by(&self) -> &'static str {
        match self {
            Self::Edit(_) => "To keep it, save or send it in the chat.",
            Self::Reply(_) => "To keep it, choose Save under it in the chat.",
        }
    }
}

impl ChatView {
    /// What is not stored of the session shown: the edit, then the reply.
    fn all_unsaved(&self, cx: &App) -> impl Iterator<Item = Unsaved> + use<> {
        let edit = self.unsaved_edit(cx).map(Unsaved::Edit);
        let reply = self.unsaved_reply.clone().map(Box::new).map(Unsaved::Reply);
        edit.into_iter().chain(reply)
    }

    /// The first thing of the session shown that is not stored, if any.
    pub(crate) fn unsaved(&self, cx: &App) -> Option<Unsaved> {
        self.all_unsaved(cx).next()
    }

    pub(crate) fn discard(
        &mut self,
        unsaved: &Unsaved,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match unsaved {
            Unsaved::Edit(_) => self.end_edit(window, cx),
            Unsaved::Reply(_) => {
                self.unsaved_reply = None;
                self.forget_draft(window, cx);
            }
        }
        cx.notify();
    }

    fn end_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editing = None;
        self.end_composer_edit(window, cx);
    }

    /// Ends the open edit, whose message is no longer shown. Text that is not stored is reported.
    pub(super) fn drop_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = self.unsaved_edit(cx) {
            let reason = "Its message is no longer shown.";
            turn::report_lost("An edit is not saved", reason, &text, window, cx);
        }
        self.end_edit(window, cx);
    }

    /// The first thing that is not stored and that no close of the window was refused for yet.
    pub(crate) fn refuses_close(&self, cx: &App) -> Option<Unsaved> {
        self.all_unsaved(cx)
            .find(|unsaved| !self.refused_close.contains(unsaved))
    }

    pub(crate) fn close_was_refused(&mut self, unsaved: Unsaved) {
        self.refused_close.push(unsaved);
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
