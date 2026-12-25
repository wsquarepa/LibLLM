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

/// The state of the chat and of one row that the row's actions depend on.
#[derive(Clone, Copy, Debug, Default)]
struct ActionState {
    /// No request runs.
    idle: bool,
    connected: bool,
    /// What an edit would start from may still change: a request runs that may be refused, and
    /// then puts its message back in the composer, a write moves the Branch path, or an edit is
    /// being saved.
    unsettled: bool,
    /// Condensing could start now.
    can_condense: bool,
    /// The row is a Summary being regenerated.
    regenerating: bool,
    /// The row is open in the row editor.
    editing: bool,
}

/// The actions of a row, in the order shown, and whether each can run in `state`.
fn offered_actions(row: RowKind<'_>, state: ActionState) -> Vec<Offered> {
    let offer = |action, enabled| Offered { action, enabled };
    let message = match row {
        RowKind::Streaming { has_text } => return vec![offer(MessageAction::Copy, has_text)],
        RowKind::Message(message) => message,
    };
    let stored = message.node_id.is_some();
    let ActionState {
        idle, connected, ..
    } = state;
    let mut actions = Vec::new();
    // A "File" row stands for its file snapshots, which have no text of their own to copy or
    // edit; the branch can still be forked from it.
    if message.is_file_row() {
        if stored {
            actions.push(offer(MessageAction::Fork, true));
        }
        return actions;
    }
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
    if stored && message.role == Role::Summary {
        actions.push(offer(
            MessageAction::Edit,
            !state.unsettled && !state.regenerating,
        ));
        actions.push(offer(
            MessageAction::Regenerate,
            connected && state.can_condense && !state.editing,
        ));
    } else if stored {
        // The edit of a user message asks for a reply.
        let editable = !state.unsettled && (connected || message.role != Role::User);
        actions.push(offer(MessageAction::Edit, editable));
        actions.push(offer(MessageAction::Fork, true));
        actions.push(offer(MessageAction::Raw, true));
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
        let state = ActionState {
            idle: !self.is_generating(),
            connected: self.connection.is_some(),
            unsettled: self.is_moving_branch()
                || self.open.editing.as_ref().is_some_and(Editing::is_saving)
                || self
                    .open
                    .turn
                    .running()
                    .is_some_and(|running| !running.posted),
            can_condense: self.can_condense(),
            regenerating: node_id.is_some_and(|node_id| self.is_regenerating_summary(node_id)),
            editing: self.is_editing_row(index),
        };
        let row = match self.messages().get(index) {
            Some(message) => RowKind::Message(message),
            None => match self.shown_draft(index) {
                Some(draft) => RowKind::Streaming {
                    has_text: !draft.text.is_empty(),
                },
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
            .any(|offered| offered.action == action && offered.enabled);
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
    ) -> Option<Div> {
        let actions = self.message_actions(index);
        if actions.is_empty() {
            return None;
        }
        if self.is_editing_row(index) {
            return Some(
                Self::pill_frame(index, true, cx)
                    .child(self.edit_save_button(index, cx))
                    .child(self.edit_cancel_button(index, cx)),
            );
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
        Some(pill)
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
        let Offered { action, enabled } = offered;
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
            .disabled(!enabled)
            .accessibility_label(name.clone())
            .when(action == MessageAction::Raw, |button| {
                button.selected(self.raw_state(index).is_some())
            })
            .on_click(cx.listener(move |view, _, window, cx| {
                view.run_message_action(index, action, window, cx);
            }));
        tooltipped(action.selector(index), Some(name), button)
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
        let actions = self.message_actions(index);
        // The entries that copy the message's code follow its Copy.
        let code_at = actions
            .iter()
            .position(|offered| offered.action == MessageAction::Copy)
            .map_or(actions.len(), |copy| copy + 1);
        let mut items: Vec<PopupMenuItem> = actions
            .into_iter()
            .map(|Offered { action, enabled }| {
                let view = view.clone();
                PopupMenuItem::new(action.name())
                    .disabled(!enabled)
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
        let wrapper = self.scroll.bounds_for_item(index)?.origin + self.scroll.offset();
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

    use super::{ActionState, ChatMessage, MessageAction, Offered, RowKind, offered_actions};

    fn summary() -> ChatMessage {
        ChatMessage {
            node_id: Some(4),
            ..ChatMessage::pending(
                Role::Summary,
                "Earlier, they met.",
                &DisplaySettings::new(&[], None),
                None,
            )
        }
    }

    fn enabled(offered: &[Offered], action: MessageAction) -> Option<bool> {
        offered
            .iter()
            .find(|offered| offered.action == action)
            .map(|offered| offered.enabled)
    }

    #[test]
    fn a_summary_cannot_be_edited_while_regenerated_nor_regenerated_while_edited() {
        let summary = summary();
        let ready = ActionState {
            idle: true,
            connected: true,
            can_condense: true,
            ..ActionState::default()
        };
        let regenerating = offered_actions(
            RowKind::Message(&summary),
            ActionState {
                regenerating: true,
                ..ready
            },
        );
        let editing = offered_actions(
            RowKind::Message(&summary),
            ActionState {
                editing: true,
                ..ready
            },
        );

        assert_eq!(enabled(&regenerating, MessageAction::Edit), Some(false));
        assert_eq!(enabled(&editing, MessageAction::Regenerate), Some(false));
        assert_eq!(enabled(&editing, MessageAction::Edit), Some(true));
    }
}
