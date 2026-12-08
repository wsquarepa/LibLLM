//! The command drawer: the slash commands matching what is typed in the composer, resting on the
//! composer card's top edge and floating over the chat, so opening it moves nothing. It has no
//! query line of its own; the composer's text is its query.
//!
//! It is drawn whenever the composer holds a command name being typed (see
//! [`Suggestions::for_text`](crate::command_suggestions::Suggestions::for_text)). The composer
//! keeps the keyboard focus: Up and Down move the highlighted row, Tab or Enter takes it into the
//! composer, Enter on a complete name runs it, and Escape closes the drawer and keeps the text.
//! Clicking a row runs its command.
//!
//! After `/macro ` the drawer lists the Macros instead (see
//! [`Suggestions::for_macros`](crate::command_suggestions::Suggestions::for_macros)). The list is
//! read when the composer enters that mode and again after the Library closes, and Tab, a click
//! or Enter on a partial name fills a Macro's name for typing arguments. Enter on a name typed in
//! full runs the Macro. Enter pressed while the list is being read takes effect once it is read,
//! and a read that fails is said in the drawer for as long as the composer stays in Macro mode.

use adamantine_core::commands::CommandInfo;
use adamantine_core::macros::Macro;
use adamantine_core::text::error_chain;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, Context, Div, ElementId, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, SharedString, Stateful, StatefulInteractiveElement as _,
    Styled as _, Window, div, px,
};
use gpui_component::input::Position;
use gpui_component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName;

use super::dock::docked_surface;
use super::{ChatView, ChatViewEvent, DRAWER_TRIGGER};
use crate::command_suggestions::{
    AcceptKey, Acceptance, Entries, MACRO_COMMAND, MacroEntry, Suggestions, macro_name_prefix,
};
use crate::slash_commands;
use crate::theme::type_scale::{BADGE_SIZE, SECONDARY_SIZE, SECTION_LABEL_SIZE};

pub const COMMAND_DRAWER_SELECTOR: &str = "command-drawer";
/// Names the "Commands" heading at the top of the drawer.
pub const COMMAND_DRAWER_HEADING_SELECTOR: &str = "command-drawer-heading";
/// Names the "New macro…" row, which the Macro list offers alone when there are no Macros.
pub const NEW_MACRO_ROW_SELECTOR: &str = "command-drawer-new-macro";
/// Names the line that says why the Macros could not be listed.
pub const MACRO_LIST_FAILURE_SELECTOR: &str = "command-drawer-macro-failure";

const TITLE: &str = "Command drawer";
const HEADING: &str = "Commands";
const MACRO_HEADING: &str = "Macros";
const NEW_MACRO_LABEL: &str = "New macro…";
const NEW_MACRO_HINT: &str = "Write a reusable prompt in the Library";
const MACRO_LIST_FAILED: &str = "Couldn't list the macros";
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

/// One row of a drawer as assistive technology hears it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DrawerOption {
    /// The row's name and what it does.
    pub label: String,
    /// Whether it is the highlighted row, which Tab or Enter takes.
    pub selected: bool,
}

impl DrawerOption {
    /// The row reading `name` and `detail`, highlighted when `selected`.
    pub(super) fn new(name: &str, detail: &str, selected: bool) -> Self {
        Self {
            label: format!("{name}, {detail}"),
            selected,
        }
    }
}

/// Whether the key that sends was pressed while the Macro list was being read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SubmitWaiting {
    No,
    /// It takes effect once the list is read, as it would have then.
    Yes,
}

/// Where the Macros the drawer lists come from.
#[derive(Debug, Default)]
pub(super) enum MacroListing {
    /// The composer is not holding a Macro name being typed.
    #[default]
    Idle,
    /// The owner was asked for the Macros and has not answered.
    Reading(SubmitWaiting),
    Loaded(Vec<Macro>),
    /// The read failed, for this reason, which the drawer shows. The list is not asked for again
    /// until the composer leaves Macro mode.
    Failed(SharedString),
}

