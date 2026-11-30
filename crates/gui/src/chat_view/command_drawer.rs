//! The command drawer: a list of slash commands with its own query line, docked on the composer
//! card. Running a command from it never edits the draft.
//!
//! The query is matched by [`commands::matching_commands`], as slash completion is, and the chosen
//! command is reported like one typed in the composer. The drawer closes when a command is chosen,
//! on Escape, and when the keyboard focus leaves it.
//!
//! A drawer that a typed slash opened also gives way to a second slash typed while its query is
//! empty: both go to the composer, where `//` starts a message that begins with a slash.

use adamantine_core::commands::{self, CommandInfo};
use gpui::{
    App, AppContext as _, Context, Div, Entity, FocusHandle, FontWeight, InteractiveElement as _,
    ParentElement as _, Pixels, Stateful, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window, div, px,
};
use gpui_component::command::{Command, CommandItem, CommandState};
use gpui_component::input::Escape;
use gpui_component::{ActiveTheme as _, Icon, Sizable as _, h_flex};

use super::dock::docked_surface;
use super::{ChatView, ChatViewEvent, DRAWER_TRIGGER};
use crate::slash_commands;
use crate::theme::type_scale::{SECONDARY_SIZE, SECTION_LABEL_SIZE, SUPPORTING_SIZE};

pub const COMMAND_DRAWER_SELECTOR: &str = "command-drawer";
/// Names the "Commands" heading at the top of the drawer.
pub const COMMAND_DRAWER_HEADING_SELECTOR: &str = "command-drawer-heading";

const TITLE: &str = "Command drawer";
const QUERY_PLACEHOLDER: &str = "Type a command";
const HEADING: &str = "Commands";
const LIST_MAX_HEIGHT: Pixels = px(240.);
const PADDING: Pixels = px(6.);
const HEADING_LINE_HEIGHT: Pixels = px(15.);
const ROW_HEIGHT: Pixels = px(32.);
const ROW_PADDING_X: Pixels = px(8.);
const ROW_RADIUS: Pixels = px(8.);
const ROW_GAP: Pixels = px(10.);
const ROW_LINE_HEIGHT: Pixels = px(17.);
const ICON_SIZE: Pixels = px(16.);
const CATEGORY_PADDING_X: Pixels = px(6.);
const CATEGORY_PADDING_Y: Pixels = px(1.);
const CATEGORY_RADIUS: Pixels = px(4.);
const CATEGORY_LINE_HEIGHT: Pixels = px(18.);
// The toolkit's command list fixes these in rems: the inset of the list of rows, and the padding
// it puts around a row's content. The drawer's own spacing makes up the rest of the design's.
const TOOLKIT_LIST_INSET_REMS: f32 = 0.25;
const TOOLKIT_ROW_PADDING_X_REMS: f32 = 0.5;
const TOOLKIT_ROW_PADDING_Y_REMS: f32 = 0.375;

/// Names the drawer row of the command called `name` (with its slash).
pub fn drawer_row_selector(name: &str) -> String {
    format!("command-drawer-row-{name}")
}

/// Names the category at the right end of the drawer row of the command called `name`.
pub fn drawer_category_selector(name: &str) -> String {
    format!("command-drawer-category-{name}")
}

/// The open drawer. Each opening gets a new one, so its query starts empty.
pub(super) struct CommandDrawer {
    list: Entity<CommandState>,
    opened_by_slash: bool,
    /// Whether the query held no text after its last change.
    query_was_empty: bool,
    /// Held by the drawer's root element, so it holds the focus while anything inside does.
    focus: FocusHandle,
    _focus_left: Subscription,
}

fn listed(list: &Entity<CommandState>, cx: &App) -> Vec<&'static CommandInfo> {
    commands::matching_commands(list.read(cx).query(cx).trim())
}

fn row(command: &'static CommandInfo) -> CommandItem {
    CommandItem::new()
        .label(command.name)
        .child(move |window, cx| row_content(command, window, cx))
}

