//! What can be done to a message row. The row's action pill, its context menu and the focused
//! message's keys offer this one list, so none can allow what another refuses.

use adamantine_app::chat::Direction;
use adamantine_app::condensing::Wanted;
use adamantine_core::session::Role;
use gpui::{
    AnyElement, App, Context, Div, Focusable as _, InteractiveElement as _, IntoElement as _,
    KeyContext, ParentElement as _, Pixels, Point, SharedString, Stateful, Styled as _, Window,
    div, point, prelude::FluentBuilder as _,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::menu::{PopupMenu, PopupMenuItem};
use gpui_component::{ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _, h_flex};
use gpui_kit_assets::IconName;

use super::enter::Blocked;
use super::message_row;
use super::row_edit::Editing;
use super::summary_row::summary_regenerate_selector;
use super::{
    ChatMessage, ChatView, ChatViewEvent, EDIT_CANCEL_SELECTOR, EDIT_SAVE_SELECTOR,
    branch_indicator_selector, copy_selector, edit_selector, fork_selector, next_selector,
    previous_selector, raw_toggle_selector, retry_row_selector, shown_actions_selector,
};
use crate::copy_feedback::{CopyState, copied_status};
use crate::keyboard::{
    CopyMessage, EditMessage, ForkMessage, MESSAGE_CONTEXT, NextBranch, OpenContextMenu,
    PreviousBranch, ROW_MENU_CONTEXT, RetryMessage,
};
use crate::row_menu::export_up_to_here_as;
use crate::tooltip::tooltipped;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MessageAction {
    PreviousBranch,
    NextBranch,
    Retry,
    Copy,
    Edit,
    Regenerate,
    Fork,
    Raw,
}

impl MessageAction {
    /// What the action is called: in the context menu, in the tooltip of its icon and to a screen
    /// reader.
    fn name(self) -> &'static str {
        match self {
            Self::PreviousBranch => "Previous branch",
            Self::NextBranch => "Next branch",
            Self::Retry => "Retry",
            Self::Copy => "Copy",
            Self::Edit => "Edit",
            Self::Regenerate => "Regenerate",
            Self::Fork => "Fork",
            Self::Raw => "Show stored text",
        }
    }

    /// The icon of the action's button in the action pill. `copy_state` is that of the row's
    /// Copy, whose check swaps in for its icon.
    fn icon(self, copy_state: CopyState) -> IconName {
        match self {
            Self::PreviousBranch => IconName::ChevronLeft,
            Self::NextBranch => IconName::ChevronRight,
            Self::Retry => IconName::RotateCw,
            Self::Copy => copy_state.icon(),
            Self::Edit => IconName::Pencil,
            Self::Regenerate => IconName::RefreshCw,
            Self::Fork => IconName::GitFork,
            Self::Raw => IconName::CodeXml,
        }
    }

    fn button_id(self) -> &'static str {
        match self {
            Self::PreviousBranch => "chat-previous",
            Self::NextBranch => "chat-next",
            Self::Retry => "chat-row-retry",
            Self::Copy => "chat-row-copy",
            Self::Edit => "chat-row-edit",
            Self::Regenerate => "chat-summary-regenerate",
            Self::Fork => "chat-row-fork",
            Self::Raw => "chat-row-raw",
        }
    }

    fn selector(self, index: usize) -> String {
        match self {
            Self::PreviousBranch => previous_selector(index),
            Self::NextBranch => next_selector(index),
            Self::Retry => retry_row_selector(index),
            Self::Copy => copy_selector(index),
            Self::Edit => edit_selector(index),
            Self::Regenerate => summary_regenerate_selector(index),
            Self::Fork => fork_selector(index),
            Self::Raw => raw_toggle_selector(index),
        }
    }
}

/// Whether an action can run now. One that cannot says why, with nothing where neither waiting
/// nor doing something would let it run, as at the first or last Branch, or where what holds it
/// has no wording.
pub(super) type Runs = Result<(), Option<Blocked>>;

