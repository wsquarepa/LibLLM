//! What the chat holds that is not stored: the text of the open edit, and a reply that could not
//! be stored. The chat refuses what would take an edit's place, and the owner asks before it
//! leaves the session or closes the window over either. What goes all the same is reported with
//! its text: a reply with the next request or a Branch switch, and an edit whose message is gone.

use adamantine_app::chat::{self, UnsavedReply};
use adamantine_storage::db::Database;
use gpui::{App, Context, Window};

use super::row_edit::RowEdit;
use super::{ChatView, Failure, turn};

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

/// What a Save stores.
#[derive(Clone, Debug, PartialEq)]
pub enum Save {
    Edit(RowEdit),
    Reply(Box<UnsavedReply>),
}

impl Save {
    pub(crate) fn store(&self, db: &mut Database) -> anyhow::Result<()> {
        match self {
            Self::Edit(edit) => edit.store(db),
            Self::Reply(reply) => Ok(chat::store_unsaved_reply(db, reply).map(drop)?),
        }
    }
}

impl ChatView {
    /// Takes in that `save` was stored, or why it was not, unless what it stores is no longer on
    /// screen.
    pub(crate) fn save_ended(
        &mut self,
        save: &Save,
        saved: Result<(), String>,
        cx: &mut Context<Self>,
    ) {
        match (save, saved) {
            (Save::Edit(edit), saved) => self.edit_save_ended(edit, saved, cx),
            (Save::Reply(reply), _) if self.unsaved_reply.as_ref() != Some(reply) => {}
            (Save::Reply(_), Ok(())) => {
                self.unsaved_reply = None;
                self.failure = None;
                self.awaiting_reload = true;
            }
            (Save::Reply(_), Err(reason)) => {
                self.saving_reply = false;
                let retry = self.failure.take().and_then(|failure| failure.retry);
                let reason = format!("The reply could not be saved: {reason}");
                self.failure = Some(Failure::plain(reason, retry));
            }
        }
        cx.notify();
    }

    /// What is not stored of the session shown: the edit, then the reply.
    fn all_unsaved(&self, cx: &App) -> impl Iterator<Item = Unsaved> + use<> {
        let edit = self.unsaved_edit(cx).map(Unsaved::Edit);
        let reply = self.unsaved_reply.clone().map(Unsaved::Reply);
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
            self.show_note(EDIT_IS_OPEN, cx);
        }
        kept
    }
}
