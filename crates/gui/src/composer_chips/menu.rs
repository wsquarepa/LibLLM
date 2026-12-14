//! The list every chip menu is built on. A chip says what its menu holds as a [`Menu`] of
//! [`Row`]s, and this module filters, highlights, draws and picks from that alone: a heading, an
//! optional filter, rows that scroll under it with the check on their left, then "New …" and the
//! menu's own [`Footer`]. The arrows move a highlight over the rows that do something, and Enter
//! picks the highlighted one. F2 edits it, Ctrl/Cmd+D duplicates it and Ctrl/Cmd+N starts a new
//! one, in a menu whose rows can.
//!
//! A multi-select menu (see [`Menu::multi_select`]) keeps its rows as checkboxes and stays open
//! when one is picked. There Enter opens the highlighted row instead, and Space picks it, and the
//! other three keys do nothing. Space is also a character of the filter, so while the filter has
//! the focus it picks only when the filter is empty or once an arrow has moved the highlight since
//! the filter last changed. A click on a row leaves the focus on the menu itself, which cannot
//! type, so there Space always picks. A button of the menu that has the focus keeps Space.
//!
//! A row is addressed by its position among all of the menu's rows, filtered out or not.

use std::ops::Range;
use std::sync::Arc;

use adamantine_app::prompt::Activation;
use adamantine_app::session_prompt::CardSlot;
use adamantine_core::group_chat::ChatMode;
use gpui::{
    AnyElement, App, AppContext as _, BoxShadow, Context, Div, Entity, FocusHandle, Focusable as _,
    Image, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Role, ScrollHandle,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Subscription, Toggled,
    WeakEntity, Window, div, hsla, point, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Escape, Input, InputEvent, InputState};
