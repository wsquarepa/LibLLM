//! The list every chip menu is built on: a heading, an optional filter, rows that scroll under
//! it with the check on their left, and whatever the menu puts below them. The arrows move a
//! highlight over the rows that can be picked, and Enter picks the highlighted one.
//!
//! A multi-select menu (see [`super::ChipKind::multi_select`]) keeps its rows as checkboxes and
//! stays open when one is picked. There Enter opens the highlighted row instead, and Space picks
//! it. Space is also a character of the filter, so while the filter has the focus it picks only
//! when the filter is empty or once an arrow has moved the highlight since the filter last
//! changed. A click on a row leaves the focus on the menu itself, which cannot type, so there
//! Space always picks. A button of the menu that has the focus keeps Space.
//!
//! A row is addressed by its position among all of the menu's rows, filtered out or not.

use gpui::{
    AnyElement, App, AppContext as _, BoxShadow, Context, Div, Entity, FocusHandle, Focusable as _,
    InteractiveElement as _, IntoElement as _, ParentElement as _, Pixels, Role, ScrollHandle,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Subscription, Toggled,
    WeakEntity, Window, div, hsla, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::tooltip::Tooltip;
use gpui_component::{
    ActiveTheme as _, Icon, IconName, Sizable as _, StyledExt as _, h_flex, v_flex,
};

use super::{
    CHECKED_CHOICE_SELECTOR, CHIP_MENU_SELECTOR, ChipEvent, ComposerChips, NAME_LINE_HEIGHT,
};
use crate::keyboard::{
    ActivateItem, CHIP_MENU_CONTEXT, CHIP_ROW_ACTION_CONTEXT, CursorDirection, NextItem,
    PreviousItem,
};
use crate::theme::type_scale::{CONTEXT_STRIP_SIZE, SECONDARY_SIZE};

const MENU_WIDTH: Pixels = px(320.);
const MENU_PADDING: Pixels = px(4.);
const MENU_ITEM_GAP: f32 = 2.;
const ROW_HEIGHT: f32 = 48.;
/// The most rows on show at once. A menu with less room above its chip shows fewer.
const VISIBLE_ROWS: f32 = 6.;
const LIST_MAX_HEIGHT: Pixels = px(VISIBLE_ROWS * ROW_HEIGHT + (VISIBLE_ROWS - 1.) * MENU_ITEM_GAP);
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
    focus: FocusHandle,
    filter: Option<Entity<InputState>>,
    /// What takes the keyboard instead while the menu is open, when something other than the
    /// filter should.
    focus_override: Option<FocusHandle>,
    /// The row the keyboard or the pointer is on. `None` right after opening, so that Enter
    /// pressed then changes nothing.
    pub(super) highlighted: Option<usize>,
    /// Whether an arrow, rather than the filter or the pointer, put the highlight where it is.
    stepped: bool,
    scroll: ScrollHandle,
    _filtering: Option<Subscription>,
}

impl MenuState {
    /// A menu with a filter field when `filter_placeholder` is given.
    pub(super) fn new(
        filter_placeholder: Option<&'static str>,
        window: &mut Window,
        cx: &mut Context<ComposerChips>,
    ) -> Self {
        let filter = filter_placeholder
            .map(|placeholder| cx.new(|cx| InputState::new(window, cx).placeholder(placeholder)));
        let filtering = filter.as_ref().map(|filter| {
            cx.subscribe_in(filter, window, |chips, _, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    chips.highlight_first_match(cx);
                }
            })
        });
        Self {
            focus: cx.focus_handle(),
            filter,
            focus_override: None,
            highlighted: None,
            stepped: false,
            scroll: ScrollHandle::new(),
            _filtering: filtering,
        }
    }

    /// What takes the keyboard while the menu is open: what it was asked to, else its filter, else
    /// the menu itself.
    pub(super) fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.focus_override.clone().unwrap_or_else(|| {
            self.filter
                .as_ref()
                .map_or_else(|| self.focus.clone(), |filter| filter.focus_handle(cx))
        })
    }

    /// Has the keyboard go to `handle` once the menu opens.
    pub(super) fn focus_on(&mut self, handle: FocusHandle) {
        self.focus_override = Some(handle);
    }

    fn query(&self, cx: &App) -> String {
        self.filter
            .as_ref()
            .map_or_else(String::new, |filter| filter.read(cx).value().to_string())
    }
}

/// What the menu needs to know about a row to filter it and move over it.
#[derive(Clone)]
pub(super) struct RowInfo {
    /// What the filter matches.
    pub(super) label: SharedString,
    /// What a screen reader announces instead of the label, when that says more.
    pub(super) announced: Option<SharedString>,
    pub(super) pickable: bool,
}

impl RowInfo {
    pub(super) fn new(label: SharedString, pickable: bool) -> Self {
        Self {
            label,
            announced: None,
            pickable,
        }
    }
}

/// The rows whose label contains `query`, ignoring case.
fn matching(rows: &[RowInfo], query: &str) -> Vec<usize> {
    let query = query.trim().to_lowercase();
    rows.iter()
        .enumerate()
        .filter(|(_, row)| row.label.to_lowercase().contains(&query))
        .map(|(index, _)| index)
        .collect()
}

