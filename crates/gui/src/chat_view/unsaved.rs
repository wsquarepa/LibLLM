//! What the chat holds that is not stored: the text of the open edit, and a reply that could not
//! be stored. The chat refuses what would take an edit's place, and the owner asks before it
//! leaves the session or closes the window over either. What goes all the same is reported with
//! its text: a reply with the next request or a Branch switch, and an edit whose message is gone.
//! A message typed and not sent stays with its session, so only closing the window asks about it.

use adamantine_app::chat::{self, UnsavedReply};
use adamantine_app::settings::SettingChange;
use adamantine_core::author_note::AuthorNote;
use adamantine_storage::db::Database;
use gpui::{App, Context, Window};

use super::row_edit::{Editing, RowEdit};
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
#[derive(Clone, Default)]
pub(crate) struct Unkept {
    /// The id of the session shown, with what is not stored of it.
    pub(crate) unsaved: Vec<(Option<String>, Unsaved)>,
    pub(super) unsent: Vec<AtRisk>,
    /// What the close itself tried to store in vain, which the chat knows nothing of.
    pub(crate) refused: Refused,
}

/// The author's notes and settings whose last write failed. It has no `Debug`, since a setting can
/// be a password or token.
#[derive(Clone, Default)]
pub(crate) struct Refused {
    /// Each with the id of its session.
    pub(crate) notes: Vec<(String, AuthorNote)>,
    pub(crate) settings: Vec<SettingChange>,
}

impl Refused {
    /// The note of `session` was stored, or is about to be written again.
    pub(crate) fn forget_note(&mut self, session: &str) {
        self.notes.retain(|(refused, _)| refused != session);
    }

    pub(crate) fn add_note(&mut self, session: String, note: AuthorNote) {
        self.forget_note(&session);
        self.notes.push((session, note));
    }

    /// The setting called `field` was saved, or is about to be written again.
    pub(crate) fn forget_setting(&mut self, field: &str) {
        self.settings.retain(|refused| refused.field() != field);
    }

    pub(crate) fn add_setting(&mut self, change: SettingChange) {
        self.forget_setting(change.field());
        self.settings.push(change);
    }

    fn is_within(&self, other: &Self) -> bool {
        self.notes.iter().all(|note| other.notes.contains(note))
            && self
                .settings
                .iter()
                .all(|change| other.settings.contains(change))
    }
}

impl Unkept {
    pub(crate) fn is_within(&self, other: &Self) -> bool {
        self.unsaved.iter().all(|lost| other.unsaved.contains(lost))
            && self.unsent.iter().all(|lost| other.unsent.contains(lost))
            && self.refused.is_within(&other.refused)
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
            feedback::failure_to_go_by("An edit is not saved", report, window, cx);
        }
        self.end_edit(window, cx);
    }

    /// Everything of the chat that closing the window would lose now. An edit or a reply on its way
    /// to the database is left out, since a close waits for it.
    pub(crate) fn unkept(&self, cx: &App) -> Unkept {
        let session = self.open_session_id();
        let is_saving = |unsaved: &Unsaved| match unsaved {
            Unsaved::Edit(_) => self.open.editing.as_ref().is_some_and(Editing::is_saving),
            Unsaved::Reply(_) => self.open.turn.is_saving_reply(),
        };
        Unkept {
            unsaved: self
                .all_unsaved(cx)
                .filter(|unsaved| !is_saving(unsaved))
                .map(|unsaved| (session.clone(), unsaved))
                .collect(),
            unsent: self.messages_at_risk(cx),
            refused: Refused::default(),
        }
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