use gpui_component::tooltip::Tooltip;
use gpui_component::{
    ActiveTheme as _, Icon, IconName, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use gpui_kit_assets::IconName as ExtraIcon;
use uuid::Uuid;

use super::note::NoteSection;
use super::{
    CHECKED_CHOICE_SELECTOR, CHIP_MENU_SELECTOR, ChipEvent, ComposerChips, MENU_PORTRAIT_WIDTH,
    NAME_LINE_HEIGHT, cast, prompt, row_text, world_books,
};
use crate::dialog_controls::scroll_to;
use crate::keyboard::{
    ActivateItem, CHIP_MENU_CONTEXT, CHIP_ROW_ACTION_CONTEXT, CursorDirection, NextItem,
    PreviousItem,
};
use crate::library::{DuplicateItem, EditItem, NewItem};
use crate::long_text::LongTextField;
use crate::portrait::portrait;
use crate::theme::type_scale::{CONTEXT_STRIP_SIZE, SECONDARY_SIZE};

const MENU_WIDTH: Pixels = px(320.);
const MENU_PADDING: Pixels = px(4.);
const MENU_ITEM_GAP: f32 = 2.;
const ROW_HEIGHT: f32 = 48.;
/// The most rows on show at once. A menu with less room above its chip shows fewer.
const VISIBLE_ROWS: f32 = 6.;
const LIST_MAX_HEIGHT: Pixels = px(VISIBLE_ROWS * ROW_HEIGHT + (VISIBLE_ROWS - 1.) * MENU_ITEM_GAP);
/// How far down the list a menu opens with its choice, which the smallest window has room for.
const LOWEST_CHOICE: usize = 2;
/// A menu with less room than this has too little for its rows beside what follows them.
const ONE_SCROLL_BELOW: Pixels = px(480.);
pub(super) const ROW_PADDING_X: Pixels = px(8.);
pub(super) const ROW_CONTENT_GAP: Pixels = px(8.);
const HEADING_PADDING_Y: Pixels = px(6.);
const HEADING_LINE_HEIGHT: Pixels = px(15.);
/// The size of the icons in a menu.
pub(super) const ICON_SIZE: Pixels = px(14.);
/// The inset of a section a menu puts below its rows, and the gap inside one.
pub(super) const SECTION_PADDING: Pixels = px(8.);
const DIVIDER_HEIGHT: Pixels = px(1.);
const EMPTY_FILTER_RESULT: &str = "No results found.";
const CHECKBOX_RADIUS: Pixels = px(3.);
const ACTION_SIZE: Pixels = px(26.);
const NEW_ROW_HEIGHT: Pixels = px(35.);
const NEW_ROW_PADDING: Pixels = px(8.);
const NEW_ROW_GAP: Pixels = px(8.);
const SHADOW_OFFSET_Y: Pixels = px(8.);
/// GPUI takes a shadow's blur as the Gaussian's deviation, half of the design's 24 px radius.
const SHADOW_BLUR: Pixels = px(12.);
const SHADOW_ALPHA: f32 = 0.12;

/// What a chip's menu holds.
pub(super) struct Menu {
    pub(super) heading: &'static str,
    /// The placeholder of the filter, in a menu that may grow long enough to need one.
    pub(super) filter: Option<&'static str>,
    /// Whether the menu picks any number of its rows, and so stays open when one is picked.
    /// F2, Ctrl/Cmd+D and Ctrl/Cmd+N do nothing in such a menu.
    pub(super) multi_select: bool,
    pub(super) rows: Vec<Row>,
    /// The "New …" row under the others.
    pub(super) new: Option<NewRow>,
    pub(super) footer: Footer,
}

pub(super) struct NewRow {
    pub(super) selector: &'static str,
    pub(super) label: &'static str,
    pub(super) event: ChipEvent,
}

/// What only one menu has, below everything else.
pub(super) enum Footer {
    None,
    SpeakerMode(ChatMode),
    ActiveEntries(Vec<Activation>),
    Prompt {
        linked: Uuid,
        card: CardSlot,
        note: Option<NoteSection>,
    },
}

#[derive(Default)]
pub(super) struct Row {
    /// Names the row so headless tests can find it.
    pub(super) selector: String,
    /// The row's name, which is what the filter matches.
    pub(super) label: SharedString,
    /// What a screen reader announces instead of the label, when that says more.
    pub(super) announced: Option<SharedString>,
    pub(super) picture: Option<Picture>,
    pub(super) second: Option<SecondLine>,
    pub(super) check: Check,
    pub(super) mark: Option<Mark>,
    /// What picking the row reports, when it can be picked.
    pub(super) pick: Option<ChipEvent>,
    pub(super) edit: Option<RowAction>,
    pub(super) duplicate: Option<RowAction>,
}

/// The portrait of a row, a monogram of its label without an image.
pub(super) struct Picture(pub(super) Option<Arc<Image>>);

/// What stands under a row's name.
pub(super) enum SecondLine {
    Text(SharedString),
    /// A bar as long as the talkativeness, from 0 to 1.
    Talkativeness(f32),
}

/// What stands between a row's text and its buttons, with the id of what the row shows.
pub(super) enum Mark {
    NextLikely(Uuid),
    Speaking(Uuid),
    /// A member of the cast that is neither, whose name is cut as short as a marked one's.
    Unmarked,
    EverySession(Uuid),
}

/// What a row does besides being picked.
pub(super) struct RowAction {
    /// Names the button that does it; `None` leaves it to the key, for a row that picking does
    /// the same for.
    pub(super) button: Option<String>,
    pub(super) event: ChipEvent,
}

/// Whether a menu row is checked, and whether the menu can take its check off.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Check {
    #[default]
    Unchecked,
    Checked,
    /// Checked by something the menu cannot change, so its check and text are drawn muted.
    Fixed,
}

impl Check {
    /// [`Check::Checked`] when `checked`, else [`Check::Unchecked`].
    pub(super) fn when(checked: bool) -> Self {
        if checked {
            Self::Checked
        } else {
            Self::Unchecked
        }
    }
}

impl Menu {
    /// The author's note's field while it is expanded, when the menu shows nothing else.
    fn expanded_note(&self) -> Option<&Entity<LongTextField>> {
        match &self.footer {
            Footer::Prompt {
                note: Some(note), ..
            } if note.expanded => Some(note.text_field()),
            Footer::Prompt { .. }
            | Footer::None
            | Footer::SpeakerMode(_)
            | Footer::ActiveEntries(_) => None,
        }
    }
}

