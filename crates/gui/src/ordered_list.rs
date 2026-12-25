//! Drag and keyboard reordering for lists whose rows and order belong to a host view.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use gpui::{
    App, Context, CursorStyle, ElementId, Entity, EntityId, EventEmitter, FocusHandle, Render,
    Role, ScrollHandle, SharedString, Window, div, prelude::*,
};
use gpui_component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName;

use crate::dialog_controls::{CONTROL_ICON_SIZE, CONTROL_SIZE};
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
/// announced by when it has the focus, whether it is the host's selected row, and its content.
pub(crate) struct OrderedRow<E> {
    pub(crate) focus: FocusHandle,
    pub(crate) label: SharedString,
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

struct DraggedRow {
    list: EntityId,
    row: ElementId,
}

struct DragPreview;

impl Render for DragPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        grip()
    }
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
                selected,
                content,
            } = row;
            let row_id = ElementId::from(&focus);
            let row = h_flex()
                .id(row_id.clone())
                .debug_selector(|| row_selector(&label))
                .track_focus(&focus)
                .role(Role::ListItem)
                .aria_label(label)
                .aria_selected(selected)
                .map(|row| theme::focus_ring(row, false, cx))
                .focus_visible(|style| theme::focus_ring(style, true, cx));
            let row = row.when(filtering == Filtering::ShowsAll, |row| {
                let handle = grip()
                    .id("drag-handle")
                    .debug_selector(move || handle_selector(index))
                    .role(Role::Image)
                    .aria_label("Reorder row")
                    .cursor(CursorStyle::OpenHand)
                    .on_drag(
                        DraggedRow {
                            list: list_id,
                            row: row_id,
                        },
                        |_, _, _, cx| cx.new(|_| DragPreview),
                    );
                let list = list.clone();
                let ids = ids.clone();
                let len = ids.len();
                let previous = ids.clone();
                let next = ids.clone();
                row.key_context(ORDERED_LIST_ROW_CONTEXT)
                    .aria_keyshortcuts("Alt+ArrowUp Alt+ArrowDown")
                    .child(handle)
                    .on_action({
                        let list = list.clone();
                        move |_: &MoveRowUp, _, cx| {
                            if let Some(to) = adjacent_target(len, index, CursorDirection::Previous)
                            {
                                report_move(&list, &previous, index, to, cx);
                            }
                        }
                    })
                    .on_action({
                        let list = list.clone();
                        move |_: &MoveRowDown, _, cx| {
                            if let Some(to) = adjacent_target(len, index, CursorDirection::Next) {
                                report_move(&list, &next, index, to, cx);
                            }
                        }
                    })
                    .on_drop(move |drag: &DraggedRow, _, cx| {
                        if drag.list == list_id
                            && let Some(from) = ids.iter().position(|id| *id == drag.row)
                            && let Some(to) = drop_target(len, from, index)
                        {
                            report_move(&list, &ids, from, to, cx);
                        }
                    })
            });
            row.child(content)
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
        v_flex()
            .id(("ordered-list", list_id))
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
