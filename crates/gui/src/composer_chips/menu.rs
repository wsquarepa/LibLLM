//! The list every chip menu is built on: a heading, an optional filter, rows that scroll under
//! it with the check on their left, and whatever the menu puts below them. The arrows move a
//! highlight over the rows that can be picked, and Enter picks the highlighted one.
//!
//! A row is addressed by its position among all of the menu's rows, filtered out or not.

use gpui::{
    AnyElement, App, AppContext as _, BoxShadow, Context, Div, Entity, FocusHandle, Focusable as _,
    InteractiveElement as _, ParentElement as _, Pixels, Role, ScrollHandle, SharedString,
    Stateful, StatefulInteractiveElement as _, Styled as _, Subscription, WeakEntity, Window, div,
    hsla, prelude::FluentBuilder as _, px,
};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{
    ActiveTheme as _, Icon, IconName, Sizable as _, StyledExt as _, h_flex, v_flex,
};

use super::{CHECKED_CHOICE_SELECTOR, CHIP_MENU_SELECTOR, ComposerChips};
use crate::keyboard::{ActivateItem, CHIP_MENU_CONTEXT, CursorDirection, NextItem, PreviousItem};
use crate::theme::type_scale::{CONTEXT_STRIP_SIZE, SECONDARY_SIZE};

const MENU_WIDTH: Pixels = px(320.);
const MENU_PADDING: Pixels = px(4.);
const MENU_ITEM_GAP: f32 = 2.;
const ROW_HEIGHT: f32 = 48.;
/// The most rows on show at once. A menu with less room above its chip shows fewer.
const VISIBLE_ROWS: f32 = 6.;
const LIST_MAX_HEIGHT: Pixels = px(VISIBLE_ROWS * ROW_HEIGHT + (VISIBLE_ROWS - 1.) * MENU_ITEM_GAP);
const ROW_PADDING_X: Pixels = px(8.);
const ROW_CONTENT_GAP: Pixels = px(8.);
const HEADING_PADDING_Y: Pixels = px(6.);
const HEADING_LINE_HEIGHT: Pixels = px(15.);
/// The size of the icons in a menu.
pub(super) const ICON_SIZE: Pixels = px(14.);
/// The inset of a section a menu puts below its rows, and the gap inside one.
pub(super) const SECTION_PADDING: Pixels = px(8.);
const DIVIDER_HEIGHT: Pixels = px(1.);
const EMPTY_FILTER_RESULT: &str = "No results found.";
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
    pub(super) label: SharedString,
    pub(super) pickable: bool,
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
    }

    fn highlight_first_match(&mut self, cx: &mut Context<Self>) {
        let Some((shown, pickable)) = self.shown_rows(cx) else {
            return;
        };
        self.reveal(pickable.first().copied(), &shown, cx);
    }

    fn highlight(&mut self, row: usize, cx: &mut Context<Self>) {
        if let Some(menu) = self.menu.as_mut() {
            menu.state.highlighted = Some(row);
            cx.notify();
        }
    }

    fn choose_highlighted(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = self.menu.as_ref() else {
            return;
        };
        if let Some(row) = menu.state.highlighted {
            self.choose(menu.kind, row, window, cx);
        }
    }
}

/// One row of a menu as it is drawn.
pub(super) struct MenuRow {
    pub(super) info: RowInfo,
    pub(super) checked: bool,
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

    let heading_selector = heading.clone();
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
        .child(
            div()
                .debug_selector(move || heading_selector)
                .px(ROW_PADDING_X)
                .py(HEADING_PADDING_Y)
                .text_size(CONTEXT_STRIP_SIZE)
                .line_height(HEADING_LINE_HEIGHT)
                .font_semibold()
                .text_color(theme.muted_foreground)
                .child(heading),
        )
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
        checked,
        selector,
        content,
    } = row;
    // At rest the fill marks the checked row, and it follows the highlight once there is one.
    let filled = highlighted.map_or(checked, |highlighted| highlighted == index);
    let hovering = chips.clone();
    let clicked = chips.clone();
    h_flex()
        .id(("chip-menu-row", index))
        .debug_selector(move || selector)
        .role(Role::ListBoxOption)
        .aria_label(info.label)
        .aria_selected(highlighted == Some(index))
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
        .child(div().size(ICON_SIZE).flex_shrink_0().when(checked, |slot| {
            slot.debug_selector(|| CHECKED_CHOICE_SELECTOR.to_owned())
                .child(
                    Icon::new(IconName::Check)
                        .size(ICON_SIZE)
                        .text_color(theme.foreground),
                )
        }))
        .children(content)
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
        let rows = ["None", "Ada Lovelace", "Bob Builder"].map(|label| RowInfo {
            label: label.into(),
            pickable: true,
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