impl Row {
    /// Whether the highlight stops on the row, as it does on one that can be opened but not
    /// picked.
    fn selectable(&self) -> bool {
        self.pick.is_some() || self.edit.is_some()
    }
}

/// The line across a menu between its rows and a section below them.
pub(super) fn divider(cx: &App) -> Div {
    div()
        .h(DIVIDER_HEIGHT)
        .flex_shrink_0()
        .bg(cx.theme().border)
}

/// A muted line of small text, named by its own text so headless tests can find it.
pub(super) fn muted_line(text: SharedString, cx: &App) -> Div {
    let selector = text.to_string();
    div()
        .debug_selector(move || selector)
        .text_size(SECONDARY_SIZE)
        .text_color(cx.theme().muted_foreground)
        .child(text)
}

/// The keyboard and scroll state of one opening of a menu, so each opening starts afresh.
pub(super) struct MenuState {
    pub(super) view: MenuView,
    /// Whether an arrow, rather than the filter or the pointer, put the highlight where it is.
    stepped: bool,
    _filtering: Option<Subscription>,
}

/// The part of a menu's state it is drawn from.
#[derive(Clone)]
pub(super) struct MenuView {
    focus: FocusHandle,
    filter: Option<Entity<InputState>>,
    /// The row the keyboard or the pointer is on. `None` right after opening, so that Enter
    /// pressed then changes nothing.
    highlighted: Option<usize>,
    scroll: ScrollHandle,
}

impl MenuState {
    /// The state `menu` opens in: with a filter field if it asks for one, and scrolled to the choice
    /// it has made, if it is of one.
    pub(super) fn new(
        menu: Option<&Menu>,
        window: &mut Window,
        cx: &mut Context<ComposerChips>,
    ) -> Self {
        let scroll = ScrollHandle::new();
        let chosen = menu
            .filter(|menu| !menu.multi_select)
            .and_then(|menu| menu.rows.iter().position(|row| row.check == Check::Checked));
        if let Some(chosen) = chosen {
            let below = place_of_row(chosen).end - place_of_row(LOWEST_CHOICE).end;
            scroll.set_offset(point(px(0.), -below.max(px(0.))));
        }
        let filter = menu
            .and_then(|menu| menu.filter)
            .map(|placeholder| cx.new(|cx| InputState::new(window, cx).placeholder(placeholder)));
        let filtering = filter.as_ref().map(|filter| {
            cx.subscribe_in(filter, window, |chips, _, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    chips.highlight_first_match(cx);
                }
            })
        });
        Self {
            view: MenuView {
                focus: cx.focus_handle(),
                filter,
                highlighted: None,
                scroll,
            },
            stepped: false,
            _filtering: filtering,
        }
    }
}

impl MenuView {
    /// What takes the keyboard while the menu is open: its filter, else the menu itself.
    pub(super) fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.filter
            .as_ref()
            .map_or_else(|| self.focus.clone(), |filter| filter.focus_handle(cx))
    }

    fn query(&self, cx: &App) -> String {
        self.filter
            .as_ref()
            .map_or_else(String::new, |filter| filter.read(cx).value().to_string())
    }
}

/// The rows whose label contains `query`, ignoring case.
fn matching(rows: &[Row], query: &str) -> Vec<usize> {
    let query = query.trim().to_lowercase();
    rows.iter()
        .enumerate()
        .filter(|(_, row)| row.label.to_lowercase().contains(&query))
        .map(|(index, _)| index)
        .collect()
}

/// The row an arrow moves to from `current`, going round at either end. `selectable` lists the
/// rows on show that the highlight stops on, in order.
fn next_row(
    selectable: &[usize],
    current: Option<usize>,
    direction: CursorDirection,
) -> Option<usize> {
    let count = selectable.len();
    let at = current.and_then(|current| selectable.iter().position(|&row| row == current));
    let to = match (at, direction) {
        (Some(at), CursorDirection::Next) => (at + 1).checked_rem(count)?,
        (Some(at), CursorDirection::Previous) => (at + count - 1).checked_rem(count)?,
        (None, CursorDirection::Next) => 0,
        (None, CursorDirection::Previous) => count.checked_sub(1)?,
    };
    selectable.get(to).copied()
}

