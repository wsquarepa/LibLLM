//! Drag and keyboard reordering for lists whose rows and order belong to a host view.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use gpui::{
    App, Context, CursorStyle, ElementId, Entity, EntityId, EventEmitter, FocusHandle, Pixels,
    Render, Role, ScrollHandle, SharedString, Window, div, prelude::*, px, transparent_black,
};
use gpui_component::scroll::{Scrollbar, ScrollbarAxis};
use gpui_component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName;

use crate::dialog_controls::{CONTROL_ICON_SIZE, CONTROL_SIZE, revealed_on_focus};
use crate::keyboard::{
    CursorDirection, MoveRowDown, MoveRowUp, ORDERED_LIST_ROW_CONTEXT, cursor_index,
};
use crate::theme;

/// The original and final indexes in the full list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RowMoved(pub(crate) usize, pub(crate) usize);

/// Whether the host's filter shows every row. Positions index the full list, so a filtered list
/// cannot be reordered: a move between two visible neighbours would silently jump hidden rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Filtering {
    ShowsAll,
    HidesRows,
}

/// One row a host supplies: the focus handle that follows it through moves, the name the row is
/// announced by when it has the focus, the shorter name it is dragged under, whether it is the
/// host's selected row, and its content.
pub(crate) struct OrderedRow<E> {
    pub(crate) focus: FocusHandle,
    pub(crate) label: SharedString,
    pub(crate) name: SharedString,
    pub(crate) selected: bool,
    pub(crate) content: E,
}

/// Names the row announced as `label` so headless tests can find the element that takes its
/// focus and carries its name.
pub fn row_selector(label: &str) -> String {
    format!("ordered-list-row: {label}")
}

/// Names the drag handle of the row at `position` among the rows shown, so headless tests can
/// find it.
pub fn handle_selector(position: usize) -> String {
    format!("ordered-list-handle-{position}")
}

/// Names what follows the pointer while the row called `name` is dragged, so headless tests can
/// find it.
pub fn drag_preview_selector(name: &str) -> String {
    format!("ordered-list-drag-preview: {name}")
}

#[derive(Default)]
pub(crate) struct OrderedList {
    /// In a cell, as drawing the list is what finds that the rows of a move are gone.
    moved: RefCell<Option<Moved>>,
}

/// The announcement of the last move, and the rows it was made over. It speaks of positions among
/// those rows, so it is dropped once the list shows others, be it by a row added or removed or by a
/// filter.
struct Moved {
    announcement: SharedString,
    rows: HashSet<ElementId>,
}

impl EventEmitter<RowMoved> for OrderedList {}

/// The thickness of the line that shows where a dragged row lands.
const DROP_LINE_WIDTH: Pixels = px(2.);
/// The most a drag preview's name takes before it is cut.
const PREVIEW_NAME_WIDTH: Pixels = px(240.);

struct DraggedRow {
    list: EntityId,
    row: ElementId,
    /// The row's position when the drag began, which says whether a target is above or below it.
    from: usize,
}

/// What follows the pointer during a drag: the grip and the name of the row it carries.
struct DragPreview {
    name: SharedString,
}

impl Render for DragPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let selector = drag_preview_selector(&self.name);
        h_flex()
            .debug_selector(move || selector)
            .pr_2()
            .rounded(cx.theme().radius)
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().popover)
            .text_color(cx.theme().popover_foreground)
            .text_sm()
            .child(grip())
            .child(
                div()
                    .max_w(PREVIEW_NAME_WIDTH)
                    .truncate()
                    .child(self.name.clone()),
            )
    }
}