/// The row an arrow moves to from `current`, going round at either end. `pickable` lists the
/// rows on show that can be picked, in order.
fn next_row(
    pickable: &[usize],
    current: Option<usize>,
    direction: CursorDirection,
) -> Option<usize> {
    let count = pickable.len();
    let at = current.and_then(|current| pickable.iter().position(|&row| row == current));
    let to = match (at, direction) {
        (Some(at), CursorDirection::Next) => (at + 1).checked_rem(count)?,
        (Some(at), CursorDirection::Previous) => (at + count - 1).checked_rem(count)?,
        (None, CursorDirection::Next) => 0,
        (None, CursorDirection::Previous) => count.checked_sub(1)?,
    };
    pickable.get(to).copied()
}

impl ComposerChips {
    /// Moves the highlight to `row` of those `shown` and scrolls it into view.
    fn reveal(&mut self, row: Option<usize>, shown: &[usize], cx: &mut Context<Self>) {
        let Some(menu) = self.menu.as_mut() else {
            return;
        };
        menu.state.highlighted = row;
        if let Some(position) = shown.iter().position(|&shown| Some(shown) == row) {
            menu.state.scroll.scroll_to_item(position);
        }
        cx.notify();
    }

    /// The open menu's rows, those the filter shows, and those of them that can be picked.
    fn shown_rows(&self, cx: &App) -> Option<(Vec<usize>, Vec<usize>)> {
        let menu = self.menu.as_ref()?;
        let rows = self.row_infos(menu.kind);
        let shown = matching(&rows, &menu.state.query(cx));
        let pickable = shown
            .iter()
            .copied()
            .filter(|&row| rows[row].pickable)
            .collect();
        Some((shown, pickable))
    }

    fn step_highlight(&mut self, direction: CursorDirection, cx: &mut Context<Self>) {
        let Some((shown, pickable)) = self.shown_rows(cx) else {
            return;
        };
        let current = self.menu.as_ref().and_then(|menu| menu.state.highlighted);
        self.reveal(next_row(&pickable, current, direction), &shown, cx);
        if let Some(menu) = self.menu.as_mut() {
            menu.state.stepped = true;
        }
    }

    fn highlight_first_match(&mut self, cx: &mut Context<Self>) {
        let Some((shown, pickable)) = self.shown_rows(cx) else {
            return;
        };
        self.reveal(pickable.first().copied(), &shown, cx);
        if let Some(menu) = self.menu.as_mut() {
            menu.state.stepped = false;
        }
    }

    /// Moves the highlight to the row the pointer is on, which an arrow then no longer put there.
    fn highlight(&mut self, row: usize, cx: &mut Context<Self>) {
        if let Some(menu) = self.menu.as_mut() {
            menu.state.highlighted = Some(row);
            menu.state.stepped = false;
            cx.notify();
        }
    }

    fn choose_highlighted(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = self.menu.as_ref() else {
            return;
        };
        let Some(row) = menu.state.highlighted else {
            return;
        };
        if menu.kind.multi_select() {
            self.open_row(row, window, cx);
        } else {
            self.choose(menu.kind, row, window, cx);
        }
    }