/// Holds an action back while there is `held`.
fn unless(held: &Option<Blocked>) -> Runs {
    held.clone().map_or(Ok(()), |blocked| Err(Some(blocked)))
}

/// An action as one row offers it at the moment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Offered {
    pub(super) action: MessageAction,
    pub(super) runs: Runs,
}

/// A row's action pill.
pub(super) struct Pill {
    pub(super) element: Div,
    /// Whether it is to be seen. One that is not is still laid out, transparent.
    pub(super) shown: bool,
}

/// What a row is, as far as its actions care.
#[derive(Clone, Copy)]
enum RowKind<'a> {
    Message(&'a ChatMessage),
    /// The reply still streaming in, with whether any of it has arrived.
    Streaming {
        has_text: bool,
    },
    /// A reply that ended and could not be stored, with whether any of it arrived.
    Unsaved {
        has_text: bool,
    },
}

/// The state of the chat and of one row that the row's actions depend on. The default holds
/// nothing back.
#[derive(Clone, Debug)]
struct ActionState {
    /// Why no other Branch can be shown: a request runs.
    busy: Option<Blocked>,
    /// Why no reply can be asked for: there is no connection.
    disconnected: Option<Blocked>,
    /// Why no edit can start: what it would start from may still change, as a request runs that
    /// may be refused, and then puts its message back in the composer, a write moves the Branch
    /// path, or an edit is being saved.
    unsettled: Option<Blocked>,
    /// Whether condensing could start now.
    condensable: Runs,
    /// The row is a Summary being regenerated.
    regenerating: bool,
    /// The row is open in the row editor.
    editing: bool,
}

impl Default for ActionState {
    fn default() -> Self {
        Self {
            busy: None,
            disconnected: None,
            unsettled: None,
            condensable: Ok(()),
            regenerating: false,
            editing: false,
        }
    }
}

/// The actions of a row, in the order shown, and whether each can run in `state`.
fn offered_actions(row: RowKind<'_>, state: ActionState) -> Vec<Offered> {
    let offer = |action, runs| Offered { action, runs };
    let copy = |has_text: bool| offer(MessageAction::Copy, has_text.then_some(()).ok_or(None));
    let message = match row {
        // The buttons the reply has once it is stored, so that none of them moves as it ends.
        RowKind::Streaming { has_text } => {
            let waits = |action| offer(action, Err(Some(Blocked::Replying)));
            return vec![
                waits(MessageAction::Retry),
                copy(has_text),
                waits(MessageAction::Edit),
                waits(MessageAction::Fork),
                waits(MessageAction::Raw),
            ];
        }
        RowKind::Unsaved { has_text } => return vec![copy(has_text)],
        RowKind::Message(message) => message,
    };
    let stored = message.node_id.is_some();
    let mut actions = Vec::new();
    // A "File" row stands for its file snapshots, which have no text of their own to copy or
    // edit; the branch can still be forked from it.
    if message.is_file_row() {
        if stored {
            actions.push(offer(MessageAction::Fork, Ok(())));
        }
        return actions;
    }
    if message.sibling_count > 1 {
        let branch = |there: bool| {
            there
                .then_some(())
                .ok_or(None)
                .and_then(|()| unless(&state.busy))
        };
        actions.push(offer(
            MessageAction::PreviousBranch,
            branch(message.sibling_index > 0),
        ));
        actions.push(offer(
            MessageAction::NextBranch,
            branch(message.sibling_index + 1 < message.sibling_count),
        ));
    }
    if stored && message.role == Role::Assistant {
        actions.push(offer(MessageAction::Retry, unless(&state.disconnected)));
    }
    actions.push(copy(true));
    if stored && message.role == Role::Summary {
        let regenerated = if state.regenerating {
            Err(None)
        } else {
            Ok(())
        };
        actions.push(offer(
            MessageAction::Edit,
            unless(&state.unsettled).and(regenerated),
        ));
        let edited = unless(&state.editing.then_some(Blocked::EditOpen));
        actions.push(offer(
            MessageAction::Regenerate,
            unless(&state.disconnected)
                .and(state.condensable)
                .and(edited),
        ));
    } else if stored {
        // The edit of a user message asks for a reply.
        let asks = if message.role == Role::User {
            unless(&state.disconnected)
        } else {
            Ok(())
        };
        actions.push(offer(
            MessageAction::Edit,
            unless(&state.unsettled).and(asks),
        ));
        actions.push(offer(MessageAction::Fork, Ok(())));
        actions.push(offer(MessageAction::Raw, Ok(())));
    }
    actions
}

