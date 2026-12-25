//! What the chat holds that is not stored: the text of the open edit, and a reply that could not
//! be stored. The chat refuses what would take an edit's place, and the owner asks before it
//! leaves the session or closes the window over either. What goes all the same is reported with
//! its text: a reply with the next request or a Branch switch, and an edit whose message is gone.
//! A message typed and not sent stays with its session, so only closing the window asks about it.

use adamantine_app::chat::{self, UnsavedReply};
use adamantine_storage::db::Database;
use gpui::{App, Context, Window};

use super::row_edit::RowEdit;
use super::unsent::AtRisk;
use super::{ChatView, Failure, TurnState};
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

/// What closing the window would lose.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Unkept {
    /// The id of the session shown, with what is not stored of it.
    pub(crate) unsaved: Vec<(Option<String>, Unsaved)>,
    pub(super) unsent: Vec<AtRisk>,
}

impl Unkept {
    fn is_within(&self, other: &Self) -> bool {
        self.unsaved.iter().all(|lost| other.unsaved.contains(lost))
            && self.unsent.iter().all(|lost| other.unsent.contains(lost))
    }

    /// The sessions a message was typed in and not sent, by id. `None` is the start screen.
    pub(crate) fn unsent_in(&self) -> impl Iterator<Item = Option<&str>> {
        self.unsent.iter().map(|(session, ..)| session.as_deref())
    }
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

    pub(crate) fn noun(&self) -> &'static str {
        match self {
            Self::Edit(_) => "edit",
            Self::Reply(_) => "reply",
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
                self.open.failure = None;
                *progress = match saved {
                    Ok(()) => Progress::Stored,
                    Err(reason) => {
                        let reason = format!("The reply could not be saved: {reason}");
                        self.open.failure = Some(Failure::plain(reason, None));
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

    /// Everything that closing the window would lose now, unless the user agreed to lose all of it.
    /// While a write is under way (`writing`) what is not stored may be what it stores, so only the
    /// messages count.
    pub(crate) fn unkept(&self, writing: bool, cx: &App) -> Option<Unkept> {
        let session = self.open_session_id();
        let unsaved = (!writing).then(|| self.all_unsaved(cx));
        let unkept = Unkept {
            unsaved: unsaved
                .into_iter()
                .flatten()
                .map(|unsaved| (session.clone(), unsaved))
                .collect(),
            unsent: self.messages_at_risk(cx),
        };
        (!unkept.is_within(&self.given_up)).then_some(unkept)
    }

    /// Takes in that the user agreed to lose `unkept`, and nothing else, with the window.
    pub(crate) fn give_up(&mut self, unkept: Unkept) {
        self.given_up = unkept;
    }

    /// Takes in that the window stays, and returns what the user had agreed to lose with it.
    pub(crate) fn keep_all(&mut self) -> Unkept {
        std::mem::take(&mut self.given_up)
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
