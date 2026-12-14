//! What the chat holds that is not stored: the text of the open edit, and a reply that could not
//! be stored. The chat refuses what would take an edit's place, and the owner asks before it
//! leaves the session or closes the window over either. What goes all the same is reported with
//! its text: a reply with the next request or a Branch switch, and an edit whose message is gone.
//! A message typed and not sent stays with its session, so only closing the window asks about it.

use adamantine_app::chat::{self, UnsavedReply};
use adamantine_storage::db::Database;
use gpui::{App, Context, Window};

use super::row_edit::RowEdit;
use super::{ChatView, Failure, TurnState, unsent};
use crate::app_view::feedback;

/// Why the chat does not do what would take the place of the open edit.
pub const EDIT_IS_OPEN: &str = "Save or cancel the open edit first.";

/// How far what a Save stores has got. Nothing else that stores messages starts before it ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Progress {
    NotSaving,
    Saving,
    /// It is stored, and the chat shows it once the owner has read the session again.
    Stored,
}

const HOW_TO_KEEP_UNSAVED: &str = "To keep it, choose Save or Send in the session. Closing the \
    window again does not save it.";

/// What the window stays open for, and how the user keeps it.
pub(crate) struct CloseRefusal {
    pub(crate) title: &'static str,
    pub(crate) report: String,
}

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
        match (save, &mut self.open.turn) {
            (Save::Edit(edit), _) => self.edit_save_ended(edit, saved, cx),
            (
                Save::Reply(saved_reply),
                TurnState::Unsaved {
                    reply, progress, ..
                },
            ) if reply == saved_reply => {
                let retry = self.open.failure.take().and_then(|failure| failure.retry);
                *progress = match saved {
                    Ok(()) => Progress::Stored,
                    Err(reason) => {
                        let reason = format!("The reply could not be saved: {reason}");
                        self.open.failure = Some(Failure::plain(reason, retry));
                        Progress::NotSaving
                    }
                };
            }
            (Save::Reply(_), _) => {}
        }
        cx.notify();
    }

    /// What is not stored of the session shown: the edit, then the reply.
    pub(crate) fn all_unsaved(&self, cx: &App) -> impl Iterator<Item = Unsaved> + use<> {
        let edit = self.unsaved_edit(cx).map(Unsaved::Edit);
        let reply = self.open.turn.unsaved_reply();
        let reply = reply.map(|reply| Unsaved::Reply(Box::new(reply.clone())));
        edit.into_iter().chain(reply)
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
                if matches!(self.open.turn, TurnState::Unsaved { .. }) {
                    self.open.turn = TurnState::Idle;
                }
            }
        }
        cx.notify();
    }

    fn end_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open.editing = None;
        self.end_composer_edit(window, cx);
    }

    /// Ends the open edit, whose message is no longer shown. Text that is not stored is reported.
    pub(super) fn drop_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = self.unsaved_edit(cx) {
            let report = format!("Its message is no longer shown.\n\n{text}");
            feedback::failure("An edit is not saved", report, window, cx);
        }
        self.end_edit(window, cx);
    }

    /// Refuses a close of the window once for each thing that is not stored, then once for all the
    /// messages that are not sent, and again when one of them changes. Returns what it is refused for now.
    pub(crate) fn refuse_close(&mut self, cx: &App) -> Option<CloseRefusal> {
        let unsaved = self
            .all_unsaved(cx)
            .find(|unsaved| !self.open.refused_close.contains(unsaved));
        if let Some(unsaved) = unsaved {
            let title = unsaved.title();
            self.open.refused_close.push(unsaved);
            let report = HOW_TO_KEEP_UNSAVED.to_owned();
            return Some(CloseRefusal { title, report });
        }
        let unsent = self.messages_at_risk(cx);
        let already_refused = |message| self.close_refused_for.contains(message);
        if unsent.iter().all(already_refused) {
            return None;
        }
        let report = unsent::how_to_keep(&unsent);
        self.close_refused_for = unsent;
        Some(CloseRefusal {
            title: "A message is not sent",
            report,
        })
    }

    pub(crate) fn has_unsaved_edit(&self, cx: &App) -> bool {
        self.unsaved_edit(cx).is_some()
    }

    /// The text of the open edit, when it differs from what is stored.
    fn unsaved_edit(&self, cx: &App) -> Option<String> {
        self.open
            .editing
            .as_ref()
            .and_then(|editing| editing.unsaved_text(cx))
            .or_else(|| self.unsaved_composer_edit(cx))
    }
}