/// From where to where the row at `position` of those on show goes in the list.
fn place_of_row(position: usize) -> Range<Pixels> {
    let top = position as f32 * (ROW_HEIGHT + MENU_ITEM_GAP);
    px(top)..px(top + ROW_HEIGHT)
}

impl ComposerChips {
    /// Moves the highlight to `row` of those `shown` and scrolls it into view.
    fn reveal(&mut self, row: Option<usize>, shown: &[usize], cx: &mut Context<Self>) {
        let Some(menu) = self.menu.as_mut() else {
            return;
        };
        menu.state.view.highlighted = row;
        if let Some(position) = shown.iter().position(|&shown| Some(shown) == row) {
            scroll_to(&menu.state.view.scroll, place_of_row(position));
        }
        cx.notify();
    }

    /// What the open menu holds.
    fn open_contents(&self, cx: &App) -> Option<Menu> {
        self.contents(self.open_menu_kind()?, cx)
    }

    /// The open menu's rows that the filter shows, and those of them the highlight stops on.
    fn shown_rows(&self, cx: &App) -> Option<(Vec<usize>, Vec<usize>)> {
        let rows = self.open_contents(cx)?.rows;
        let shown = matching(&rows, &self.menu.as_ref()?.state.view.query(cx));
        let selectable = shown
            .iter()
            .copied()
            .filter(|&row| rows[row].selectable())
            .collect();
        Some((shown, selectable))
    }

    fn step_highlight(&mut self, direction: CursorDirection, cx: &mut Context<Self>) {
        let Some((shown, selectable)) = self.shown_rows(cx) else {
            return;
        };
        let current = self
            .menu
            .as_ref()
            .and_then(|menu| menu.state.view.highlighted);
        self.reveal(next_row(&selectable, current, direction), &shown, cx);
        if let Some(menu) = self.menu.as_mut() {
            menu.state.stepped = true;
        }
    }

    fn highlight_first_match(&mut self, cx: &mut Context<Self>) {
        let Some((shown, selectable)) = self.shown_rows(cx) else {
            return;
        };
        self.reveal(selectable.first().copied(), &shown, cx);
        if let Some(menu) = self.menu.as_mut() {
            menu.state.stepped = false;
        }
    }

    /// Moves the highlight to the row the pointer is on, which an arrow then no longer put there.
    fn highlight(&mut self, row: usize, cx: &mut Context<Self>) {
        if let Some(menu) = self.menu.as_mut() {
            menu.state.view.highlighted = Some(row);
            menu.state.stepped = false;
            cx.notify();
        }
    }

    fn highlighted_row(&self, cx: &App) -> Option<Row> {
        let row = self.menu.as_ref()?.state.view.highlighted?;
        self.open_contents(cx)?.rows.into_iter().nth(row)
    }

    fn highlighted_edit(&self, cx: &App) -> Option<ChipEvent> {
        Some(self.highlighted_row(cx)?.edit?.event)
    }

    fn highlighted_duplicate(&self, cx: &App) -> Option<ChipEvent> {
        Some(self.highlighted_row(cx)?.duplicate?.event)
    }

    fn new_event(&self, cx: &App) -> Option<ChipEvent> {
        Some(self.open_contents(cx)?.new?.event)
    }

    /// What Enter reports: the highlighted row's pick, or its edit in a multi-select menu.
    fn entered(&self, cx: &App) -> Option<ChipEvent> {
        let row = self.highlighted_row(cx)?;
        if self.open_contents(cx)?.multi_select {
            Some(row.edit?.event)
        } else {
            row.pick
        }
    }

    /// Reports the pick of row `row` of the unfiltered menu, and closes the menu unless it picks
    /// any number of rows.
    fn choose(&mut self, row: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = self.open_contents(cx) else {
            return;
        };
        let Some(event) = menu.rows.into_iter().nth(row).and_then(|row| row.pick) else {
            return;
        };
        if menu.multi_select {
            cx.emit(event);
        } else {
            self.leave_menu_for(event, window, cx);
        }
    }

