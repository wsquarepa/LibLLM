//! What Enter does now. [`ChatView::enter_does`] is the one place that decides it: the key that
//! sends, Ctrl/Cmd+Enter, the Send button and the hint under the composer all read it, so that none
//! of them says or does anything else. What it decides on is refused with the reason, what was typed
//! stays, and nothing is queued (D-81).
//!
//! The rows' Retry, the Retry of a failed reply and the "Who speaks next?" banner's buttons ask for
//! a reply without the composer. They are held by [`ChatView::holds_request`], as the commands are.

use std::ops::Range;

use adamantine_app::chat::turn::Ask;
use adamantine_app::sessions::NextSpeaker;
use adamantine_core::character::CharacterId;
use adamantine_core::commands::{self, Action, Input};
use adamantine_core::group_chat::ChatMode;
use adamantine_core::session::Role;
use gpui::{App, Context, Focusable as _, SharedString, Window};

use super::drawer::{Accept, Mention};
use super::row_edit::Editing;
use super::{Asked, ChatView, ChatViewEvent, EDIT_IS_OPEN, TurnState};
use crate::keyboard::MODIFIER_ENTER_LABEL;

const NOT_CONNECTED: &str = "The app is not connected to a server.";

/// What Enter does.
pub(super) enum Does {
    /// Sends this text as a message, or as the new version of the message open in the composer.
    Send(String),
    RunMacro(String),
    OpenStartScreen,
    Retry,
    Continue,
    NextRound,
    /// Puts this text in the composer.
    Fill(String),
    Mention {
        mention: Mention,
        typed: Range<usize>,
    },
    NewMacro,
}

/// Why Enter, or a button that asks for a reply, does nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Blocked {
    /// With why, when the settings the chat needs could not be loaded.
    NotConnected(Option<SharedString>),
    CharacterDeleted,
    Replying,
    SavingReply,
    SavingEdit,
    MovingBranch,
    Condensing,
    OpeningSession,
    ReadingFiles,
    Empty,
    EditOpen,
    NothingToRetry,
    NothingToContinue,
    NextOutsideGroup,
    /// `/next` takes no name, and Directed mode never chooses a speaker.
    MentionToChoose,
    CommandWhileEditing,
    UnknownCommand(String),
}

impl Blocked {
    /// What to do or to wait for.
    pub(super) fn reason(&self) -> SharedString {
        match self {
            Self::NotConnected(Some(reason)) => reason.clone(),
            Self::UnknownCommand(name) => format!("Unknown command {name}").into(),
            _ => self.hint(),
        }
    }

    /// [`Self::reason`] in a line that fits under the composer.
    fn hint(&self) -> SharedString {
        match self {
            Self::NotConnected(_) => NOT_CONNECTED,
            Self::CharacterDeleted => "Choose a character: this session's was deleted.",
            Self::Replying => "Wait for the reply, or press Esc to stop it.",
            Self::SavingReply => "Wait for the reply to be saved.",
            Self::SavingEdit => "Wait for the edit to be saved.",
            Self::MovingBranch => "Wait for the other branch to open.",
            Self::Condensing => "Wait for condensing to finish.",
            Self::OpeningSession => "Wait for the session to open.",
            Self::ReadingFiles => "Wait for the attached files to be read.",
            Self::Empty => "Type a message to send it.",
            Self::EditOpen => EDIT_IS_OPEN,
            Self::NothingToRetry => "There is no reply to retry.",
            Self::NothingToContinue => "There is no reply to continue.",
            Self::NextOutsideGroup => "/next works only in a group chat.",
            Self::MentionToChoose => "Type @ and a name to choose who speaks.",
            Self::CommandWhileEditing => "Finish or cancel the edit to run a command.",
            Self::UnknownCommand(_) => return self.reason(),
        }
        .into()
    }
}

/// What floats over the composer until the user types or sends.
pub(super) struct Note {
    pub(super) text: SharedString,
    /// What it is the reason of, with which it goes.
    blocked: Option<Blocked>,
}

