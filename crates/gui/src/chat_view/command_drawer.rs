//! The command drawer: the slash commands matching what is typed in the composer, docked on the
//! composer card. It has no query line of its own; the composer's text is its query.
//!
//! It is drawn whenever the composer holds a command name being typed (see
//! [`Suggestions::for_text`](crate::command_suggestions::Suggestions::for_text)). The composer
//! keeps the keyboard focus: Up and Down move the highlighted row, Tab or Enter takes it into the
//! composer, Enter on a complete name runs it, and Escape closes the drawer and keeps the text.
//! Clicking a row runs its command.
//!
//! After `/macro ` the drawer lists the Macros instead (see
//! [`Suggestions::for_macros`](crate::command_suggestions::Suggestions::for_macros)). The list is
//! read once when the composer enters that mode and kept until it leaves it, and Tab, Enter or a
//! click on a Macro fills its name for typing arguments.

use adamantine_app::macros::Macro;
use adamantine_core::commands::CommandInfo;
use adamantine_core::text::error_chain;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, Context, Div, FontWeight, InteractiveElement as _, ParentElement as _, Pixels, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use gpui_component::input::Position;
use gpui_component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName;

use super::dock::docked_surface;
use super::{ChatView, ChatViewEvent, DRAWER_TRIGGER};
use crate::command_suggestions::{Acceptance, MACRO_COMMAND, MacroEntry, Suggestions};
use crate::slash_commands;
use crate::theme::type_scale::{BADGE_SIZE, SECONDARY_SIZE, SECTION_LABEL_SIZE};

pub const COMMAND_DRAWER_SELECTOR: &str = "command-drawer";
/// Names the "Commands" heading at the top of the drawer.
pub const COMMAND_DRAWER_HEADING_SELECTOR: &str = "command-drawer-heading";
/// Names the "New macro…" row, which the Macro list offers alone when there are no Macros.
pub const NEW_MACRO_ROW_SELECTOR: &str = "command-drawer-new-macro";

const TITLE: &str = "Command drawer";
const HEADING: &str = "Commands";
const MACRO_HEADING: &str = "Macros";
const NEW_MACRO_LABEL: &str = "New macro…";
const NEW_MACRO_HINT: &str = "Write a reusable prompt in the Library";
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

/// Names the drawer row of the Macro called `name`.
pub fn drawer_macro_row_selector(name: &str) -> String {
    format!("command-drawer-macro-{name}")
}

/// Where the Macros the drawer lists come from.
#[derive(Debug, Default)]
pub(super) enum MacroListing {
    /// The composer is not holding a Macro name being typed.
    #[default]
    Idle,
    /// The owner was asked for the Macros and has not answered.
    Reading,
    Loaded(Vec<Macro>),
    /// The read failed. The composer says why, and the list is not asked for again until the
    /// composer leaves Macro mode.
    Failed,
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
fn heading(label: &'static str, cx: &App) -> Div {
    div()
        .debug_selector(|| COMMAND_DRAWER_HEADING_SELECTOR.to_owned())
        .px(ROW_PADDING_X)
        .text_size(SECTION_LABEL_SIZE)
        .line_height(HEADING_LINE_HEIGHT)
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(cx.theme().muted_foreground)
        .child(label)
}

fn macro_row_content(entry: &MacroEntry, cx: &App) -> Div {
    let theme = cx.theme();
    let (selector, icon, name, detail) = match entry {
        MacroEntry::Stored { name, first_line } => (
            drawer_macro_row_selector(name),
            IconName::SquareTerminal,
            name.as_str(),
            first_line.as_str(),
        ),
        MacroEntry::New => (
            NEW_MACRO_ROW_SELECTOR.to_owned(),
            IconName::Plus,
            NEW_MACRO_LABEL,
            NEW_MACRO_HINT,
        ),
    };
    h_flex()
        .debug_selector(move || selector)
        .flex_1()
        .min_w_0()
        .gap(ROW_GAP)
        .items_center()
        .text_size(SECONDARY_SIZE)
        .line_height(ROW_LINE_HEIGHT)
        .child(
            Icon::new(icon)
                .with_size(ICON_SIZE)
                .flex_shrink_0()
                .text_color(theme.muted_foreground),
        )
        .child(
            div()
                .flex_shrink_0()
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.foreground)
                .child(name.to_owned()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(theme.muted_foreground)
                .child(detail.to_owned()),
        )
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
            .map_or_else(Vec::new, |s| s.commands().iter().map(|c| c.name).collect())
    }

    /// The Macros the drawer lists as (name, first line of the template), in the order shown.
    /// Empty while it is closed, lists commands, or offers "New macro…".
    pub fn drawer_macros(&self) -> Vec<(String, String)> {
        self.suggestions.as_ref().map_or_else(Vec::new, |s| {
            s.macros()
                .iter()
                .filter_map(|entry| match entry {
                    MacroEntry::Stored { name, first_line } => {
                        Some((name.clone(), first_line.clone()))
                    }
                    MacroEntry::New => None,
                })
                .collect()
        })
    }