/// The group of the context menu that lists the files of a message.
const ATTACHMENTS_LABEL: &str = "Attachments";

impl ChatView {
    /// The names of the files of row `index`, which its context menu lists under
    /// "Attachments", one entry each. They have no button in the action pill, because each
    /// file's chip is its control there.
    fn attachment_entries(&self, index: usize) -> Vec<String> {
        self.messages().get(index).map_or_else(Vec::new, |message| {
            message
                .attachments
                .iter()
                .map(|file| file.name.clone())
                .collect()
        })
    }

    /// The actions of row `index`. The row after the last message is the streaming reply, and
    /// there are none for a row that is neither.
    pub(super) fn message_actions(&self, index: usize) -> Vec<Offered> {
        let node_id = self.message_node(index);
        let replying = || self.is_generating().then_some(Blocked::Replying);
        let saving_edit = self.open.editing.as_ref().is_some_and(Editing::is_saving);
        let posting = self
            .open
            .turn
            .running()
            .is_some_and(|running| !running.posted);
        let state = ActionState {
            busy: replying(),
            disconnected: self
                .connection
                .is_none()
                .then(|| Blocked::NotConnected(self.unavailable.clone())),
            unsettled: self
                .is_moving_branch()
                .then_some(Blocked::MovingBranch)
                .or_else(|| saving_edit.then_some(Blocked::SavingEdit))
                .or_else(|| posting.then_some(Blocked::Replying)),
            condensable: self.can_condense().then_some(()).ok_or_else(|| {
                let condensing = || self.open.condensing.as_ref().map(|_| Blocked::Condensing);
                self.saving().or_else(replying).or_else(condensing)
            }),
            regenerating: node_id.is_some_and(|node_id| self.is_regenerating_summary(node_id)),
            editing: self.is_editing_row(index),
        };
        let row = match self.messages().get(index) {
            Some(message) => RowKind::Message(message),
            None => match self.shown_draft(index) {
                Some(draft) => {
                    let has_text = !draft.text.is_empty();
                    if self.is_draft_unsaved() {
                        RowKind::Unsaved { has_text }
                    } else {
                        RowKind::Streaming { has_text }
                    }
                }
                None => return Vec::new(),
            },
        };
        offered_actions(row, state)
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
            .any(|offered| offered.action == action && offered.runs.is_ok());
        if !available {
            return;
        }
        match action {
            MessageAction::PreviousBranch => {
                self.switch_branch(index, Direction::Previous, window, cx)
            }
            MessageAction::NextBranch => self.switch_branch(index, Direction::Next, window, cx),
            MessageAction::Retry => self.retry_message(index, window, cx),
            MessageAction::Copy => self.copy_message(index, cx),
            MessageAction::Edit => self.open_editor(index, window, cx),
            MessageAction::Regenerate => {
                if let Some(node_id) = self.message_node(index) {
                    self.hold_row(index);
                    self.start_condensing(Wanted::Again(node_id), window, cx);
                }
            }
            MessageAction::Fork => self.fork_message(index, cx),
            MessageAction::Raw => self.toggle_raw(index, window, cx),
        }
    }

    /// Whether row `index` shows its action pill: while the pointer is over it or the keyboard
    /// focus is in it.
    pub(super) fn shows_actions(&self, index: usize, window: &Window, cx: &App) -> bool {
        self.open.hovered_row == Some(index) || self.row_has_focus(index, window, cx)
    }

    /// Whether row `index` is open in the row editor.
    fn is_editing_row(&self, index: usize) -> bool {
        self.message_node(index).is_some_and(|node_id| {
            self.open
                .editing
                .as_ref()
                .is_some_and(|edit| edit.node_id == node_id)
        })
    }