impl ChatView {
    /// What Enter does now: what the highlighted row of the open drawer does, or else what
    /// submitting the composer does.
    pub(super) fn enter_does(&self, cx: &App) -> Result<Does, Blocked> {
        match self.highlighted(|row| &row.enter) {
            Some(accept) => self.taking(accept, cx),
            None => self.submitting(&self.composer.read(cx).value(), cx),
        }
    }

    /// What taking a row of the drawer does.
    pub(super) fn taking(&self, accept: Accept, cx: &App) -> Result<Does, Blocked> {
        match accept {
            Accept::Submit(text) => self.submitting(&text, cx),
            Accept::Fill(text) => Ok(Does::Fill(text)),
            Accept::Mention { mention, typed } => Ok(Does::Mention { mention, typed }),
            Accept::NewMacro => Ok(Does::NewMacro),
        }
    }

    /// What submitting `text` does.
    pub(super) fn submitting(&self, text: &str, cx: &App) -> Result<Does, Blocked> {
        let (command, args) = match commands::parse_input(text) {
            Input::Message(body) => {
                return match self.holds_message(text, cx) {
                    Some(blocked) => Err(blocked),
                    None => Ok(Does::Send(body.to_owned())),
                };
            }
            Input::Unknown { name } => return Err(Blocked::UnknownCommand(name.to_owned())),
            Input::Command { .. } if self.composer_edit.is_some() => {
                return Err(Blocked::CommandWhileEditing);
            }
            Input::Command { command, args } => (command, args),
        };
        let (does, blocked) = match command.action {
            Action::Macro if args.is_empty() => (Does::Fill(format!("{} ", command.name)), None),
            Action::Macro => (
                Does::RunMacro(text.to_owned()),
                self.holds_message(text, cx),
            ),
            Action::OpenStartScreen => (Does::OpenStartScreen, self.saving()),
            Action::Retry => (
                Does::Retry,
                self.holds_request(cx).or_else(|| self.nothing_to_retry()),
            ),
            Action::Continue => (
                Does::Continue,
                self.holds_request(cx)
                    .or_else(|| self.nothing_to_continue()),
            ),
            Action::Next => (
                Does::NextRound,
                self.holds_request(cx).or_else(|| self.no_next_round(args)),
            ),
        };
        blocked.map_or(Ok(does), Err)
    }

    /// Why the composer's `text` is not sent now. What will pass on its own comes after that there
    /// is nothing to send, so that it is not flashed at a user who has typed nothing.
    fn holds_message(&self, text: &str, cx: &App) -> Option<Blocked> {
        if let Some(blocked) = self.cannot_answer(cx) {
            Some(blocked)
        } else if self.is_generating() {
            Some(Blocked::Replying)
        } else if text.trim().is_empty() {
            Some(Blocked::Empty)
        } else if let Some(blocked) = self.moving_branch().or_else(|| self.saving()) {
            Some(blocked)
        } else if matches!(self.open.turn, TurnState::Reloading { .. }) {
            Some(Blocked::SavingReply)
        } else if self.open.session.is_none() && self.opening {
            Some(Blocked::OpeningSession)
        } else if self.attachments.is_reading() {
            Some(Blocked::ReadingFiles)
        } else {
            None
        }
    }

    /// Why a reply is not asked for now without the composer's text. One under way is no reason:
    /// it ends for this one.
    pub(super) fn holds_request(&self, cx: &App) -> Option<Blocked> {
        self.cannot_answer(cx)
            .or_else(|| self.moving_branch())
            .or_else(|| self.holds_place(cx))
    }

    /// Why what is on screen does not make way for something else now.
    pub(super) fn holds_place(&self, cx: &App) -> Option<Blocked> {
        self.saving().or_else(|| self.changed_edit(cx))
    }

    /// The edit that has changed and so keeps its place.
    pub(super) fn changed_edit(&self, cx: &App) -> Option<Blocked> {
        self.has_unsaved_edit(cx).then_some(Blocked::EditOpen)
    }

    fn nothing_to_retry(&self) -> Option<Blocked> {
        match self.open.turn {
            TurnState::Running(_) | TurnState::Reloading { .. } => None,
            TurnState::Idle | TurnState::Unsaved { .. } => self
                .last_reply_again()
                .is_none()
                .then_some(Blocked::NothingToRetry),
        }
    }