    /// Picks the highlighted row of the open multi-select menu if `key_down` is a plain Space and
    /// either the menu itself has the keyboard focus or the filter has it and does not need the
    /// character. Space on a focused button of the menu is left to the button. Returns whether the
    /// key was taken.
    fn space_pressed(
        &mut self,
        key_down: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(MenuState { view, stepped, .. }) = self.menu.as_ref().map(|menu| &menu.state)
        else {
            return false;
        };
        let plain_space =
            key_down.keystroke.key == "space" && !key_down.keystroke.modifiers.modified();
        let filter_spares_space = view.focus_handle(cx).is_focused(window)
            && (view.query(cx).trim().is_empty() || *stepped);
        if !plain_space || !(view.focus.is_focused(window) || filter_spares_space) {
            return false;
        }
        if let Some(row) = view.highlighted {
            self.choose(row, window, cx);
        }
        true
    }

    /// Closes the menu and reports an action that leads away from it.
    pub(super) fn leave_menu_for(
        &mut self,
        event: ChipEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_menu(window, cx);
        cx.emit(event);
    }
}

/// The surface of a menu and its heading, which take the menu's keys.
fn shell(menu: &Menu, view: &MenuView, chips: &WeakEntity<ComposerChips>, cx: &App) -> Div {
    let theme = cx.theme();
    let moving = |direction: CursorDirection| {
        let chips = chips.clone();
        move |cx: &mut App| {
            chips
                .update(cx, |chips, cx| chips.step_highlight(direction, cx))
                .ok();
        }
    };
    let previous = moving(CursorDirection::Previous);
    let next = moving(CursorDirection::Next);
    let leaving = |event: fn(&ComposerChips, &App) -> Option<ChipEvent>| {
        let chips = chips.clone();
        move |window: &mut Window, cx: &mut App| {
            if let Ok(Some(event)) = chips.read_with(cx, event) {
                leave_for(&chips, event, window, cx);
            }
        }
    };
    let enter = leaving(ComposerChips::entered);

    v_flex()
        .key_context(CHIP_MENU_CONTEXT)
        .track_focus(&view.focus)
        .on_action(move |_: &PreviousItem, _, cx| previous(cx))
        .on_action(move |_: &NextItem, _, cx| next(cx))
        .on_action(move |_: &ActivateItem, window, cx| enter(window, cx))
        .when(!menu.multi_select, |frame| {
            let edit = leaving(ComposerChips::highlighted_edit);
            let duplicate = leaving(ComposerChips::highlighted_duplicate);
            let new = leaving(ComposerChips::new_event);
            frame
                .on_action(move |_: &EditItem, window, cx| edit(window, cx))
                .on_action(move |_: &DuplicateItem, window, cx| duplicate(window, cx))
                .on_action(move |_: &NewItem, window, cx| new(window, cx))
        })
        .debug_selector(|| CHIP_MENU_SELECTOR.to_owned())
        .w(MENU_WIDTH)
        .p(MENU_PADDING)
        .gap(px(MENU_ITEM_GAP))
        .bg(theme.popover)
        .text_color(theme.foreground)
        .border_1()
        .border_color(theme.border)
        .rounded(theme.radius_lg)
        .shadow(vec![
            BoxShadow::new(px(0.), SHADOW_OFFSET_Y, hsla(0., 0., 0., SHADOW_ALPHA))
                .blur_radius(SHADOW_BLUR),
        ])
        .child(section_heading(menu.heading.to_owned(), cx))
}

/// Draws an open menu, no taller than `room` when that is known.
pub(super) fn render(
    menu: &Menu,
    view: &MenuView,
    room: Option<Pixels>,
    chips: &WeakEntity<ComposerChips>,
    cx: &App,
) -> impl IntoElement + use<> {
    let expanded_note = menu.expanded_note().cloned();
    let frame = shell(menu, view, chips, cx);
    let frame = match &expanded_note {
        Some(note) => frame.child(div().px(SECTION_PADDING).child(note.clone())),
        None => with_rows(frame, menu, view, room, chips, cx),
    };
    let picking = chips.clone();
    let closing = chips.clone();
    div()
        // Space picks a row of a multi-select menu, unless the filter needs it as a character.
        .when(menu.multi_select, |surface| {
            surface.capture_key_down(move |key_down, window, cx| {
                let taken = picking
                    .update(cx, |chips, cx| chips.space_pressed(key_down, window, cx))
                    .unwrap_or(false);
                if taken {
                    cx.stop_propagation();
                }
            })
        })
        // The filter field and the chat would otherwise take Escape: the first to clear its
        // text, the second to stop the reply. An expanded note takes it to collapse first.
        .capture_action(move |_: &Escape, window, cx| {
            cx.stop_propagation();
            match &expanded_note {
                Some(note) => note.update(cx, |note, cx| note.toggle_expand(window, cx)),
                None => {
                    closing
                        .update(cx, |chips, cx| chips.close_menu(window, cx))
                        .ok();
                }
            }
        })
        .child(frame.when_some(room, |frame, room| frame.max_h(room)))
}