    /// The rounded container of the action pill. Transparent when not `shown`, not invisible: an
    /// invisible button is no tab stop and is left out of the accessibility tree, and its row
    /// would change height as it appears.
    fn pill_frame(index: usize, shown: bool, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        h_flex()
            .flex_shrink_0()
            .gap_0p5()
            .px_1()
            .border_1()
            .border_color(theme.border)
            .bg(theme.muted)
            .rounded(theme.radius)
            .map(|pill| {
                if shown {
                    pill.debug_selector(|| shown_actions_selector(index))
                } else {
                    pill.opacity(0.)
                }
            })
    }

    /// The action pill of row `index`: its buttons in a rounded container, with the "i/n"
    /// indicator between the two branch buttons. While the row is edited it holds Save and
    /// Cancel instead, shown for as long as the edit lasts. `None` for a row with no action.
    pub(super) fn action_pill(
        &self,
        index: usize,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<Pill> {
        let actions = self.message_actions(index);
        if actions.is_empty() {
            return None;
        }
        if self.is_editing_row(index) {
            let element = Self::pill_frame(index, true, cx)
                .child(self.edit_save_button(index, cx))
                .child(self.edit_cancel_button(index, cx));
            return Some(Pill {
                element,
                shown: true,
            });
        }
        let shown = self.shows_actions(index, window, cx);
        let branch_label = self
            .messages()
            .get(index)
            .and_then(ChatMessage::branch_label);
        let mut pill = Self::pill_frame(index, shown, cx);
        for offered in actions {
            if offered.action == MessageAction::NextBranch
                && let Some(label) = branch_label.clone()
            {
                pill = pill.child(
                    div()
                        .debug_selector(|| branch_indicator_selector(index))
                        .text_xs()
                        .child(label),
                );
            }
            pill = pill.child(self.action_button(index, offered, cx));
        }
        Some(Pill {
            element: pill,
            shown,
        })
    }

    /// Saves the edit of row `index`. While it cannot, its tooltip says why.
    fn edit_save_button(&self, index: usize, cx: &Context<Self>) -> AnyElement {
        let waits = self.edit_waits();
        let label = "Save";
        let button = Button::new(("chat-edit-save", index))
            .icon(IconName::Check)
            .ghost()
            .xsmall()
            .disabled(waits.is_some())
            .accessibility_label(label)
            .on_click(cx.listener(|view, _, window, cx| view.commit_edit(window, cx)));
        let tooltip = waits.unwrap_or(label.into());
        tooltipped(EDIT_SAVE_SELECTOR, Some(tooltip), button).into_any_element()
    }

    fn edit_cancel_button(&self, index: usize, cx: &Context<Self>) -> AnyElement {
        let label = SharedString::from("Cancel");
        let button = Button::new(("chat-edit-cancel", index))
            .icon(IconName::Close)
            .ghost()
            .xsmall()
            .disabled(self.open.editing.as_ref().is_some_and(Editing::is_saving))
            .accessibility_label(label.clone())
            .on_click(cx.listener(|view, _, window, cx| view.cancel_edit(window, cx)));
        tooltipped(EDIT_CANCEL_SELECTOR, Some(label), button).into_any_element()
    }

    fn action_button(&self, index: usize, offered: Offered, cx: &Context<Self>) -> AnyElement {
        let Offered { action, runs } = offered;
        let copy_state = if action == MessageAction::Copy {
            self.message_copy_state(index)
        } else {
            CopyState::Idle
        };
        let name = SharedString::from(action.name());
        let button = Button::new((action.button_id(), index))
            .icon(action.icon(copy_state))
            .ghost()
            .xsmall()
            .disabled(runs.is_err())
            .accessibility_label(name.clone())
            .when(action == MessageAction::Raw, |button| {
                button.selected(self.raw_state(index).is_some())
            })
            .on_click(cx.listener(move |view, _, window, cx| {
                view.run_message_action(index, action, window, cx);
            }));
        let tooltip = match runs {
            Err(Some(blocked)) => blocked.reason(),
            _ => name,
        };
        tooltipped(action.selector(index), Some(tooltip), button)
            .when(copy_state == CopyState::Confirming, |wrapper| {
                wrapper.child(copied_status())
            })
            .into_any_element()
    }

    /// Opens the context menu of row `index` at `position`.
    pub(super) fn open_message_menu(
        &mut self,
        index: usize,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let view = cx.weak_entity();
        let raw_shown = self.raw_state(index).is_some();
        let mut actions = self.message_actions(index);
        // The reply that is not stored yet is no message: its menu lists no entry that waits.
        if index >= self.messages().len() {
            actions.retain(|offered| offered.action == MessageAction::Copy);
        }
        // The entries that copy the message's code follow its Copy.
        let code_at = actions
            .iter()
            .position(|offered| offered.action == MessageAction::Copy)
            .map_or(actions.len(), |copy| copy + 1);
        let mut items: Vec<PopupMenuItem> = actions
            .into_iter()
            .map(|Offered { action, runs }| {
                let view = view.clone();
                PopupMenuItem::new(action.name())
                    .disabled(runs.is_err())
                    .checked(action == MessageAction::Raw && raw_shown)
                    .on_click(move |_, window, cx| {
                        // A chat view that is gone has no message left to act on.
                        view.update(cx, |view, cx| {
                            view.run_message_action(index, action, window, cx);
                        })
                        .ok();
                    })
            })
            .collect();
        // The streaming reply is no message yet. A message row with no node, such as a sent message
        // still being stored, has no path to export, so its entry is disabled.
        if index < self.messages().len() {
            let export_view = view.clone();
            let export = self.message_node(index).map(|node_id| {
                move |format, cx: &mut App| {
                    // A chat view that is gone has no message left to export.
                    export_view
                        .update(cx, |_, cx| {
                            cx.emit(ChatViewEvent::Export { node_id, format })
                        })
                        .ok();
                }
            });
            items.push(export_up_to_here_as(export, window, cx));
        }
        let files = self.attachment_entries(index);
        if !files.is_empty() {
            items.push(PopupMenuItem::separator());
            items.push(PopupMenuItem::label(ATTACHMENTS_LABEL));
            items.extend(files.into_iter().enumerate().map(|(chip, name)| {
                let view = view.clone();
                PopupMenuItem::new(name).on_click(move |_, window, cx| {
                    // A chat view that is gone has no file left to show.
                    view.update(cx, |view, cx| {
                        view.open_menu_attachment(index, chip, window, cx);
                    })
                    .ok();
                })
            }));
        }
        let after_code = items.split_off(code_at);
        let code_entries = self.code_copy_entries(index, cx);
        self.row_menu.update(cx, |menu, cx| {
            menu.open_with(
                position,
                move |menu, window, cx| {
                    let menu = items.into_iter().fold(menu, PopupMenu::item);
                    let menu = code_entries(menu, window, cx);
                    after_code.into_iter().fold(menu, PopupMenu::item)
                },
                window,
                cx,
            );
        });
    }

    /// Where a menu opened by key goes: the top left corner of row `index`, or of the part of
    /// it that is not scrolled out above the list.
    fn row_menu_position(&self, index: usize) -> Option<Point<Pixels>> {
        // The scroll handle keeps its children's bounds as laid out, before they are scrolled.
        // A child is the row's wrapper in the message column, which pads the row from its edge.
        let child = self.list_child_index(index);
        let wrapper = self.scroll.bounds_for_item(child)?.origin + self.scroll.offset();
        Some(point(
            wrapper.x + message_row::column_padding(),
            wrapper.y.max(self.scroll.bounds().top()),
        ))
    }

    /// Whether the keyboard focus is on row `index` or on something in it.
    fn row_has_focus(&self, index: usize, window: &Window, cx: &App) -> bool {
        self.open
            .rows
            .get(index)
            .is_some_and(|row| row.focus.contains_focused(window, cx))
    }

    /// Whether the focus is in a text field of row `index`, where the message's keys are text.
    fn row_text_field_focused(&self, index: usize, window: &Window, cx: &App) -> bool {
        let editor = self
            .open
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
        row.when(takes_keys, |row| {
            let mut context = KeyContext::default();
            context.add(MESSAGE_CONTEXT);
            context.add(ROW_MENU_CONTEXT);
            row.key_context(context)
        })
        .on_action(cx.listener(move |view, _: &OpenContextMenu, window, cx| {
            if let Some(position) = view.row_menu_position(index) {
                view.open_message_menu(index, position, window, cx);
            }
        }))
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
        .on_action(cx.listener(move |view, _: &ForkMessage, window, cx| {
            view.run_message_action(index, MessageAction::Fork, window, cx);
        }))
    }
}

#[cfg(test)]
mod tests {
    use adamantine_app::display::DisplaySettings;
    use adamantine_core::session::Role;