/// What covers `row` of the list `list` to take a drop on it. While a row of that list is over it,
/// it draws a line where the drop takes that row: on its lower edge for a row from above and its
/// upper edge for one from below, as the drop takes this row's position. It lies over the row, so
/// it moves nothing.
fn drop_cover(list: EntityId, row: ElementId, position: usize) -> gpui::Div {
    div()
        .absolute()
        .inset_0()
        .border_color(transparent_black())
        .drag_over::<DraggedRow>(move |line, drag, _, cx| {
            if drag.list != list || drag.row == row {
                return line;
            }
            let line = line.border_color(cx.theme().drag_border);
            if drag.from < position {
                line.border_b(DROP_LINE_WIDTH)
            } else {
                line.border_t(DROP_LINE_WIDTH)
            }
        })
}

impl OrderedList {
    /// Wraps the host's row content in rows that scroll in `scroll`, whose items are the supplied
    /// rows in order. The last move is announced to assistive technology and not drawn, so it
    /// takes no room. Each row needs a distinct
    /// focus handle that follows it through moves; its tab stop is the host's to set, so a list
    /// with a keyboard cursor can make only the cursor's row one. The row element that takes the
    /// focus carries the row's label and selected state, since a list item's name is not built
    /// from its content. Supply all rows in order unless the filter hides some. The host applies
    /// each emitted move by inserting the removed row at its final index.
    ///
    /// The rows are list items, unlike the Library's other lists, whose rows are list box
    /// options: an ordered row holds controls of its own, such as the drag handle and a host's
    /// switch, and a list box option's children are presentational, which hides those controls
    /// from assistive technology.
    pub(crate) fn render<E: IntoElement, R: IntoIterator<Item = OrderedRow<E>>>(
        list: &Entity<Self>,
        rows: R,
        filtering: Filtering,
        scroll: &ScrollHandle,
        cx: &App,
    ) -> impl IntoElement + use<E, R> {
        let rows: Vec<_> = rows.into_iter().collect();
        let ids: Rc<[_]> = rows.iter().map(|row| ElementId::from(&row.focus)).collect();
        let list_id = list.entity_id();
        let announced = list.read(cx).announced(&ids);
        let items = rows.into_iter().enumerate().map(|(index, row)| {
            let OrderedRow {
                focus,
                label,
                name,
                selected,
                content,
            } = row;
            let row_id = ElementId::from(&focus);
            let row = h_flex()
                .id(row_id.clone())
                .debug_selector(|| row_selector(&label))
                .track_focus(&focus)
                .role(Role::ListItem)
                .aria_label(label.clone())
                .aria_selected(selected)
                .map(|row| theme::focus_ring(row, false, cx))
                .focus_visible(|style| theme::focus_ring(style, true, cx));
            let row = match filtering {
                // Hidden rows keep the handle's room, so that filtering moves nothing.
                Filtering::HidesRows => row
                    .child(div().size(CONTROL_SIZE).flex_shrink_0())
                    .child(content),
                Filtering::ShowsAll => {
                    let handle = grip()
                        .id("drag-handle")
                        .debug_selector(move || handle_selector(index))
                        .role(Role::Image)
                        .aria_label("Reorder row")
                        .cursor(CursorStyle::OpenHand)
                        .on_drag(
                            DraggedRow {
                                list: list_id,
                                row: row_id.clone(),
                                from: index,
                            },
                            move |_, _, _, cx| {
                                let name = name.clone();
                                cx.new(|_| DragPreview { name })
                            },
                        );
                    let list = list.clone();
                    let ids = ids.clone();
                    let len = ids.len();
                    let previous = ids.clone();
                    let next = ids.clone();
                    let over = drop_cover(list_id, row_id, index);
                    row.key_context(ORDERED_LIST_ROW_CONTEXT)
                        .aria_keyshortcuts("Alt+ArrowUp Alt+ArrowDown")
                        .child(handle)
                        .on_action({
                            let list = list.clone();
                            move |_: &MoveRowUp, _, cx| {
                                if let Some(to) =
                                    adjacent_target(len, index, CursorDirection::Previous)
                                {
                                    report_move(&list, &previous, index, to, cx);
                                }
                            }
                        })
                        .on_action({
                            let list = list.clone();
                            move |_: &MoveRowDown, _, cx| {
                                if let Some(to) = adjacent_target(len, index, CursorDirection::Next)
                                {
                                    report_move(&list, &next, index, to, cx);
                                }
                            }
                        })
                        .child(content)
                        // Last, so that the line it draws lies over the row's content.
                        .child(over.on_drop(move |drag: &DraggedRow, _, cx| {
                            if drag.list == list_id
                                && let Some(from) = ids.iter().position(|id| *id == drag.row)
                                && let Some(to) = drop_target(len, from, index)
                            {
                                report_move(&list, &ids, from, to, cx);
                            }
                        }))
                }
            };
            revealed_on_focus(row)
        });
        let status = div()
            .id("status")
            .role(Role::Status)
            .aria_label(announced.clone())
            .absolute()
            .top_0()
            .left_0()
            .size_0()
            .debug_selector(move || announced.to_string());
        // What a scrollbar would do besides, which this list has none of: scroll to the row that a key
        // moves the focus to.
        let area = Scrollbar::bind_scroll_parent(
            v_flex(),
            Rc::new(scroll.clone()),
            ScrollbarAxis::Vertical,
        );
        area.id(("ordered-list", list_id))
            .flex_1()
            .min_h_0()
            .child(
                v_flex()
                    .id("rows")
                    .role(Role::List)
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(scroll)
                    .children(items),
            )
            .child(status)
    }
}

