//! The command drawer: a list of slash commands with its own query line, docked to the top of
//! the composer. It never edits the draft.
//!
//! The query is matched by [`commands::matching_commands`], as slash completion is, and the chosen
//! command is reported like one typed in the composer. The drawer closes when a command is chosen,
//! on Escape, and when the keyboard focus leaves it.

use adamantine_core::commands::{self, CommandInfo};
use gpui::{
    App, AppContext as _, Context, Div, Entity, FocusHandle, Focusable as _,
    InteractiveElement as _, ParentElement as _, Pixels, Stateful, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::command::{Command, CommandItem, CommandState};
use gpui_component::input::Escape;
use gpui_component::{ActiveTheme as _, h_flex};

use super::{ChatView, ChatViewEvent};
use crate::theme;

pub const COMMAND_DRAWER_SELECTOR: &str = "command-drawer";

const TITLE: &str = "Command drawer";
const QUERY_PLACEHOLDER: &str = "Type a command";
const LIST_MAX_HEIGHT: Pixels = px(240.);

/// Names the drawer row of the command called `name` (with its slash).
pub fn drawer_row_selector(name: &str) -> String {
    format!("command-drawer-row-{name}")
}

/// The open drawer. Each opening gets a new one, so its query starts empty.
pub(super) struct CommandDrawer {
    list: Entity<CommandState>,
    /// Held by the drawer's root element, so it holds the focus while anything inside does.
    focus: FocusHandle,
    _focus_left: Subscription,
}

fn listed(list: &Entity<CommandState>, cx: &App) -> Vec<&'static CommandInfo> {
    commands::matching_commands(list.read(cx).query(cx).trim())
}

fn row(command: &'static CommandInfo) -> CommandItem {
    CommandItem::new().label(command.name).child(move |_, cx| {
        let muted = cx.theme().muted_foreground;
        h_flex()
            .debug_selector(|| drawer_row_selector(command.name))
            .flex_1()
            .min_w_0()
            .gap_3()
            .child(div().child(command.name))
            .child(div().text_color(muted).child(command.description))
    })
}

impl ChatView {
    /// The query line and list of the command drawer, while it is open.
    pub fn command_drawer(&self) -> Option<&Entity<CommandState>> {
        self.drawer.as_ref().map(|drawer| &drawer.list)
    }

    /// The commands the open drawer lists, in the order shown. Empty while it is closed.
    pub fn drawer_commands(&self, cx: &App) -> Vec<&'static str> {
        self.drawer.as_ref().map_or_else(Vec::new, |drawer| {
            listed(&drawer.list, cx)
                .into_iter()
                .map(|command| command.name)
                .collect()
        })
    }

    /// Opens the drawer and puts the focus on its query line. An open drawer keeps its query.
    pub(crate) fn open_command_drawer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let list = match &self.drawer {
            Some(drawer) => drawer.list.clone(),
            None => {
                let list = cx.new(|cx| CommandState::new(window, cx));
                let focus = cx.focus_handle();
                let focus_left = cx.on_focus_out(&focus, window, |view, _, window, cx| {
                    // Switching to another window reports a focus-out too, and the drawer is
                    // still wanted on the way back.
                    if window.is_window_active() {
                        view.drawer = None;
                        cx.notify();
                    }
                });
                self.drawer = Some(CommandDrawer {
                    list: list.clone(),
                    focus,
                    _focus_left: focus_left,
                });
                list
            }
        };
        // The drawer takes the place of the other lists of choices.
        self.suggestions = None;
        self.chips.update(cx, |chips, cx| chips.dismiss_menu(cx));
        list.update(cx, |list, cx| list.focus(window, cx));
        cx.notify();
    }

    /// Closes the drawer and returns the focus to the composer.
    fn close_command_drawer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.drawer = None;
        window.focus(&self.composer_focus(cx), cx);
        cx.notify();
    }

    fn choose_from_drawer(
        &mut self,
        command: &'static CommandInfo,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The owner runs the command after this, so one that moves the focus has the last word.
        self.close_command_drawer(window, cx);
        cx.emit(ChatViewEvent::Command(command));
    }

    pub(super) fn drawer_element(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let drawer = self.drawer.as_ref()?;
        let commands = listed(&drawer.list, cx);
        let query_focused = drawer.list.focus_handle(cx).is_focused(window);
        let this = cx.weak_entity();
        let list = Command::new(&drawer.list)
            .map(|list| theme::focus_ring(list, query_focused, cx))
            .placeholder(QUERY_PLACEHOLDER)
            .max_h(LIST_MAX_HEIGHT)
            .filterable(false)
            .items(commands.iter().copied().map(row))
            .on_confirm(move |index, window, cx| {
                let Some(&command) = commands.get(index.row) else {
                    return;
                };
                this.update(cx, |view, cx| {
                    view.choose_from_drawer(command, window, cx);
                })
                .ok();
            });
        Some(
            div()
                .id("command-drawer")
                .debug_selector(|| COMMAND_DRAWER_SELECTOR.to_owned())
                .role(gpui::Role::Group)
                .aria_label(TITLE)
                .track_focus(&drawer.focus)
                .bg(cx.theme().popover)
                // The query line would clear its text with the first Escape, and the chat
                // would stop the reply with it.
                .capture_action(cx.listener(|view, _: &Escape, window, cx| {
                    cx.stop_propagation();
                    view.close_command_drawer(window, cx);
                }))
                .child(list),
        )
    }
}