    use super::{
        ActionState, Blocked, ChatMessage, MessageAction, Offered, RowKind, Runs, offered_actions,
    };

    fn stored(role: Role) -> ChatMessage {
        ChatMessage {
            node_id: Some(4),
            ..ChatMessage::pending(
                role,
                "Earlier, they met.",
                &DisplaySettings::new(&[], None),
                None,
            )
        }
    }

    fn runs(offered: &[Offered], action: MessageAction) -> Option<Runs> {
        offered
            .iter()
            .find(|offered| offered.action == action)
            .map(|offered| offered.runs.clone())
    }

    #[test]
    fn a_summary_cannot_be_edited_while_regenerated_nor_regenerated_while_edited() {
        let summary = stored(Role::Summary);
        let regenerating = offered_actions(
            RowKind::Message(&summary),
            ActionState {
                regenerating: true,
                ..ActionState::default()
            },
        );
        let editing = offered_actions(
            RowKind::Message(&summary),
            ActionState {
                editing: true,
                ..ActionState::default()
            },
        );

        assert_eq!(runs(&regenerating, MessageAction::Edit), Some(Err(None)));
        assert_eq!(
            runs(&editing, MessageAction::Regenerate),
            Some(Err(Some(Blocked::EditOpen)))
        );
        assert_eq!(runs(&editing, MessageAction::Edit), Some(Ok(())));
    }