/// `frame` with the filter, the rows it shows, and what follows them. That scrolls with the rows
/// where `room` is too low for both, except under a New row, which stays in reach.
fn with_rows(
    frame: Div,
    menu: &Menu,
    view: &MenuView,
    room: Option<Pixels>,
    chips: &WeakEntity<ComposerChips>,
    cx: &App,
) -> Div {
    let muted = cx.theme().muted_foreground;
    let shown = matching(&menu.rows, &view.query(cx));
    let nothing_matches = shown.is_empty();
    let footer = match &menu.footer {
        Footer::None => Vec::new(),
        Footer::SpeakerMode(mode) => cast::footer(*mode, chips, cx),
        Footer::ActiveEntries(active) => vec![world_books::active_section(active, chips, cx)],
        Footer::Prompt { linked, card, note } => {
            vec![prompt::footer(*linked, card, note.as_ref(), chips, cx)]
        }
    };
    let one_scroll = menu.new.is_none() && room.is_some_and(|room| room < ONE_SCROLL_BELOW);
    let (after_rows, below) = if one_scroll {
        (footer, Vec::new())
    } else {
        (Vec::new(), footer)
    };
    frame
        .children(view.filter.as_ref().map(|filter| {
            Input::new(filter).small().prefix(
                Icon::new(IconName::Search)
                    .size(ICON_SIZE)
                    .text_color(muted),
            )
        }))
        .child(
            v_flex()
                .id("chip-menu-scroll")
                .when(!one_scroll, |list| list.max_h(LIST_MAX_HEIGHT))
                .overflow_y_scroll()
                .track_scroll(&view.scroll)
                .gap(px(MENU_ITEM_GAP))
                .child(
                    v_flex()
                        .id("chip-menu-rows")
                        .role(Role::ListBox)
                        .flex_shrink_0()
                        .gap(px(MENU_ITEM_GAP))
                        .children(
                            shown
                                .into_iter()
                                .map(|index| render_row(index, menu, view.highlighted, chips, cx)),
                        ),
                )
                .children(
                    after_rows
                        .into_iter()
                        .map(|part| div().flex_shrink_0().child(part)),
                ),
        )
        .when(nothing_matches, |frame| {
            frame.child(
                div()
                    .px(ROW_PADDING_X)
                    .py(HEADING_PADDING_Y)
                    .text_sm()
                    .text_color(muted)
                    .child(EMPTY_FILTER_RESULT),
            )
        })
        .when_some(menu.new.as_ref(), |frame, new| {
            let NewRow {
                selector,
                label,
                event,
            } = new;
            frame.child(divider(cx)).child(action_row(
                selector,
                IconName::Plus,
                label,
                event.clone(),
                chips,
                cx,
            ))
        })
        .children(below)
}