/// The layout every drawer row shares, the mention drawer's too: an icon, the name, and a
/// detail line that is cut short first when the drawer is narrow.
pub(super) fn row_layout(
    selector: String,
    icon: Option<IconName>,
    name: &str,
    detail: &str,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    h_flex()
        .debug_selector(move || selector)
        .flex_1()
        .min_w_0()
        .gap(ROW_GAP)
        .items_center()
        .text_size(SECONDARY_SIZE)
        .line_height(ROW_LINE_HEIGHT)
        .children(icon.map(|icon| {
            Icon::new(icon)
                .with_size(ICON_SIZE)
                .flex_shrink_0()
                .text_color(theme.muted_foreground)
        }))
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

/// A drawer row's frame: an option of the drawer's list box, announced as `option` says and
/// highlighted while it is selected.
pub(super) fn drawer_row(
    id: impl Into<ElementId>,
    option: DrawerOption,
    cx: &App,
) -> Stateful<Div> {
    h_flex()
        .id(id)
        .role(gpui::Role::ListBoxOption)
        .aria_label(option.label)
        .aria_selected(option.selected)
        .flex_shrink_0()
        .h(ROW_HEIGHT)
        .px(ROW_PADDING_X)
        .rounded(ROW_RADIUS)
        .when(option.selected, |row| row.bg(cx.theme().accent))
}

fn row_content(command: &'static CommandInfo, cx: &App) -> Div {
    let theme = cx.theme();
    let listing = slash_commands::listing_of(command);
    let icon = listing.as_ref().map(|listing| listing.icon);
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
    row_layout(
        drawer_row_selector(command.name),
        icon,
        command.name,
        command.description,
        cx,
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
    match entry {
        MacroEntry::Stored { name, first_line } => row_layout(
            drawer_macro_row_selector(name),
            Some(IconName::SquareTerminal),
            name,
            first_line,
            cx,
        ),
        MacroEntry::New => row_layout(
            NEW_MACRO_ROW_SELECTOR.to_owned(),
            Some(IconName::Plus),
            NEW_MACRO_LABEL,
            NEW_MACRO_HINT,
            cx,
        ),
    }
}

impl ChatView {
    /// Whether the command drawer is drawn over the composer card.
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

    /// The rows of the command drawer as assistive technology hears them, in the order shown.
    /// Empty while it is closed.
    pub fn command_drawer_options(&self) -> Vec<DrawerOption> {
        let Some(suggestions) = self.suggestions.as_ref() else {
            return Vec::new();
        };
        let selected = suggestions.selected_index();
        match suggestions.entries() {
            Entries::Commands(items) => items
                .iter()
                .enumerate()
                .map(|(index, command)| {
                    DrawerOption::new(command.name, command.description, index == selected)
                })
                .collect(),
            Entries::Macros(entries) => entries
                .iter()
                .enumerate()
                .map(|(index, entry)| {
                    let (name, detail) = match entry {
                        MacroEntry::Stored { name, first_line } => {
                            (name.as_str(), first_line.as_str())
                        }
                        MacroEntry::New => (NEW_MACRO_LABEL, NEW_MACRO_HINT),
                    };
                    DrawerOption::new(name, detail, index == selected)
                })
                .collect(),
        }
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
                self.macro_listing = MacroListing::Reading(SubmitWaiting::No);
                cx.emit(ChatViewEvent::ListMacros);
                None
            }
            MacroListing::Reading(_) | MacroListing::Failed(_) => None,
            MacroListing::Loaded(stored) => Suggestions::for_macros(text, stored),
        }
    }

    /// Shows the Macros the owner read, unless the composer has left Macro mode since it asked.
    /// The key that sends, pressed while they were read, then fills or runs as it would have on
    /// the list; after a failed read it does nothing, and the drawer says why.
    pub(crate) fn show_macro_list(
        &mut self,
        listed: anyhow::Result<Vec<Macro>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let MacroListing::Reading(waiting) = self.macro_listing else {
            return;
        };
        self.macro_listing = match listed {
            Ok(stored) => MacroListing::Loaded(stored),
            Err(error) => MacroListing::Failed(error_chain(error.as_ref()).into()),
        };
        self.list_commands_for_draft(cx);
        if waiting == SubmitWaiting::Yes && matches!(self.macro_listing, MacroListing::Loaded(_)) {
            self.submit_with_suggestions(window, cx);
        }
    }

    /// Holds the key that sends while the Macro list is being read, so it acts on the list once
    /// read. Returns whether it was held.
    pub(super) fn hold_submit_while_reading(&mut self) -> bool {
        match &mut self.macro_listing {
            MacroListing::Reading(waiting) => {
                *waiting = SubmitWaiting::Yes;
                true
            }
            _ => false,
        }
    }

    /// Why the Macros could not be listed, while the drawer says so.
    pub fn drawer_macro_failure(&self) -> Option<&str> {
        match &self.macro_listing {
            MacroListing::Failed(reason) => Some(reason),
            _ => None,
        }
    }

    /// Reads the Macros again after the Library, where they may have changed, when the composer
    /// holds a Macro name being typed.
    pub(crate) fn relist_macros(&mut self, cx: &mut Context<Self>) {
        if macro_name_prefix(&self.composer.read(cx).value()).is_some() {
            self.macro_listing = MacroListing::Idle;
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
        self.accept_suggestion(AcceptKey::Fill, window, cx);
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
        if let MacroListing::Failed(reason) = &self.macro_listing {
            let failure = div()
                .id(MACRO_LIST_FAILURE_SELECTOR)
                .debug_selector(|| MACRO_LIST_FAILURE_SELECTOR.to_owned())
                .role(gpui::Role::Status)
                .px(ROW_PADDING_X)
                .text_size(SECONDARY_SIZE)
                .line_height(ROW_LINE_HEIGHT)
                .text_color(cx.theme().danger)
                .child(format!("{MACRO_LIST_FAILED}: {reason}"));
            return Some(self.drawer_surface(MACRO_HEADING, failure, cx));
        }
        let suggestions = self.suggestions.as_ref()?;
        let options = self.command_drawer_options();
        let row =
            |index: usize| drawer_row(("command-drawer-row", index), options[index].clone(), cx);
        let (label, rows) = match suggestions.entries() {
            Entries::Commands(items) => {
                let rows = items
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
            }
            Entries::Macros(entries) => {
                let rows = entries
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
            }
        };
        let rows = self.drawer_rows("command-drawer-rows", label, rows);
        Some(self.drawer_surface(label, rows, cx))
    }

    /// The scrolling list box of a drawer's `rows`, called `label` to assistive technology, which
    /// keeps the highlighted one in view.
    pub(super) fn drawer_rows(
        &self,
        id: &'static str,
        label: &'static str,
        rows: Vec<Stateful<Div>>,
    ) -> Stateful<Div> {
        v_flex()
            .id(id)
            .role(gpui::Role::ListBox)
            .aria_label(label)
            .max_h(LIST_MAX_HEIGHT)
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.drawer_scroll)
            .children(rows)
    }

    fn drawer_surface(
        &self,
        label: &'static str,
        body: impl IntoElement,
        cx: &App,
    ) -> Stateful<Div> {
        self.floating_drawer(COMMAND_DRAWER_SELECTOR, TITLE, label, body, cx)
    }

    /// A drawer's frame, named `selector` and called `title` to assistive technology, with
    /// `label` as its heading over `body`. It is out of the flow, rises from the card's top edge
    /// as far as the chat pane's top (as the card was last painted), and keeps the pointer from
    /// reaching the messages behind it.
    pub(super) fn floating_drawer(
        &self,
        selector: &'static str,
        title: &'static str,
        label: &'static str,
        body: impl IntoElement,
        cx: &App,
    ) -> Stateful<Div> {
        let room = self.chat_top.get().zip(self.card_top.get());
        docked_surface()
            .id(selector)
            .absolute()
            .bottom_full()
            .left_0()
            .right_0()
            .occlude()
            .when_some(room, |surface, (chat_top, card_top)| {
                surface.max_h(card_top - chat_top)
            })
            .debug_selector(move || selector.to_owned())
            .role(gpui::Role::Group)
            .aria_label(title)
            .bg(cx.theme().popover)
            .border_color(cx.theme().border)
            .p(PADDING)
            .gap(HEADING_GAP)
            .child(heading(label, cx))
            .child(body)
    }
}
