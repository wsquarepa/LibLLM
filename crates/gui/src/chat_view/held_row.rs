//! Keeps the message the user is on where it is when the message list changes size, which wraps
//! every message above it anew.

use std::cell::Cell;
use std::panic::Location;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, Context, Element, ElementId, GlobalElementId, InspectorElementId,
    IntoElement, LayoutId, Pixels, Window, px,
};

use super::ChatView;

/// The child of the message list that stays in place, as the last frame drew it.
pub(super) struct HeldRow {
    pub(super) child: usize,
    row: Bounds<Pixels>,
    list: Bounds<Pixels>,
    /// How far under the top edge of the list the row starts.
    top: Pixels,
    /// Where this frame lays the row out.
    layout: Rc<Cell<Option<LayoutId>>>,
}

impl HeldRow {
    /// `row`, the element of the held child, such that [`Self::offset_in`] finds it.
    pub(super) fn track(&self, row: AnyElement) -> AnyElement {
        TrackedRow {
            row,
            layout: self.layout.clone(),
        }
        .into_any_element()
    }

    /// The scroll offset that keeps the row in place in a list laid out as `list`, or `None` when
    /// neither has changed size. Called ahead of the list's own prepaint, so that no frame shows
    /// the row anywhere else.
    pub(super) fn offset_in(&self, list: Bounds<Pixels>, window: &mut Window) -> Option<Pixels> {
        let row = window.layout_bounds(self.layout.get()?);
        if list.size == self.list.size && row.size.width == self.row.size.width {
            return None;
        }
        let top = if self.top < px(0.) {
            // The same part of its text stays at the edge.
            self.top * (row.size.height / self.row.size.height)
        } else {
            self.top
                .min((list.size.height - row.size.height).max(px(0.)))
        };
        Some(list.top() + top - row.top())
    }
}

impl ChatView {
    /// What stays in place should the list change size: the message that has the focus or is being
    /// edited, if it is in view, and otherwise the one at the top edge. `None` for a list that
    /// goes on following its end, as it always does while a reply streams, and in the frame that
    /// adds or removes rows, since the positions of the last one are those of other rows.
    pub(super) fn held_row(&self, window: &Window, cx: &App) -> Option<HeldRow> {
        let (list, offset) = (self.list_bounds?, self.scroll.offset().y);
        let top_of = |child| Some(self.scroll.bounds_for_item(child)?.top() + offset - list.top());
        let in_view = |row: &usize| {
            let child = self.list_child_index(*row);
            self.scroll.bounds_for_item(child).is_some_and(|row| {
                row.bottom() + offset >= list.top() && row.top() + offset <= list.bottom()
            })
        };
        let rows = &self.open.rows;
        // The strip under the rows is the last child.
        let end = self.list_child_index(rows.len());
        let drawn = |child| self.scroll.bounds_for_item(child).is_some();
        if (self.is_following() && self.is_generating()) || !drawn(end) || drawn(end + 1) {
            return None;
        }
        let focused = rows
            .iter()
            .position(|row| row.focus.contains_focused(window, cx));
        let edited = self.edited_node().and_then(|node_id| self.row_of(node_id));
        let on = [focused, edited].into_iter().flatten().find(in_view);
        let child = match on {
            // The end of the last message is the end of the list.
            Some(row) if !self.is_following() || row + 1 < rows.len() => self.list_child_index(row),
            _ if self.is_following() => return None,
            _ => Some(self.scroll.top_item()).filter(|child| top_of(*child) <= Some(px(0.)))?,
        };
        Some(HeldRow {
            child,
            row: self.scroll.bounds_for_item(child)?,
            list,
            top: top_of(child)?,
            layout: Rc::default(),
        })
    }

    /// Scrolls the list, about to be placed in `bounds`, to where `held` stays in place or to its
    /// end while it follows that.
    pub(super) fn keep_place(
        &mut self,
        held: Option<&HeldRow>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let placed = self.list_bounds.replace(bounds);
        if placed.is_none_or(|placed| placed.size.height != bounds.size.height) {
            // What floats over the list is placed by the height that was last recorded.
            cx.defer_in(window, |_, _, cx| cx.notify());
        }
        if let Some(offset) = held.and_then(|held| held.offset_in(bounds, window)) {
            let mut scrolled = self.scroll.offset();
            scrolled.y = offset;
            self.scroll.set_offset(scrolled);
            // The end may have left the view or come back to it, which shows once the list is
            // placed.
            cx.defer_in(window, |view, _, _| view.sync_follow());
        } else if self.is_following() {
            self.scroll.scroll_to_bottom();
        }
    }
}

/// A row that records where it is laid out.
struct TrackedRow {
    row: AnyElement,
    layout: Rc<Cell<Option<LayoutId>>>,
}

impl Element for TrackedRow {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let layout = self.row.request_layout(window, cx);
        self.layout.set(Some(layout));
        (layout, ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        (): &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.row.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        (): &mut (),
        (): &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.row.paint(window, cx);
    }
}