impl OrderedList {
    /// What to announce while the list shows the rows `ids`: the last move, or nothing once they
    /// are not the rows it was made over, which also forgets it.
    fn announced(&self, ids: &[ElementId]) -> SharedString {
        let mut moved = self.moved.borrow_mut();
        let same_rows = moved.as_ref().is_some_and(|moved| {
            ids.len() == moved.rows.len() && ids.iter().all(|id| moved.rows.contains(id))
        });
        if !same_rows {
            *moved = None;
        }
        moved
            .as_ref()
            .map(|moved| moved.announcement.clone())
            .unwrap_or_default()
    }

    /// Withdraws the move announcement, for a move the host could not keep.
    pub(crate) fn clear_status(&mut self, cx: &mut Context<Self>) {
        self.moved.take();
        cx.notify();
    }
}

fn grip() -> gpui::Div {
    h_flex()
        .size(CONTROL_SIZE)
        .flex_shrink_0()
        .justify_center()
        .child(Icon::new(IconName::GripVertical).with_size(CONTROL_ICON_SIZE))
}

fn adjacent_target(len: usize, from: usize, direction: CursorDirection) -> Option<usize> {
    if from >= len {
        return None;
    }
    drop_target(len, from, cursor_index(Some(from), len, direction)?)
}

fn drop_target(len: usize, from: usize, to: usize) -> Option<usize> {
    (from < len && to < len && from != to).then_some(to)
}

fn announcement(len: usize, to: usize) -> String {
    format!("Moved to position {} of {len}", to + 1)
}

fn report_move(
    list: &Entity<OrderedList>,
    ids: &[ElementId],
    from: usize,
    to: usize,
    cx: &mut App,
) {
    list.update(cx, |list, cx| {
        list.moved.replace(Some(Moved {
            announcement: announcement(ids.len(), to).into(),
            rows: ids.iter().cloned().collect(),
        }));
        cx.emit(RowMoved(from, to));
        cx.notify();
    });
}

#[cfg(test)]
mod tests {
    use gpui::{
        Modifiers, MouseButton, Subscription, TestAppContext, VisualTestContext, point, px,
    };

    use super::*;
    use crate::keyboard::{CursorDirection::*, bind_keys};