    #[test]
    fn an_action_that_cannot_run_says_why_except_at_the_first_or_last_branch() {
        let reply = ChatMessage {
            sibling_index: 0,
            sibling_count: 2,
            ..stored(Role::Assistant)
        };
        let offered = offered_actions(
            RowKind::Message(&reply),
            ActionState {
                busy: Some(Blocked::Replying),
                disconnected: Some(Blocked::NotConnected(None)),
                unsettled: Some(Blocked::MovingBranch),
                ..ActionState::default()
            },
        );

        for (action, expected) in [
            (MessageAction::PreviousBranch, Err(None)),
            (MessageAction::NextBranch, Err(Some(Blocked::Replying))),
            (MessageAction::Retry, Err(Some(Blocked::NotConnected(None)))),
            (MessageAction::Edit, Err(Some(Blocked::MovingBranch))),
            (MessageAction::Fork, Ok(())),
        ] {
            assert_eq!(runs(&offered, action), Some(expected), "{action:?}");
        }
    }

    #[test]
    fn a_streaming_reply_offers_what_a_stored_one_does_with_only_copy_on() {
        let offered = offered_actions(
            RowKind::Streaming { has_text: true },
            ActionState::default(),
        );

        let actions: Vec<_> = offered
            .into_iter()
            .map(|offered| (offered.action, offered.runs))
            .collect();
        let waits = || Err(Some(Blocked::Replying));
        assert_eq!(
            actions,
            [
                (MessageAction::Retry, waits()),
                (MessageAction::Copy, Ok(())),
                (MessageAction::Edit, waits()),
                (MessageAction::Fork, waits()),
                (MessageAction::Raw, waits()),
            ]
        );
    }
}