fn render_row(
    index: usize,
    menu: &Menu,
    highlighted: Option<usize>,
    chips: &WeakEntity<ComposerChips>,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let boxed = menu.multi_select;
    let row = &menu.rows[index];
    let selector = row.selector.clone();
    let checked = row.check != Check::Unchecked;
    let fixed = row.check == Check::Fixed;
    let check_colour = if fixed {
        theme.muted_foreground
    } else {
        theme.foreground
    };
    // At rest the fill marks the checked row, and it follows the highlight once there is one.
    let filled = highlighted.map_or(checked, |highlighted| highlighted == index);
    let hovering = chips.clone();
    let clicked = chips.clone();
    let text = match &row.second {
        None => row_text(row.label.clone(), None, cx),
        Some(SecondLine::Text(second)) => row_text(row.label.clone(), Some(second.clone()), cx),
        Some(SecondLine::Talkativeness(talkativeness)) => {
            cast::name_and_bar(row.label.clone(), *talkativeness, cx)
        }
    };
    let button = |action: &Option<RowAction>, verb, icon: Icon| {
        let action = action.as_ref()?;
        Some(row_action(
            action.button.clone()?,
            verb,
            icon,
            &row.label,
            action.event.clone(),
            chips.clone(),
            cx,
        ))
    };
    h_flex()
        .id(("chip-menu-row", index))
        .debug_selector(move || selector)
        .role(Role::ListBoxOption)
        .aria_label(row.announced.as_ref().unwrap_or(&row.label).clone())
        .aria_selected(highlighted == Some(index))
        .when(boxed, |row| {
            row.aria_toggled(if checked {
                Toggled::True
            } else {
                Toggled::False
            })
        })
        .flex_shrink_0()
        .h(px(ROW_HEIGHT))
        .px(ROW_PADDING_X)
        .gap(ROW_CONTENT_GAP)
        .items_center()
        .rounded(theme.radius)
        .when(filled, |row| row.bg(theme.accent))
        .map(|drawn| {
            if !row.selectable() {
                return drawn.text_color(theme.muted_foreground);
            }
            drawn
                .on_hover(move |hovered, _, cx| {
                    if *hovered {
                        hovering
                            .update(cx, |chips, cx| chips.highlight(index, cx))
                            .ok();
                    }
                })
                .on_click(move |_, window, cx| {
                    clicked
                        .update(cx, |chips, cx| chips.choose(index, window, cx))
                        .ok();
                })
        })
        .child(
            div()
                .size(ICON_SIZE)
                .flex_shrink_0()
                .when(boxed, |slot| {
                    slot.border_1()
                        .border_color(theme.border)
                        .rounded(CHECKBOX_RADIUS)
                })
                .when(checked, |slot| {
                    slot.debug_selector(|| CHECKED_CHOICE_SELECTOR.to_owned())
                        .child(
                            Icon::new(IconName::Check)
                                .size(ICON_SIZE)
                                .text_color(check_colour),
                        )
                }),
        )
        .children(
            row.picture
                .as_ref()
                .map(|Picture(image)| portrait(&row.label, image.clone(), MENU_PORTRAIT_WIDTH)),
        )
        .child(text.when(fixed, |text| text.text_color(theme.muted_foreground)))
        .children(row.mark.as_ref().map(|mark| render_mark(mark, cx)))
        .children(button(&row.edit, "Edit", Icon::new(ExtraIcon::Pencil)))
        .children(button(
            &row.duplicate,
            "Duplicate",
            Icon::new(IconName::Copy),
        ))
}

fn render_mark(mark: &Mark, cx: &App) -> Div {
    let slot = h_flex().flex_shrink_0();
    match mark {
        Mark::Unmarked => slot,
        Mark::NextLikely(id) => slot.child(cast::next_likely_mark(*id, cx)),
        Mark::Speaking(id) => slot.child(cast::speaking_mark(*id, cx)),
        Mark::EverySession(id) => slot.child(world_books::every_session_mark(*id, cx)),
    }
}

/// A small icon button on a row that leads away from the menu with `event`. `subject` names the
/// row for a screen reader, which hears "<verb> <subject>".
pub(super) fn row_action(
    selector: String,
    verb: &'static str,
    icon: impl Into<Icon>,
    subject: &str,
    event: ChipEvent,
    chips: WeakEntity<ComposerChips>,
    cx: &App,
) -> AnyElement {
    let id = SharedString::from(selector.clone());
    div()
        .id(SharedString::from(format!("{selector}-tooltip")))
        // The menu would take Enter on a focused button as choosing the highlighted row.
        .key_context(CHIP_ROW_ACTION_CONTEXT)
        .debug_selector(move || selector)
        .flex_shrink_0()
        // The button's own tooltip would leave tests nothing to find.
        .tooltip(move |window, cx| {
            Tooltip::element(move |_, _| div().debug_selector(move || verb.to_owned()).child(verb))
                .build(window, cx)
        })
        .child(
            Button::new(id)
                .ghost()
                .size(ACTION_SIZE)
                .p_0()
                .child(
                    icon.into()
                        .size(ICON_SIZE)
                        .text_color(cx.theme().muted_foreground),
                )
                .accessibility_label(format!("{verb} {subject}"))
                .on_click(move |_, window, cx| {
                    // The row under the button would choose it.
                    cx.stop_propagation();
                    leave_for(&chips, event.clone(), window, cx);
                }),
        )
        .into_any_element()
}