    /// A reply under way is not stopped for it, as it is for a retry: it is the one to continue.
    fn nothing_to_continue(&self) -> Option<Blocked> {
        match self.open.turn {
            TurnState::Running(_) => Some(Blocked::Replying),
            TurnState::Reloading { .. } => Some(Blocked::SavingReply),
            TurnState::Idle | TurnState::Unsaved { .. } => {
                let last = self.messages().last().map(|message| message.role);
                (last != Some(Role::Assistant)).then_some(Blocked::NothingToContinue)
            }
        }
    }

    fn no_next_round(&self, name: &str) -> Option<Blocked> {
        match self.speaker_mode() {
            None => Some(Blocked::NextOutsideGroup),
            Some(mode) => {
                (mode == ChatMode::Directed || !name.is_empty()).then_some(Blocked::MentionToChoose)
            }
        }
    }

    /// What the chat needs for any reply and lacks.
    fn cannot_answer(&self, cx: &App) -> Option<Blocked> {
        if self.connection.is_none() {
            Some(Blocked::NotConnected(self.unavailable.clone()))
        } else {
            self.character_deleted(cx)
                .then_some(Blocked::CharacterDeleted)
        }
    }

    fn moving_branch(&self) -> Option<Blocked> {
        self.is_moving_branch().then_some(Blocked::MovingBranch)
    }

    /// The Save the user pressed, until it has ended.
    pub(super) fn saving(&self) -> Option<Blocked> {
        let edit = self.open.editing.as_ref().is_some_and(Editing::is_saving);
        self.open
            .turn
            .is_saving_reply()
            .then_some(Blocked::SavingReply)
            .or(edit.then_some(Blocked::SavingEdit))
    }

    /// Does what was decided, or says why it is not done and leaves everything as it is.
    pub(super) fn act(
        &mut self,
        decided: Result<Does, Blocked>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let does = match decided {
            Ok(does) => does,
            Err(blocked) => return self.refuse_enter(blocked, cx),
        };
        match does {
            Does::Send(body) => {
                let mention = self.draft_mention(&self.composer.read(cx).value(), &body, cx);
                self.send_message(body, mention, window, cx);
            }
            Does::RunMacro(invocation) => cx.emit(ChatViewEvent::RunMacro(invocation)),
            Does::OpenStartScreen => {
                self.take_command(window, cx);
                cx.emit(ChatViewEvent::OpenStartScreen);
            }
            Does::Retry => {
                self.take_command(window, cx);
                self.begin(Asked::LastReply, window, cx);
            }
            Does::Continue => {
                self.take_command(window, cx);
                self.begin(Ask::Continue.into(), window, cx);
            }
            Does::NextRound => {
                self.take_command(window, cx);
                self.next_round(window, cx);
            }
            Does::Fill(text) => self.fill_in(text, window, cx),
            Does::Mention { mention, typed } => self.insert_mention(&mention, typed, window, cx),
            Does::NewMacro => {
                self.close_drawer(cx);
                cx.emit(ChatViewEvent::NewMacro);
            }
        }
    }

    /// Takes the command that is about to run out of the composer. One taken from the drawer over a
    /// message was never in it.
    fn take_command(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_over_draft() {
            self.close_drawer(cx);
        } else {
            self.clear_composer(window, cx);
        }
    }

    /// Says why Enter did nothing: on the hint under the composer when that reads the same, and
    /// otherwise as [`Self::refuse`] does.
    pub(super) fn refuse_enter(&mut self, blocked: Blocked, cx: &mut Context<Self>) {
        let reason = blocked.reason();
        if reason != self.send_hint(cx) {
            return self.refuse(blocked, cx);
        }
        self.open.note = None;
        self.open.refused = Some(reason);
        cx.notify();
    }

    /// Says why nothing is done, on a note over the composer, for as long as that holds.
    pub(super) fn refuse(&mut self, blocked: Blocked, cx: &mut Context<Self>) {
        self.open.refused = None;
        self.open.note = Some(Note {
            text: blocked.reason(),
            blocked: Some(blocked),
        });
        cx.notify();
    }