    #[test]
    fn a_move_requires_two_distinct_valid_positions() {
        assert_eq!(adjacent_target(3, 1, Previous), Some(0));
        assert_eq!(adjacent_target(3, 1, Next), Some(2));
        assert_eq!(adjacent_target(3, 0, Previous), None);
        assert_eq!(adjacent_target(3, 2, Next), None);
        assert_eq!(adjacent_target(1, 0, Previous), None);
        assert_eq!(adjacent_target(1, 0, Next), None);
        assert_eq!(adjacent_target(0, 0, Next), None);
        assert_eq!(drop_target(3, 0, 2), Some(2));
        assert_eq!(drop_target(3, 1, 1), None);
        assert_eq!(drop_target(3, 1, 3), None);
        assert_eq!(drop_target(3, 3, 1), None);
        assert_eq!(announcement(3, 1), "Moved to position 2 of 3");
    }

    /// What follows the list in the host's page.
    const AFTER: &str = "after-the-list";

    struct Host {
        list: Entity<OrderedList>,
        rows: Vec<(FocusHandle, &'static str)>,
        scroll: ScrollHandle,
        filtering: Filtering,
        moves: Vec<RowMoved>,
        _moves: Subscription,
    }

    impl Host {
        fn new(filtering: Filtering, window: &mut Window, cx: &mut Context<Self>) -> Self {
            let list = cx.new(|_| OrderedList::default());
            let rows: Vec<_> = ["First", "Second", "Third"]
                .into_iter()
                .map(|name| (cx.focus_handle().tab_stop(true), name))
                .collect();
            window.focus(&rows[0].0, cx);
            let subscription = cx.subscribe(&list, |host, _, &RowMoved(from, to), cx| {
                let row = host.rows.remove(from);
                host.rows.insert(to, row);
                host.moves.push(RowMoved(from, to));
                cx.notify();
            });
            Self {
                list,
                rows,
                scroll: ScrollHandle::new(),
                filtering,
                moves: Vec::new(),
                _moves: subscription,
            }
        }
    }

    impl Render for Host {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let rows = self
                .rows
                .iter()
                .filter(|(_, name)| self.filtering == Filtering::ShowsAll || *name != "Second")
                .map(|(focus, name)| OrderedRow {
                    focus: focus.clone(),
                    label: format!("{name} row").into(),
                    name: (*name).into(),
                    selected: false,
                    content: div().debug_selector(|| name.to_string()).child(*name),
                });
            div()
                .child(OrderedList::render(
                    &self.list,
                    rows,
                    self.filtering,
                    &self.scroll,
                    cx,
                ))
                .child(div().debug_selector(|| AFTER.to_owned()).child("After"))
        }
    }