    /// The highlighted command, which Tab or Enter would take.
    pub fn highlighted_command(&self) -> Option<&'static str> {
        self.suggestions
            .as_ref()
            .and_then(Suggestions::selected_command)
            .map(|command| command.name)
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
        let Some(command) = self
            .suggestions
            .as_ref()
            .and_then(|s| s.commands().get(index))
        else {
            return;
        };
        let name = command.name;
        window.focus(&self.composer_focus(cx), cx);
        self.composer
            .update(cx, |composer, cx| composer.set_value(name, window, cx));
        self.submit_composer(window, cx);
    }

    /// Fills `/macro ` and lists the Macros, which running `/macro` without a name does.
    pub(crate) fn start_macro_entry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.composer_focus(cx), cx);
        self.composer.update(cx, |composer, cx| {
            composer.set_value(format!("{MACRO_COMMAND} "), window, cx);
            composer.set_cursor_position(Position::new(0, u32::MAX), window, cx);
        });
        self.draft_changed(cx);
    }

    /// The suggestions of the Macro list for `text`, asking the owner for the Macros first when
    /// the composer has just entered Macro mode.
    pub(super) fn macro_suggestions(
        &mut self,
        text: &str,
        cx: &mut Context<Self>,
    ) -> Option<Suggestions> {
        match &self.macro_listing {
            MacroListing::Idle => {
                self.macro_listing = MacroListing::Reading;
                cx.emit(ChatViewEvent::ListMacros);
                None
            }
            MacroListing::Reading | MacroListing::Failed => None,
            MacroListing::Loaded(stored) => Suggestions::for_macros(text, stored),
        }
    }

    /// Shows the Macros the owner read, unless the composer has left Macro mode since it asked.
    pub(crate) fn show_macro_list(
        &mut self,
        listed: anyhow::Result<Vec<Macro>>,
        cx: &mut Context<Self>,
    ) {
        if !matches!(self.macro_listing, MacroListing::Reading) {
            return;
        }
        match listed {
            Ok(stored) => self.macro_listing = MacroListing::Loaded(stored),
            Err(error) => {
                self.macro_listing = MacroListing::Failed;
                self.show_note(error_chain(error.as_ref()), cx);
            }
        }
        self.list_commands_for_draft(cx);
    }

    /// Reads the Macros again after the Library, where they may have changed, when the composer
    /// still holds a Macro name being typed and the drawer was waiting for that.
    pub(crate) fn relist_macros(&mut self, cx: &mut Context<Self>) {
        let in_macro_mode =
            crate::command_suggestions::macro_name_prefix(&self.composer.read(cx).value())
                .is_some();
        if in_macro_mode && matches!(self.macro_listing, MacroListing::Idle) {
            self.list_commands_for_draft(cx);
        }
    }

    /// Forgets the suggestions and the Macros read for them, for a composer whose text was set
    /// without the draft reporting a change.
    pub(super) fn forget_command_listing(&mut self) {
        self.suggestions = None;
        self.macro_listing = MacroListing::Idle;
    }

    /// Takes the Macro row at `index` as Tab or Enter would.
    fn pick_macro_row(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(suggestions) = self.suggestions.as_mut() {
            suggestions.select(index);
        }
        window.focus(&self.composer_focus(cx), cx);
        self.accept_suggestion(window, cx);
    }

    /// Acts on an accepted suggestion that is not a command to run: Fill puts its text in the
    /// composer, and NewMacro leaves for the Library.
    pub(super) fn apply_acceptance(
        &mut self,
        acceptance: &Acceptance,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match acceptance {
            Acceptance::Run => {}
            Acceptance::Fill(text) => {
                self.composer.update(cx, |composer, cx| {
                    composer.set_value(text.clone(), window, cx);
                    composer.set_cursor_position(Position::new(0, u32::MAX), window, cx);
                });
                self.list_commands_for_draft(cx);
            }
            Acceptance::NewMacro => {
                self.forget_command_listing();
                cx.emit(ChatViewEvent::NewMacro);
                cx.notify();
            }
        }
    }

    pub(super) fn drawer_element(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let suggestions = self.suggestions.as_ref()?;
        let selected = suggestions.selected_index();
        let row = |index: usize| {
            h_flex()
                .id(("command-drawer-row", index))
                .flex_shrink_0()
                .h(ROW_HEIGHT)
                .px(ROW_PADDING_X)
                .rounded(ROW_RADIUS)
                .when(index == selected, |row| row.bg(cx.theme().accent))
        };
        let (label, rows) = if suggestions.macros().is_empty() {
            let rows = suggestions
                .commands()
                .iter()
                .enumerate()
                .map(|(index, &command)| {
                    row(index)
                        .on_click(cx.listener(move |view, _, window, cx| {
                            view.run_drawer_row(index, window, cx);
                        }))
                        .child(row_content(command, cx))
                })
                .collect::<Vec<_>>();
            (HEADING, rows)
        } else {
            let rows = suggestions
                .macros()
                .iter()
                .enumerate()
                .map(|(index, entry)| {
                    row(index)
                        .on_click(cx.listener(move |view, _, window, cx| {
                            view.pick_macro_row(index, window, cx);
                        }))
                        .child(macro_row_content(entry, cx))
                })
                .collect::<Vec<_>>();
            (MACRO_HEADING, rows)
        };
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
                .child(heading(label, cx))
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
