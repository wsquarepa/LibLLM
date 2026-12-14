//! The drawer over the composer: it rests on the composer card's top edge and floats over the chat
//! and the docked banner, so opening it moves nothing. It has no query line of its own; the
//! composer's text is its query (see [`drawer_for`]).
//!
//! The composer keeps the keyboard focus. Up and Down move the highlighted row, Tab fills its text
//! in, and the key that sends takes it: a command runs, which for `/macro` lists the Macros, a Macro
//! is filled in for its arguments, or runs when its name is typed in full, and a character is
//! mentioned. Escape closes the drawer and puts back what was typed before a row
//! filled anything in. A click runs a command, fills a Macro in and mentions a character.
//! Over a message, which Ctrl/Cmd+K leaves as it is, Tab runs a command too.
//!
//! The owner gives the Macros ahead ([`ChatView::show_macros`]), so each key has a list to act on.
//! Macros that could not be read say why in the drawer for as long as one's name is being typed.

use adamantine_core::macros::Macro;
use adamantine_core::text::error_chain;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Context, Div, FontWeight, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Pixels, SharedString, Stateful, StatefulInteractiveElement as _,
    Styled as _, Window, div, px,
};
use gpui_component::input::Position;
use gpui_component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};

use super::ChatView;
use super::dock::docked_surface;
use super::drawer::{Accept, Beneath, Drawer, Row, Unlisted, commands_over_draft, drawer_for};
use crate::theme::type_scale::{BADGE_SIZE, SECONDARY_SIZE, SECTION_LABEL_SIZE};

pub const DRAWER_SELECTOR: &str = "composer-drawer";
pub const DRAWER_HEADING_SELECTOR: &str = "composer-drawer-heading";
/// Names the line that says why there are no Macros to list.
pub const DRAWER_UNLISTED_SELECTOR: &str = "composer-drawer-unlisted";

/// What Ctrl/Cmd+K types into the empty composer to open the drawer.
const DRAWER_TRIGGER: &str = "/";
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

/// Names the drawer row called `name`: a command with its slash, a Macro or a character.
pub fn drawer_row_selector(name: &str) -> String {
    format!("composer-drawer-row-{name}")
}

/// Names the name in the drawer row called `name`.
pub fn drawer_name_selector(name: &str) -> String {
    format!("composer-drawer-name-{name}")
}

/// Names the category at the right end of the drawer row of the command called `name`.
pub fn drawer_category_selector(name: &str) -> String {
    format!("composer-drawer-category-{name}")
}

/// What `row` shows: its icon, its name, its detail, which is cut short first when the drawer is
/// narrow, and its category.
fn row_content(row: &Row, cx: &App) -> Div {
    let theme = cx.theme();
    let row_selector = drawer_row_selector(&row.name);
    let name_selector = drawer_name_selector(&row.name);
    let category = row.category.map(|category| {
        let selector = drawer_category_selector(&row.name);
        div()
            .debug_selector(move || selector)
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
            .child(category)
    });
    h_flex()
        .debug_selector(move || row_selector)
        .flex_1()
        .min_w_0()
        .gap(ROW_GAP)
        .items_center()
        .text_size(SECONDARY_SIZE)
        .line_height(ROW_LINE_HEIGHT)
        .child(
            Icon::new(row.icon)
                .with_size(ICON_SIZE)
                .flex_shrink_0()
                .text_color(theme.muted_foreground),
        )
        .child(
            div()
                .debug_selector(move || name_selector)
                .min_w_0()
                .truncate()
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.foreground)
                .child(row.name.clone()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(theme.muted_foreground)
                .child(row.detail.clone()),
        )
        .children(category)
}

/// The heading over the list, in line with the rows' own left edge.
fn heading_element(heading: &'static str, cx: &App) -> Div {
    div()
        .debug_selector(|| DRAWER_HEADING_SELECTOR.to_owned())
        .px(ROW_PADDING_X)
        .text_size(SECTION_LABEL_SIZE)
        .line_height(HEADING_LINE_HEIGHT)
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(cx.theme().muted_foreground)
        .child(heading)
}