/// Closes the menu and reports `event`, for the action buttons and keys of a menu.
pub(super) fn leave_for(
    chips: &WeakEntity<ComposerChips>,
    event: ChipEvent,
    window: &mut Window,
    cx: &mut App,
) {
    chips
        .update(cx, |chips, cx| chips.leave_menu_for(event, window, cx))
        .ok();
}

/// The heading of a menu or of a section of one, named by its text so headless tests can find it.
pub(super) fn section_heading(heading: String, cx: &App) -> Div {
    let selector = heading.clone();
    div()
        .debug_selector(move || selector)
        .px(ROW_PADDING_X)
        .py(HEADING_PADDING_Y)
        .text_size(CONTEXT_STRIP_SIZE)
        .line_height(HEADING_LINE_HEIGHT)
        .font_semibold()
        .text_color(cx.theme().muted_foreground)
        .child(heading)
}

/// A full-width row under a menu's rows, `icon` then `label`, which reports `event`.
pub(super) fn action_row(
    selector: &'static str,
    icon: impl Into<Icon>,
    label: &'static str,
    event: ChipEvent,
    chips: &WeakEntity<ComposerChips>,
    cx: &App,
) -> AnyElement {
    let chips = chips.clone();
    div()
        // As on a row's actions, Enter belongs to the focused button.
        .key_context(CHIP_ROW_ACTION_CONTEXT)
        .debug_selector(|| selector.to_owned())
        .child(
            Button::new(selector)
                .ghost()
                .w_full()
                .h(NEW_ROW_HEIGHT)
                .p(NEW_ROW_PADDING)
                .accessibility_label(label)
                .child(
                    h_flex()
                        .w_full()
                        .gap(NEW_ROW_GAP)
                        .child(
                            icon.into()
                                .size(ICON_SIZE)
                                .text_color(cx.theme().foreground),
                        )
                        .child(
                            div()
                                .text_size(cx.theme().font_size)
                                .line_height(NAME_LINE_HEIGHT)
                                .font_medium()
                                .child(label),
                        ),
                )
                .on_click(move |_, window, cx| {
                    leave_for(&chips, event.clone(), window, cx);
                }),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{Row, matching, next_row};
    use crate::keyboard::CursorDirection::{Next, Previous};

    #[test]
    fn the_arrows_go_round_the_selectable_rows() {
        let selectable = [0, 2, 5];
        for (current, direction, expected) in [
            (None, Next, Some(0)),
            (None, Previous, Some(5)),
            (Some(0), Next, Some(2)),
            (Some(5), Next, Some(0)),
            (Some(0), Previous, Some(5)),
            (Some(5), Previous, Some(2)),
            // A highlighted row the filter or a reload dropped counts as none.
            (Some(1), Next, Some(0)),
        ] {
            assert_eq!(
                next_row(&selectable, current, direction),
                expected,
                "current={current:?}"
            );
        }
        for current in [None, Some(0)] {
            assert_eq!(next_row(&[], current, Next), None);
            assert_eq!(next_row(&[], current, Previous), None);
        }
    }

    #[test]
    fn the_filter_matches_part_of_a_label_in_any_case() {
        let rows = ["None", "Ada Lovelace", "Bob Builder"].map(|label| Row {
            label: label.into(),
            ..Row::default()
        });
        for (query, expected) in [
            ("", vec![0, 1, 2]),
            (" LOVE ", vec![1]),
            ("b", vec![2]),
            ("zzz", vec![]),
        ] {
            assert_eq!(matching(&rows, query), expected, "{query:?}");
        }
    }
}