    fn init(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            bind_keys(cx);
        });
    }

    #[gpui::test]
    fn alt_arrows_move_the_focused_row_and_announce_its_position(cx: &mut TestAppContext) {
        init(cx);
        let (host, visual) =
            cx.add_window_view(|window, cx| Host::new(Filtering::ShowsAll, window, cx));
        visual.simulate_keystrokes("alt-up");
        assert!(host.read_with(visual, |host, _| host.moves.is_empty()));

        visual.simulate_keystrokes("alt-down");

        assert_eq!(
            host.read_with(visual, |host, _| host.moves.clone()),
            [RowMoved(0, 1)]
        );
        assert!(visual.debug_bounds("Moved to position 2 of 3").is_some());

        visual.simulate_keystrokes("alt-up");

        assert_eq!(
            host.read_with(visual, |host, _| host.moves.clone()),
            [RowMoved(0, 1), RowMoved(1, 0)]
        );
    }

    #[gpui::test]
    fn the_announcement_takes_no_room_and_goes_when_a_row_is_added_or_removed(
        cx: &mut TestAppContext,
    ) {
        init(cx);
        let (host, visual) =
            cx.add_window_view(|window, cx| Host::new(Filtering::ShowsAll, window, cx));
        let third = leak(row_selector("Third row"));
        let under_the_rows = |visual: &mut VisualTestContext| {
            let rows_end = visual.debug_bounds(third).expect("the row").bottom();
            visual.debug_bounds(AFTER).expect("what follows").top() - rows_end
        };
        assert_eq!(under_the_rows(visual), px(0.));

        visual.simulate_keystrokes("alt-down");
        assert!(visual.debug_bounds("Moved to position 2 of 3").is_some());
        assert_eq!(under_the_rows(visual), px(0.));

        let removed = host.update(visual, |host, cx| {
            cx.notify();
            host.rows.remove(0)
        });
        visual.run_until_parked();
        assert!(visual.debug_bounds("Moved to position 2 of 3").is_none());

        host.update(visual, |host, cx| {
            host.rows.insert(0, removed);
            host.rows.push((cx.focus_handle().tab_stop(true), "Fourth"));
            cx.notify();
        });
        visual.run_until_parked();
        assert!(visual.debug_bounds("Moved to position 2 of 3").is_none());
    }

    #[gpui::test]
    fn an_announcement_a_filter_withdrew_stays_withdrawn(cx: &mut TestAppContext) {
        init(cx);
        let (host, visual) =
            cx.add_window_view(|window, cx| Host::new(Filtering::ShowsAll, window, cx));
        visual.simulate_keystrokes("alt-down");
        assert!(visual.debug_bounds("Moved to position 2 of 3").is_some());

        for filtering in [Filtering::HidesRows, Filtering::ShowsAll] {
            host.update(visual, |host, cx| {
                host.filtering = filtering;
                cx.notify();
            });
            visual.run_until_parked();
            assert!(visual.debug_bounds("Moved to position 2 of 3").is_none());
        }
    }

    #[gpui::test]
    fn the_element_that_takes_a_rows_focus_carries_its_label(cx: &mut TestAppContext) {
        init(cx);
        let (host, visual) =
            cx.add_window_view(|window, cx| Host::new(Filtering::ShowsAll, window, cx));
        let labelled = visual
            .debug_bounds(leak(row_selector("Third row")))
            .expect("the labelled row is rendered");
        let content = visual
            .debug_bounds("Third")
            .expect("the content is rendered");
        assert!(
            labelled.contains(&content.origin),
            "the label wraps the row"
        );

        visual.simulate_click(labelled.center(), Modifiers::none());

        let third = host.read_with(visual, |host, _| host.rows[2].0.clone());
        assert!(visual.update(|window, _| third.is_focused(window)));
    }

    #[gpui::test]
    fn a_row_keeps_its_content_in_place_while_a_filter_hides_the_handles(cx: &mut TestAppContext) {
        init(cx);
        let (host, visual) =
            cx.add_window_view(|window, cx| Host::new(Filtering::ShowsAll, window, cx));
        let third = visual.debug_bounds("Third").expect("the content").left();

        host.update(visual, |host, cx| {
            host.filtering = Filtering::HidesRows;
            cx.notify();
        });
        visual.run_until_parked();

        assert_eq!(
            visual.debug_bounds("Third").expect("the content").left(),
            third
        );
        assert!(visual.debug_bounds("ordered-list-handle-0").is_none());
    }

    /// The rows of [`Host`] where the drop's line is drawn, with whether it is on their lower edge.
    fn drop_lines(visual: &mut VisualTestContext) -> Vec<(&'static str, bool)> {
        let rows = ["First", "Second", "Third"].map(|name| {
            let selector = leak(row_selector(&format!("{name} row")));
            (name, visual.debug_bounds(selector).expect("the row"))
        });
        visual.update(|window, cx| {
            window.draw(cx).clear(cx);
            let colour = gpui::Background::from(cx.theme().drag_border);
            let scale = window.scale_factor();
            window
                .painted_quads()
                .into_iter()
                // A square border of one edge is painted as its colour, masked to that edge.
                .filter(|quad| quad.background == colour)
                .filter_map(|quad| {
                    let line = quad.content_mask.bounds;
                    let (name, _) = rows
                        .iter()
                        // The line lies inside the row's focus ring.
                        .find(|(_, row)| row.scale(scale).contains(&line.center()))?;
                    assert_eq!(line.size.height, DROP_LINE_WIDTH.scale(scale), "{name}");
                    Some((*name, line.bottom() == quad.bounds.bottom()))
                })
                .collect()
        })
    }

    #[gpui::test]
    fn a_drag_shows_the_row_it_carries_and_a_line_where_the_drop_takes_it(cx: &mut TestAppContext) {
        init(cx);
        let (_host, visual) =
            cx.add_window_view(|window, cx| Host::new(Filtering::ShowsAll, window, cx));
        let button = MouseButton::Left;
        let none = Modifiers::none();
        let first = visual.debug_bounds("First").expect("the content");

        for (handle, over, line) in [
            ("ordered-list-handle-0", "Third", Some(("Third", true))),
            ("ordered-list-handle-2", "First", Some(("First", false))),
            ("ordered-list-handle-1", "Second", None),
        ] {
            let start = visual.debug_bounds(handle).expect("the handle").center();
            let end = visual.debug_bounds(over).expect("the target").center();
            visual.simulate_mouse_move(start, None, none);
            visual.simulate_mouse_down(start, button, none);
            visual.simulate_mouse_move(start + point(px(4.), px(0.)), button, none);
            visual.simulate_mouse_move(end, button, none);
            visual.run_until_parked();

            assert_eq!(drop_lines(visual), Vec::from_iter(line), "{handle} {over}");
            assert_eq!(visual.debug_bounds("First"), Some(first), "nothing moves");
            let name = match handle {
                "ordered-list-handle-0" => "First",
                "ordered-list-handle-1" => "Second",
                _ => "Third",
            };
            assert!(
                visual
                    .debug_bounds(leak(drag_preview_selector(name)))
                    .is_some(),
                "the preview names {name}"
            );

            // Released on the handle it left, which moves nothing.
            visual.simulate_mouse_move(start, button, none);
            visual.simulate_mouse_up(start, button, none);
            visual.run_until_parked();
            assert_eq!(drop_lines(visual), Vec::new(), "the drag is over");
        }
    }

    fn leak(text: String) -> &'static str {
        Box::leak(text.into_boxed_str())
    }

    #[gpui::test]
    fn filtering_disables_keyboard_reordering_and_hides_handles(cx: &mut TestAppContext) {
        init(cx);
        let (host, visual) =
            cx.add_window_view(|window, cx| Host::new(Filtering::HidesRows, window, cx));

        visual.simulate_keystrokes("alt-down alt-up");

        assert!(host.read_with(visual, |host, _| host.moves.is_empty()));
        assert!(visual.debug_bounds("ordered-list-handle-0").is_none());
    }

    #[gpui::test]
    fn dropping_the_drag_handle_on_another_row_moves_the_row(cx: &mut TestAppContext) {
        init(cx);
        let (host, visual) =
            cx.add_window_view(|window, cx| Host::new(Filtering::ShowsAll, window, cx));
        let start = visual
            .debug_bounds("ordered-list-handle-0")
            .unwrap()
            .center();
        let end = visual.debug_bounds("Third").unwrap().center();
        let button = MouseButton::Left;
        let modifiers = Modifiers::none();

        visual.simulate_mouse_move(start, None, modifiers);
        visual.simulate_mouse_down(start, button, modifiers);
        visual.simulate_mouse_move(start + point(px(4.), px(0.)), button, modifiers);
        visual.simulate_mouse_move(end, button, modifiers);
        visual.simulate_mouse_up(end, button, modifiers);
        visual.run_until_parked();

        assert_eq!(
            host.read_with(visual, |host, _| host.moves.clone()),
            [RowMoved(0, 2)]
        );
        assert!(visual.debug_bounds("Moved to position 3 of 3").is_some());
    }
}