fn row_content(command: &'static CommandInfo, window: &Window, cx: &App) -> Div {
    let theme = cx.theme();
    let rem = window.rem_size();
    let listing = slash_commands::listing_of(command);
    let icon = listing.as_ref().map(|listing| {
        Icon::new(listing.icon)
            .with_size(ICON_SIZE)
            .flex_shrink_0()
            .text_color(theme.muted_foreground)
    });
    let category = listing.map(|listing| {
        div()
            .debug_selector(|| drawer_category_selector(command.name))
            // In a narrow chat the description gives way first, and then this.
            .min_w_0()
            .truncate()
            .px(CATEGORY_PADDING_X)
            .py(CATEGORY_PADDING_Y)
            .rounded(CATEGORY_RADIUS)
            .bg(theme.muted)
            .text_size(SUPPORTING_SIZE)
            .line_height(CATEGORY_LINE_HEIGHT)
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.muted_foreground)
            .child(listing.category)
    });
    h_flex()
        .debug_selector(|| drawer_row_selector(command.name))
        .flex_1()
        .min_w_0()
        .h(ROW_HEIGHT - rem * (2. * TOOLKIT_ROW_PADDING_Y_REMS))
        .mx(ROW_PADDING_X - rem * TOOLKIT_ROW_PADDING_X_REMS)
        .gap(ROW_GAP)
        .items_center()
        .text_size(SECONDARY_SIZE)
        .line_height(ROW_LINE_HEIGHT)
        .children(icon)
        .child(
            div()
                .flex_shrink_0()
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.foreground)
                .child(command.name),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(theme.muted_foreground)
                .child(command.description),
        )
        .children(category)
}

/// The heading over the list, in line with the rows' own left edge.
fn heading(inset: Pixels, cx: &App) -> Div {
    div()
        .debug_selector(|| COMMAND_DRAWER_HEADING_SELECTOR.to_owned())
        .px(inset)
        .text_size(SECTION_LABEL_SIZE)
        .line_height(HEADING_LINE_HEIGHT)
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(cx.theme().muted_foreground)
        .child(HEADING)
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
                    opened_by_slash: false,
                    query_was_empty: true,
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

    /// [`ChatView::open_command_drawer`] for a slash typed into the empty composer, which a
    /// second slash can undo.
    pub(super) fn open_command_drawer_on_typed_slash(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_command_drawer(window, cx);
        if let Some(drawer) = self.drawer.as_mut() {
            drawer.opened_by_slash = true;
        }
    }

    fn drawer_query_changed(&mut self, query: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drawer) = self.drawer.as_mut() else {
            return;
        };
        let was_empty = std::mem::replace(&mut drawer.query_was_empty, query.is_empty());
        let second_slash = drawer.opened_by_slash && was_empty && query == DRAWER_TRIGGER;
        // A refused message can come back to the composer while the drawer is open, and the
        // slashes must not replace it.
        if second_slash && self.composer.read(cx).value().is_empty() {
            self.close_command_drawer(window, cx);
            self.start_escaped_message(window, cx);
        }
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
        let list_inset = window.rem_size() * TOOLKIT_LIST_INSET_REMS;
        let this = cx.weak_entity();
        let queried = this.clone();
        let list = Command::new(&drawer.list)
            .bordered(false)
            // The toolkit rounds a row by the list's radius less the list's inset.
            .rounded(ROW_RADIUS + list_inset)
            .header(move |_, _, cx| heading(list_inset, cx))
            .placeholder(QUERY_PLACEHOLDER)
            .max_h(LIST_MAX_HEIGHT)
            .filterable(false)
            .items(commands.iter().copied().map(row))
            .on_query(move |query, window, cx| {
                queried
                    .update(cx, |view, cx| view.drawer_query_changed(query, window, cx))
                    .ok();
            })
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
            docked_surface()
                .id("command-drawer")
                .debug_selector(|| COMMAND_DRAWER_SELECTOR.to_owned())
                .role(gpui::Role::Group)
                .aria_label(TITLE)
                .track_focus(&drawer.focus)
                .bg(cx.theme().popover)
                .border_color(cx.theme().border)
                .pt(PADDING)
                .pb(PADDING - list_inset)
                .px(PADDING - list_inset)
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
