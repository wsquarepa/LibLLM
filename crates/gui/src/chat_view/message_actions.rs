//! What can be done to a message row. The row's action row and the focused message's keys
//! offer this one list, so neither can allow what the other refuses.

use adamantine_app::branches::Direction;
use adamantine_core::session::Role;
use gpui::{
    Context, Div, Focusable as _, InteractiveElement as _, Stateful, Window,
    prelude::FluentBuilder as _,
};

use super::{ChatMessage, ChatView};
use crate::keyboard::{
    CopyMessage, EditMessage, MESSAGE_CONTEXT, NextBranch, PreviousBranch, RetryMessage,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MessageAction {
    PreviousBranch,
    NextBranch,
    Retry,
    Copy,
    Edit,
    Raw,
}

/// An action as one row offers it at the moment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Offered {
    pub(super) action: MessageAction,
    pub(super) enabled: bool,
}

/// What a row is, as far as its actions care.
#[derive(Clone, Copy)]
enum RowKind<'a> {
    Message(&'a ChatMessage),
    /// The reply still streaming in, with whether any of it has arrived.
    Streaming {
        has_text: bool,
    },
}

/// The actions of a row, in the order shown. `idle` is whether no reply is streaming, and
/// `connected` whether replies can be asked for.
fn offered_actions(row: RowKind<'_>, idle: bool, connected: bool) -> Vec<Offered> {
    let offer = |action, enabled| Offered { action, enabled };
    let message = match row {
        RowKind::Streaming { has_text } => return vec![offer(MessageAction::Copy, has_text)],
        RowKind::Message(message) => message,
    };
    let stored = message.node_id.is_some();
    let mut actions = Vec::new();
    if message.sibling_count > 1 {
        actions.push(offer(
            MessageAction::PreviousBranch,
            idle && message.sibling_index > 0,
        ));
        actions.push(offer(
            MessageAction::NextBranch,
            idle && message.sibling_index + 1 < message.sibling_count,
        ));
    }
    if stored && message.role == Role::Assistant {
        actions.push(offer(MessageAction::Retry, connected));
    }
    actions.push(offer(MessageAction::Copy, true));
    if stored {
        actions.push(offer(MessageAction::Edit, connected));
        actions.push(offer(MessageAction::Raw, true));
    }
    actions
}

impl ChatView {
    /// The actions of row `index`. The row after the last message is the streaming reply, and
    /// there are none for a row that is neither.
    pub(super) fn message_actions(&self, index: usize) -> Vec<Offered> {
        let row = match self.messages().get(index) {
            Some(message) => RowKind::Message(message),
            None => match &self.draft_shown {
                Some(draft) if index == self.messages().len() => RowKind::Streaming {
                    has_text: !draft.text.is_empty(),
                },
                _ => return Vec::new(),
            },
        };
        offered_actions(row, self.generation.is_none(), self.context.is_some())
    }

    /// Runs `action` on row `index`, if the row offers it and it can run.
    pub(super) fn run_message_action(
        &mut self,
        index: usize,
        action: MessageAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let available = self
            .message_actions(index)
            .iter()
            .any(|offered| offered.action == action && offered.enabled);
        if !available {
            return;
        }
        match action {
            MessageAction::PreviousBranch => self.switch_branch(index, Direction::Previous, cx),
            MessageAction::NextBranch => self.switch_branch(index, Direction::Next, cx),
            MessageAction::Retry => self.retry_message(index, window, cx),
            MessageAction::Copy => self.copy_message(index, cx),
            MessageAction::Edit => self.open_editor(index, window, cx),
            MessageAction::Raw => self.toggle_raw(index, window, cx),
        }
    }

    /// Whether the keyboard focus is on row `index` or on something in it.
    fn row_has_focus(&self, index: usize, window: &Window, cx: &gpui::App) -> bool {
        self.message_focus
            .get(index)
            .is_some_and(|focus| focus.contains_focused(window, cx))
    }

    /// Whether the focus is in a text field of row `index`, where the message's keys are text.
    fn row_text_field_focused(&self, index: usize, window: &Window, cx: &gpui::App) -> bool {
        let editor = self
            .editing
            .as_ref()
            .filter(|editing| self.message_node(index) == Some(editing.node_id))
            .map(|editing| &editing.state);
        editor
            .into_iter()
            .chain(self.raw_state(index))
            .any(|state| state.read(cx).focus_handle(cx).is_focused(window))
    }

    /// Gives row `index` the keys of a focused message while it holds the focus.
    pub(super) fn with_message_keys(
        &self,
        row: Stateful<Div>,
        index: usize,
        window: &Window,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let takes_keys = self.row_has_focus(index, window, cx)
            && !self.row_text_field_focused(index, window, cx);
        row.when(takes_keys, |row| row.key_context(MESSAGE_CONTEXT))
            .on_action(cx.listener(move |view, _: &PreviousBranch, window, cx| {
                view.run_message_action(index, MessageAction::PreviousBranch, window, cx);
            }))
            .on_action(cx.listener(move |view, _: &NextBranch, window, cx| {
                view.run_message_action(index, MessageAction::NextBranch, window, cx);
            }))
            .on_action(cx.listener(move |view, _: &RetryMessage, window, cx| {
                view.run_message_action(index, MessageAction::Retry, window, cx);
            }))
            .on_action(cx.listener(move |view, _: &CopyMessage, window, cx| {
                view.run_message_action(index, MessageAction::Copy, window, cx);
            }))
            .on_action(cx.listener(move |view, _: &EditMessage, window, cx| {
                view.run_message_action(index, MessageAction::Edit, window, cx);
            }))
    }
}