fn unlisted_element(unlisted: &Unlisted, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    let (line, color) = match unlisted {
        Unlisted::Reading => (
            SharedString::from("The macros are still being read."),
            theme.muted_foreground,
        ),
        Unlisted::Failed(reason) => (reason.clone(), theme.danger),
    };
    div()
        .id(DRAWER_UNLISTED_SELECTOR)
        .debug_selector(|| DRAWER_UNLISTED_SELECTOR.to_owned())
        .role(gpui::Role::Status)
        .px(ROW_PADDING_X)
        .text_size(SECONDARY_SIZE)
        .line_height(ROW_LINE_HEIGHT)
        .text_color(color)
        .child(line)
}

impl ChatView {
    /// The drawer, while it is open.
    pub fn drawer(&self) -> Option<&Drawer> {
        self.drawer.as_ref()
    }

    /// Ctrl/Cmd+K: puts the keyboard focus in the composer and lists the commands: those that match
    /// the name being typed, or else all of them. The empty composer gets the slash that a name
    /// starts with, and a message stays as it is.
    pub(crate) fn open_command_drawer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The drawer takes the place of the other lists of choices.
        self.chips.update(cx, |chips, cx| chips.dismiss_menu(cx));
        window.focus(&self.composer_focus(cx), cx);
        let text = self.composer.read(cx).value();
        if text.is_empty() {
            self.put_in_composer(DRAWER_TRIGGER.to_owned(), window, cx);
            self.draft_changed(cx);
            return;
        }
        self.relist_drawer(cx);
        if self.drawer.is_none() || !text.starts_with(DRAWER_TRIGGER) {
            self.drawer = commands_over_draft(self.answerer());
            self.drawer_scroll.scroll_to_item(0);
            cx.notify();
        }
    }

    /// Lists the Macros as the owner read them, sorted by name, or says why it could not. The owner
    /// gives them as the database opens and after each change, and an open drawer shows them at
    /// once.
    pub(crate) fn show_macros(
        &mut self,
        listed: &anyhow::Result<Vec<Macro>>,
        cx: &mut Context<Self>,
    ) {
        self.macros = match listed {
            Ok(stored) => Ok(stored.clone()),
            Err(error) => {
                let reason = error_chain(error.as_ref());
                Err(Unlisted::Failed(
                    format!("The macros could not be listed: {reason}").into(),
                ))
            }
        };
        if self.drawer.is_some() {
            self.relist_drawer(cx);
        }
    }

    /// Opens the drawer on what matches the composer's text, or closes it when nothing does.
    /// `beneath` says how the text came to be there.
    pub(super) fn list_drawer(&mut self, beneath: Beneath, cx: &mut Context<Self>) {
        let composer = self.composer.read(cx);
        self.drawer = drawer_for(
            &composer.value(),
            composer.cursor(),
            self.answerer(),
            &self.macros,
            &self.offered_mentions(cx),
        )
        .map(|drawer| Drawer { beneath, ..drawer });
        self.drawer_scroll.scroll_to_item(0);
        cx.notify();
    }

    /// [`Self::list_drawer`] for a text that has not changed, which leaves the highlight on its row.
    /// The commands listed over a message do not follow from it and stay.
    pub(super) fn relist_drawer(&mut self, cx: &mut Context<Self>) {
        if self.is_over_draft() {
            return;
        }
        let before = self.drawer.take();
        self.list_drawer(Beneath::Typed, cx);
        if let Some(before) = before {
            self.drawer = self.drawer.take().map(|open| open.in_place_of(before));
        }
        if let Some(drawer) = &self.drawer {
            self.drawer_scroll.scroll_to_item(drawer.selected);
        }
    }

    /// Whether the drawer lists the commands over a message that they leave alone.
    pub(super) fn is_over_draft(&self) -> bool {
        let drawer = self.drawer.as_ref();
        drawer.is_some_and(|drawer| drawer.beneath == Beneath::Draft)
    }

    /// Closes the drawer and leaves the composer's text as it is.
    pub(super) fn close_drawer(&mut self, cx: &mut Context<Self>) {
        if self.drawer.take().is_some() {
            cx.notify();
        }
    }

    /// Escape: closes the drawer and puts back what was typed before a row filled anything in. The
    /// key goes on to the composer when the drawer is closed.
    pub(super) fn escape_drawer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drawer) = self.drawer.take() else {
            return;
        };
        if let Beneath::FilledIn { typed } = drawer.beneath {
            self.put_in_composer(typed, window, cx);
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// Moves the highlight by `delta` rows. The key goes on to the composer when there is none.
    pub(super) fn move_in_drawer(&mut self, delta: isize, cx: &mut Context<Self>) {
        if let Some(drawer) = self
            .drawer
            .as_mut()
            .filter(|open| open.highlighted().is_some())
        {
            drawer.move_selection(delta);
            self.drawer_scroll.scroll_to_item(drawer.selected);
            cx.stop_propagation();
            cx.notify();
        }
    }

    /// What the highlighted row does when taken as `key` says.
    pub(super) fn highlighted(&self, key: impl FnOnce(&Row) -> &Accept) -> Option<Accept> {
        self.drawer.as_ref()?.highlighted().map(key).cloned()
    }

    /// Does what taking a row does, with the composer focused.
    pub(super) fn accept(&mut self, accept: Accept, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.composer_focus(cx), cx);
        self.act(self.taking(accept, cx), window, cx);
    }

    /// Puts `text` in the composer, which may list what comes next. Escape puts back what was typed
    /// before.
    pub(super) fn fill_in(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        let typed = match self.drawer.take().map(|open| open.beneath) {
            Some(Beneath::FilledIn { typed }) => typed,
            Some(Beneath::Typed | Beneath::Draft) | None => {
                self.composer.read(cx).value().to_string()
            }
        };
        self.put_in_composer(text, window, cx);
        self.open.note = None;
        self.list_drawer(Beneath::FilledIn { typed }, cx);
    }

    /// Replaces the composer's text with `text`, with the caret at its end. The draft reports no
    /// change.
    fn put_in_composer(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.composer.update(cx, |composer, cx| {
            composer.set_value(text, window, cx);
            composer.set_cursor_position(Position::new(0, u32::MAX), window, cx);
        });
    }

    /// The open drawer, which the composer floats on the card's top edge and which shrinks to the
    /// room that leaves it.
    pub(super) fn drawer_element(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let drawer = self.drawer.as_ref()?;
        let body: AnyElement = match &drawer.listed {
            Err(unlisted) => unlisted_element(unlisted, cx).into_any_element(),
            Ok(rows) => v_flex()
                .id("composer-drawer-rows")
                .role(gpui::Role::ListBox)
                .aria_label(drawer.heading)
                .max_h(LIST_MAX_HEIGHT)
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&self.drawer_scroll)
                .children(rows.iter().enumerate().map(|(index, row)| {
                    let selected = index == drawer.selected;
                    h_flex()
                        .id(("composer-drawer-row", index))
                        .role(gpui::Role::ListBoxOption)
                        .aria_label(row.label())
                        .aria_selected(selected)
                        .flex_shrink_0()
                        .h(ROW_HEIGHT)
                        .px(ROW_PADDING_X)
                        .rounded(ROW_RADIUS)
                        .when(selected, |row| row.bg(cx.theme().accent))
                        .on_click(cx.listener(move |view, _, window, cx| {
                            if let Some(drawer) = view.drawer.as_mut() {
                                drawer.selected = index;
                            }
                            if let Some(accept) = view.highlighted(|row| &row.click) {
                                view.accept(accept, window, cx);
                            }
                        }))
                        .child(row_content(row, cx))
                }))
                .into_any_element(),
        };
        let theme = cx.theme();
        let surface = docked_surface()
            .id(DRAWER_SELECTOR)
            .min_h_0()
            .debug_selector(|| DRAWER_SELECTOR.to_owned())
            .role(gpui::Role::Group)
            .aria_label(drawer.title)
            .bg(theme.popover)
            .border_color(theme.border)
            .p(PADDING)
            .gap(HEADING_GAP)
            .child(heading_element(drawer.heading, cx))
            .child(body);
        Some(surface)
    }
}