    /// Shows `message` floating over the composer as the answer to what the user did.
    pub fn show_note(&mut self, message: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.open.refused = None;
        self.open.note = Some(Note {
            text: message.into(),
            blocked: None,
        });
        cx.notify();
    }

    /// Takes back a reason that no longer holds.
    pub(super) fn drop_stale_note(&mut self, cx: &App) {
        let refused = self.open.refused.as_ref();
        if refused.is_some_and(|reason| *reason != self.send_hint(cx)) {
            self.open.refused = None;
        }
        let Some(blocked) = self.open.note.as_ref().and_then(|it| it.blocked.as_ref()) else {
            return;
        };
        // Each is asked on its own, as the chat may refuse for several reasons at once.
        let holding = [
            self.enter_does(cx).err(),
            self.holds_request(cx),
            self.saving(),
            self.changed_edit(cx),
        ];
        if !holding.iter().flatten().any(|it| it == blocked) {
            self.open.note = None;
        }
    }

    /// Why Send is disabled, which is its accessible description, or `None` while it does something.
    pub fn send_unavailable_reason(&self, cx: &App) -> Option<SharedString> {
        self.enter_does(cx).err().map(|blocked| blocked.reason())
    }

    /// The line under the composer: what Enter does where the keyboard is, which is in the editor of
    /// a row or in the composer.
    pub fn enter_hint(&self, window: &Window, cx: &App) -> SharedString {
        let editing = self.open.editing.as_ref();
        if editing.is_some_and(|it| it.state.focus_handle(cx).is_focused(window)) {
            return self
                .edit_waits()
                .unwrap_or_else(|| "Enter to save the edit, Esc to cancel".into());
        }
        self.send_hint(cx)
    }

    /// What the key that sends does in the composer now, or why it does nothing.
    pub fn send_hint(&self, cx: &App) -> SharedString {
        let key = if self.send_with_enter {
            "Enter"
        } else {
            MODIFIER_ENTER_LABEL
        };
        let effect = match self.enter_does(cx) {
            Ok(Does::Send(body)) => self.sending_hint(&body, cx),
            Err(Blocked::Empty) => self.sending_hint("", cx),
            Err(blocked) => return blocked.hint(),
            Ok(Does::RunMacro(_)) => "to run the macro".into(),
            Ok(Does::OpenStartScreen) => "to open the start screen".into(),
            Ok(Does::Retry) => "to retry the reply".into(),
            Ok(Does::Continue) => "to continue the reply".into(),
            Ok(Does::NextRound) => "to start a new round".into(),
            Ok(Does::Fill(text)) => format!("to fill in {}", text.trim_end()),
            Ok(Does::Mention { mention, .. }) => format!("to insert {}", mention.name),
            Ok(Does::NewMacro) => "to write a macro".to_owned(),
        };
        format!("{key} {effect}").into()
    }

    /// What follows the key that sends in the hint while it sends `body`. A group's names who replies
    /// first, last of all, so that a name too long for the line is all that is cut.
    fn sending_hint(&self, body: &str, cx: &App) -> String {
        let group = self
            .open
            .session
            .as_ref()
            .filter(|shown| shown.speaker_mode.is_some());
        let mention = self.draft_mention(&self.composer.read(cx).value(), body, cx);
        if self.composer_edit.is_some() {
            return "to send the edit, Esc to cancel".to_owned();
        }
        let Some(group) = group else {
            let new_line = if self.send_with_enter {
                "Shift+Enter"
            } else {
                "Enter"
            };
            return format!("to send, {new_line} for a new line");
        };
        let cast = group.authors.cast_members();
        let name = |speaker: &CharacterId| {
            let member = cast.iter().find(|(id, _)| *id == speaker);
            member.map_or("", |(_, name)| *name)
        };
        match (&mention, &group.next_speaker) {
            (Some(mention), _) => format!("to send, next is {}", name(&mention.speaker)),
            (None, NextSpeaker::Likely(likely)) => {
                format!("to send, next is likely {}", name(likely))
            }
            (None, NextSpeaker::Drawn) => "to send, next speaker picked at random".to_owned(),
            (None, NextSpeaker::Nobody) => "to send, then choose who speaks".to_owned(),
        }
    }
}
