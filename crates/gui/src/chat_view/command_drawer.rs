//! The command drawer: the slash commands matching what is typed in the composer, docked on the
//! composer card. It has no query line of its own; the composer's text is its query.
//!
//! It is drawn whenever the composer holds a command name being typed (see
//! [`Suggestions::for_text`](crate::command_suggestions::Suggestions::for_text)). The composer
//! keeps the keyboard focus: Up and Down move the highlighted row, Tab or Enter takes it into the
//! composer, Enter on a complete name runs it, and Escape closes the drawer and keeps the text.
//! Clicking a row runs its command.

use adamantine_core::commands::CommandInfo;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, Context, Div, FontWeight, InteractiveElement as _, ParentElement as _, Pixels, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use gpui_component::input::Position;
use gpui_component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};

use super::dock::docked_surface;
use super::{ChatView, DRAWER_TRIGGER};
use crate::slash_commands;
use crate::theme::type_scale::{BADGE_SIZE, SECONDARY_SIZE, SECTION_LABEL_SIZE};

pub const COMMAND_DRAWER_SELECTOR: &str = "command-drawer";
/// Names the "Commands" heading at the top of the drawer.
pub const COMMAND_DRAWER_HEADING_SELECTOR: &str = "command-drawer-heading";

const TITLE: &str = "Command drawer";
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
const CATEGORY_LINE_HEIGHT: Pixels = px(15.);
const HEADING_GAP: Pixels = px(4.);

/// Names the drawer row of the command called `name` (with its slash).
pub fn drawer_row_selector(name: &str) -> String {
    format!("command-drawer-row-{name}")
}

/// Names the category at the right end of the drawer row of the command called `name`.
pub fn drawer_category_selector(name: &str) -> String {
    format!("command-drawer-category-{name}")
}

fn row_content(command: &'static CommandInfo, cx: &App) -> Div {
    let theme = cx.theme();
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
            .text_size(BADGE_SIZE)
            .line_height(CATEGORY_LINE_HEIGHT)
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.muted_foreground)
            .child(listing.category)
    });
    h_flex()
        .debug_selector(|| drawer_row_selector(command.name))
        .flex_1()
        .min_w_0()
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
fn heading(cx: &App) -> Div {
    div()
        .debug_selector(|| COMMAND_DRAWER_HEADING_SELECTOR.to_owned())
        .px(ROW_PADDING_X)
        .text_size(SECTION_LABEL_SIZE)
        .line_height(HEADING_LINE_HEIGHT)
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(cx.theme().muted_foreground)
        .child(HEADING)
}

impl ChatView {
    /// Whether the command drawer is drawn on the composer card.
    pub fn command_drawer_open(&self) -> bool {
        self.suggestions.is_some()
    }

    /// The commands the drawer lists, in the order shown. Empty while it is closed.
    pub fn drawer_commands(&self) -> Vec<&'static str> {
        self.suggestions
            .as_ref()
            .map_or_else(Vec::new, |s| s.items().iter().map(|c| c.name).collect())
    }

    /// The highlighted command, which Tab or Enter would take.
    pub fn highlighted_command(&self) -> Option<&'static str> {
        self.suggestions.as_ref().map(|s| s.selected().name)
    }

    /// Ctrl/Cmd+K: puts the keyboard focus in the composer and, when it is empty, types the slash
    /// that opens the drawer. A draft is never edited: with a command name being typed the drawer
    /// opens on it again, and with a message the shortcut only focuses the composer.
    pub(crate) fn open_command_drawer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The drawer takes the place of the other lists of choices.
        self.chips.update(cx, |chips, cx| chips.dismiss_menu(cx));
        window.focus(&self.composer_focus(cx), cx);
        if self.composer.read(cx).value().is_empty() {
            self.composer.update(cx, |composer, cx| {
                composer.set_value(DRAWER_TRIGGER, window, cx);
                composer.set_cursor_position(Position::new(0, u32::MAX), window, cx);
            });
            self.draft_changed(cx);
        } else {
            self.list_commands_for_draft(cx);
        }
    }

    /// Runs the command of the drawer row at `index`, as if its name were typed and sent.
    fn run_drawer_row(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(command) = self.suggestions.as_ref().and_then(|s| s.items().get(index)) else {
            return;
        };
        let name = command.name;
        window.focus(&self.composer_focus(cx), cx);
        self.composer
            .update(cx, |composer, cx| composer.set_value(name, window, cx));
        self.submit_composer(window, cx);
    }

    pub(super) fn drawer_element(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let suggestions = self.suggestions.as_ref()?;
        let selected = suggestions.selected_index();
        let rows = suggestions
            .items()
            .iter()
            .enumerate()
            .map(|(index, &command)| {
                h_flex()
                    .id(("command-drawer-row", index))
                    .flex_shrink_0()
                    .h(ROW_HEIGHT)
                    .px(ROW_PADDING_X)
                    .rounded(ROW_RADIUS)
                    .when(index == selected, |row| row.bg(cx.theme().accent))
                    .on_click(cx.listener(move |view, _, window, cx| {
                        view.run_drawer_row(index, window, cx);
                    }))
                    .child(row_content(command, cx))
            })
            .collect::<Vec<_>>();
        Some(
            docked_surface()
                .id("command-drawer")
                .debug_selector(|| COMMAND_DRAWER_SELECTOR.to_owned())
                .role(gpui::Role::Group)
                .aria_label(TITLE)
                .bg(cx.theme().popover)
                .border_color(cx.theme().border)
                .p(PADDING)
                .gap(HEADING_GAP)
                .child(heading(cx))
                .child(
                    v_flex()
                        .id("command-drawer-rows")
                        .max_h(LIST_MAX_HEIGHT)
                        .overflow_y_scroll()
                        .track_scroll(&self.drawer_scroll)
                        .children(rows),
                ),
        )
    }
}