    /// Picks the highlighted row of a multi-select menu if `key_down` is a plain Space and either
    /// the menu itself has the keyboard focus or the filter has it and does not need the
    /// character. Space on a focused button of the menu is left to the button. Returns whether the
    /// key was taken.
    pub(super) fn space_pressed(
        &mut self,
        key_down: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(menu) = self.menu.as_ref() else {
            return false;
        };
        let plain_space =
            key_down.keystroke.key == "space" && !key_down.keystroke.modifiers.modified();
        let frame_focused = menu.state.focus.is_focused(window);
        let filter_spares_space = menu.state.focus_handle(cx).is_focused(window)
            && (menu.state.query(cx).trim().is_empty() || menu.state.stepped);
        if !menu.kind.multi_select() || !plain_space || !(frame_focused || filter_spares_space) {
            return false;
        }
        if let Some(row) = menu.state.highlighted {
            self.choose(menu.kind, row, window, cx);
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

/// Whether a menu row is checked, and whether the menu can take its check off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Check {
    Unchecked,
    Checked,
    /// Checked by something the menu cannot change, so its check is drawn muted.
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

/// One row of a menu as it is drawn.
pub(super) struct MenuRow {
    pub(super) info: RowInfo,
    pub(super) check: Check,
    /// Whether the check sits in a box, as the rows of a multi-select menu do.
    pub(super) boxed: bool,
    /// Names the row so headless tests can find it.
    pub(super) selector: String,
    /// What follows the check.
    pub(super) content: Vec<AnyElement>,
}

/// The parts of an open menu that outlive one render of it.
#[derive(Clone)]
pub(super) struct MenuView {
    focus: FocusHandle,
    filter: Option<Entity<InputState>>,
    highlighted: Option<usize>,
    scroll: ScrollHandle,
}

impl MenuView {
    pub(super) fn of(state: &MenuState) -> Self {
        Self {
            focus: state.focus.clone(),
            filter: state.filter.clone(),
            highlighted: state.highlighted,
            scroll: state.scroll.clone(),
        }
    }
}

/// The surface of a menu and its heading, which take the arrows and Enter.
pub(super) fn shell(
    heading: String,
    view: &MenuView,
    chips: &WeakEntity<ComposerChips>,
    cx: &App,
) -> Div {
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
    let choosing = chips.clone();

    v_flex()
        .key_context(CHIP_MENU_CONTEXT)
        .track_focus(&view.focus)
        .on_action(move |_: &PreviousItem, _, cx| previous(cx))
        .on_action(move |_: &NextItem, _, cx| next(cx))
        .on_action(move |_: &ActivateItem, window, cx| {
            choosing
                .update(cx, |chips, cx| chips.choose_highlighted(window, cx))
                .ok();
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
        .child(section_heading(heading, cx))
}

/// Draws an open menu. `below` follows the rows and does not scroll with them.
pub(super) fn render(
    heading: String,
    view: MenuView,
    rows: Vec<MenuRow>,
    below: Vec<AnyElement>,
    chips: WeakEntity<ComposerChips>,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    let query = view
        .filter
        .as_ref()
        .map_or_else(String::new, |filter| filter.read(cx).value().to_string());
    let infos: Vec<RowInfo> = rows.iter().map(|row| row.info.clone()).collect();
    let shown = matching(&infos, &query);
    let nothing_matches = shown.is_empty();
    let mut rows: Vec<Option<MenuRow>> = rows.into_iter().map(Some).collect();
    let rows: Vec<_> = shown
        .into_iter()
        .filter_map(|index| Some((index, rows[index].take()?)))
        .map(|(index, row)| render_row(index, row, view.highlighted, &chips, cx))
        .collect();

    shell(heading, &view, &chips, cx)
        .when_some(view.filter, |frame, filter| {
            frame.child(
                Input::new(&filter).small().prefix(
                    Icon::new(IconName::Search)
                        .size(ICON_SIZE)
                        .text_color(theme.muted_foreground),
                ),
            )
        })
        .child(
            v_flex()
                .id("chip-menu-rows")
                .role(Role::ListBox)
                .max_h(LIST_MAX_HEIGHT)
                .overflow_y_scroll()
                .track_scroll(&view.scroll)
                .gap(px(MENU_ITEM_GAP))
                .children(rows),
        )
        .when(nothing_matches, |frame| {
            frame.child(
                div()
                    .px(ROW_PADDING_X)
                    .py(HEADING_PADDING_Y)
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(EMPTY_FILTER_RESULT),
            )
        })
        .children(below)
}

fn render_row(
    index: usize,
    row: MenuRow,
    highlighted: Option<usize>,
    chips: &WeakEntity<ComposerChips>,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let MenuRow {
        info,
        check,
        boxed,
        selector,
        content,
    } = row;
    let checked = check != Check::Unchecked;
    let check_colour = if check == Check::Fixed {
        theme.muted_foreground
    } else {
        theme.foreground
    };
    // At rest the fill marks the checked row, and it follows the highlight once there is one.
    let filled = highlighted.map_or(checked, |highlighted| highlighted == index);
    let hovering = chips.clone();
    let clicked = chips.clone();
    h_flex()
        .id(("chip-menu-row", index))
        .debug_selector(move || selector)
        .role(Role::ListBoxOption)
        .aria_label(info.announced.unwrap_or(info.label))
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
        .when(!info.pickable, |row| row.text_color(theme.muted_foreground))
        .when(info.pickable, |row| {
            row.on_hover(move |hovered, _, cx| {
                if *hovered {
                    hovering
                        .update(cx, |chips, cx| chips.highlight(index, cx))
                        .ok();
                }
            })
            .on_click(move |_, window, cx| {
                clicked
                    .update(cx, |chips, cx| {
                        if let Some(kind) = chips.open_menu_kind() {
                            chips.choose(kind, index, window, cx);
                        }
                    })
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
        .children(content)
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

/// The divider and the "New …" row under a menu's rows, which reports `event`.
pub(super) fn new_row(
    selector: &'static str,
    label: &'static str,
    event: ChipEvent,
    chips: &WeakEntity<ComposerChips>,
    cx: &App,
) -> Vec<AnyElement> {
    let chips = chips.clone();
    let row = div()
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
                            Icon::new(IconName::Plus)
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
        );
    vec![divider(cx).into_any_element(), row.into_any_element()]
}

#[cfg(test)]
mod tests {
    use super::{RowInfo, matching, next_row};
    use crate::keyboard::CursorDirection::{Next, Previous};

    #[test]
    fn the_arrows_go_round_the_rows_that_can_be_picked() {
        let pickable = [0, 2, 5];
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
                next_row(&pickable, current, direction),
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
        let rows =
            ["None", "Ada Lovelace", "Bob Builder"].map(|label| RowInfo::new(label.into(), true));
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
