//! Keeps a message where it is on screen while the message list changes: the one the user changes,
//! such as by showing another version of it, and the one they are on when the list changes size,
//! which wraps every message above it anew.

use std::cell::Cell;
use std::ops::Range;
use std::panic::Location;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, Context, Element, ElementId, GlobalElementId, InspectorElementId,
    IntoElement, LayoutId, Pixels, ScrollHandle, Styled as _, Window, div, px,
};

use super::{ChatView, at_bottom, composer};
use crate::theme;

/// At least this much of the row the user changed stays in view: about its header.
const LEAST_SHOWN: Pixels = px(40.);

/// Where the message list stays as what it shows changes.
#[derive(Default)]
pub(super) enum Place {
    /// At its end, which it follows.
    #[default]
    End,
    /// Where the user scrolled it.
    Scrolled,
    /// Where the row the user changed keeps its header still, with as much room under the last
    /// message as that takes, until the list is scrolled, the window changes size or a reply is
    /// asked for.
    Held(Hold),
}

pub(super) struct Hold {
    pub(super) row: usize,
    /// How far under the top edge of the list the row starts.
    top: Pixels,
    /// How high the list was when the row was first held.
    list_height: Pixels,
    /// The scroll offset the last frame gave the list for it.
    offset: Option<Pixels>,
    /// Whether the end of the messages stays in view too, which it does once the dock has grown
    /// over it since, until that would keep the caret over the list.
    follows_end: bool,
    /// Where this frame lays the row out.
    row_layout: Laid,
    /// Where this frame lays out the room under the messages.
    room_layout: Laid,
}

impl Hold {
    /// The scroll offset that keeps the row in place in a list laid out as `list`. Called ahead of
    /// the list's own prepaint, so that no frame shows the row anywhere else. A row `in_editor`
    /// goes where its caret needs it, also when that leaves less of it in view than another row
    /// keeps.
    fn offset_in(
        &self,
        list: Bounds<Pixels>,
        in_editor: bool,
        window: &mut Window,
    ) -> Option<Pixels> {
        let row = window.layout_bounds(self.row_layout.get()?);
        let out_of_view = !in_editor && self.top + row.size.height < LEAST_SHOWN;
        let top = if out_of_view {
            px(0.)
        } else if list.size.height < self.list_height {
            self.top.min(list.size.height - LEAST_SHOWN)
        } else {
            self.top
        };
        let offset = list.top() + top - row.top();
        if !self.follows_end {
            return Some(offset.min(px(0.)));
        }
        let room = window.layout_bounds(self.room_layout.get()?);
        // The list's focus ring lies over what it scrolls.
        let end = list.bottom() - theme::FOCUS_RING_WIDTH - room.top();
        Some(offset.min(end).min(px(0.)))
    }
}

/// Where a frame lays an element out.
type Laid = Rc<Cell<Option<LayoutId>>>;

/// The child of the message list that stays in place should the list change size, as the last frame
/// drew it.
pub(super) struct HeldRow {
    child: usize,
    row: Bounds<Pixels>,
    list: Bounds<Pixels>,
    /// How far under the top edge of the list the row starts.
    top: Pixels,
    /// Where this frame lays the row out.
    layout: Laid,
}

impl HeldRow {
    /// The scroll offset that keeps the row in place in a list laid out as `list`, or `None` when
    /// neither has changed size. Called ahead of the list's own prepaint, so that no frame shows
    /// the row anywhere else.
    fn offset_in(&self, list: Bounds<Pixels>, window: &mut Window) -> Option<Pixels> {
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

/// How far a list scrolls to the end of its messages, as last drawn: without the room under them,
/// its last child, which is no part of the chat.
pub(super) fn messages_max_offset(scroll: &ScrollHandle) -> Pixels {
    let room = scroll
        .children_count()
        .checked_sub(1)
        .and_then(|last| scroll.bounds_for_item(last))
        .map_or(px(0.), |room| room.size.height);
    (scroll.max_offset().y - room).max(px(0.))
}

impl ChatView {
    /// Whether the list follows new text.
    pub fn is_following(&self) -> bool {
        match &self.open.place {
            Place::End => true,
            Place::Scrolled => false,
            Place::Held(hold) => hold.follows_end,
        }
    }

    /// Whether the list is scrolled to the end of its messages, or on into the room under them.
    pub fn is_at_bottom(&self) -> bool {
        at_bottom(
            self.scroll.offset().y.as_f32(),
            messages_max_offset(&self.scroll).as_f32(),
        )
    }

    /// Keeps the header of row `row` where it is through what the user is about to change of it
    /// and of the rows after it. A row out of view has no place to keep, and a list that follows a
    /// reply being written goes on doing so.
    pub(super) fn hold_row(&mut self, row: usize) {
        if self.row_in_view(row) {
            self.hold_drawn_row(row);
        }
    }

    /// Holds row `row` where it was last drawn, in view or not, unless the list follows a reply
    /// being written.
    fn hold_drawn_row(&mut self, row: usize) {
        if self.is_following() && self.is_generating() {
            return;
        }
        if let Some(top) = self.child_top(self.list_child_index(row)) {
            self.open.place = Place::Held(Hold {
                row,
                top,
                list_height: self.scroll.bounds().size.height,
                offset: Some(self.scroll.offset().y),
                follows_end: false,
                row_layout: Laid::default(),
                room_layout: Laid::default(),
            });
        }
    }

    /// Lets go of a row held in place, and follows the end again if the list is there.
    fn sync_follow(&mut self) {
        self.open.place = if self.is_at_bottom() {
            Place::End
        } else {
            Place::Scrolled
        };
    }

    /// Re-reads where the list is after a scroll event over it, which scrolls something in it, or
    /// nothing, when the list stays where the hold put it.
    pub(super) fn list_scrolled(&mut self) {
        let at = Some(self.scroll.offset().y);
        if !matches!(&self.open.place, Place::Held(hold) if hold.offset == at) {
            self.sync_follow();
        }
    }

    /// Lets go of the row held in place once the window has another size or the row is gone.
    pub(super) fn drop_stale_hold(&mut self, window: &Window) {
        let size = window.viewport_size();
        let resized = self.drawn_in.replace(size) != Some(size);
        if let Place::Held(hold) = &self.open.place
            && (resized || hold.row >= self.open.rows.len())
        {
            self.sync_follow();
        }
    }

    /// Whether any of row `row` was in view when last drawn.
    fn row_in_view(&self, row: usize) -> bool {
        let list = self.scroll.bounds();
        self.drawn_child(self.list_child_index(row))
            .is_some_and(|row| row.bottom() >= list.top() && row.top() <= list.bottom())
    }

    /// Whether the list holds a row in place with the whole of row `row` in view, as last drawn.
    pub(super) fn holds_in_view(&self, row: usize) -> bool {
        let list = self.scroll.bounds();
        matches!(self.open.place, Place::Held(_))
            && self
                .drawn_child(self.list_child_index(row))
                .is_some_and(|row| row.top() >= list.top() && row.bottom() <= list.bottom())
    }

    /// Where the list last drew its child `child`.
    fn drawn_child(&self, child: usize) -> Option<Bounds<Pixels>> {
        let mut drawn = self.scroll.bounds_for_item(child)?;
        drawn.origin.y += self.scroll.offset().y;
        Some(drawn)
    }

    /// How far under the top edge of the list its child `child` starts, as last drawn.
    fn child_top(&self, child: usize) -> Option<Pixels> {
        Some(self.drawn_child(child)?.top() - self.scroll.bounds().top())
    }

    /// What stays in place should the list change size: the message that has the focus or is being
    /// edited, if it is in view, and otherwise the one at the top edge. `None` for a list that
    /// goes on following its end, as it always does while a reply streams, and in the frame that
    /// adds or removes rows, since the positions of the last one are those of other rows. Also
    /// `None` while the row the user changed is held, which stays through every change.
    pub(super) fn held_row(&self, window: &Window, cx: &App) -> Option<HeldRow> {
        let list = self.list_bounds?;
        let rows = &self.open.rows;
        // The strip and the room under the rows are the last children.
        let children = self.list_child_index(rows.len()) + 2;
        if matches!(self.open.place, Place::Held(_))
            || (self.is_following() && self.is_generating())
            || self.scroll.children_count() != children
        {
            return None;
        }
        let focused = rows
            .iter()
            .position(|row| row.focus.contains_focused(window, cx));
        let edited = self.edited_node().and_then(|node_id| self.row_of(node_id));
        let on = [focused, edited]
            .into_iter()
            .flatten()
            .find(|row| self.row_in_view(*row));
        let child = match on {
            // The end of the last message is the end of the list.
            Some(row) if !self.is_following() || row + 1 < rows.len() => self.list_child_index(row),
            _ if self.is_following() => return None,
            _ => Some(self.scroll.top_item())
                .filter(|child| self.child_top(*child) <= Some(px(0.)))?,
        };
        Some(HeldRow {
            child,
            row: self.scroll.bounds_for_item(child)?,
            list,
            top: self.child_top(child)?,
            layout: Laid::default(),
        })
    }

    /// The children of the message list: `rows`, the one of them that stays in place tracked, the
    /// strip that what floats over the end of the list may cover, and the room that the list can
    /// scroll into to hold a row in place.
    pub(super) fn list_children(
        &self,
        mut rows: Vec<AnyElement>,
        held: Option<&HeldRow>,
        window: &Window,
    ) -> Vec<AnyElement> {
        let block = |height| div().flex_shrink_0().h(height).into_any_element();
        let hold = match &self.open.place {
            Place::Held(hold) => Some(hold),
            Place::End | Place::Scrolled => None,
        };
        let in_place = hold
            .map(|hold| (self.list_child_index(hold.row), &hold.row_layout))
            .or_else(|| held.map(|held| (held.child, &held.layout)));
        if let Some((child, laid)) = in_place
            && child < rows.len()
        {
            let row = rows.remove(child);
            rows.insert(child, tracked(row, laid));
        }
        // A child, because the list is never less high than its padding.
        rows.push(block(self.strip_height()));
        // No row in view needs more than a list as high as the window to stay there.
        rows.push(match hold {
            Some(hold) => tracked(block(window.viewport_size().height), &hold.room_layout),
            None => block(px(0.)),
        });
        rows
    }

    /// What the list keeps empty under its last message for what floats over the composer.
    fn strip_height(&self) -> Pixels {
        composer::STATUS_HEIGHT + self.open.who_speaks_room
    }

    /// Scrolls the list, about to be placed in `bounds`, to where the row held for the user's
    /// change or `held` stays in place, or to its end while it follows that.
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
        let dock_grew = placed.is_some_and(|placed| bounds.size.height < placed.size.height);
        let covers_end = dock_grew && self.is_at_bottom();
        let in_composer = self.composer_edit_node().and_then(|node| self.row_of(node));
        let in_editor = self
            .open
            .editing
            .as_ref()
            .and_then(|editing| self.row_of(editing.node_id));
        let offset = match &mut self.open.place {
            Place::Held(hold) => {
                // The dock that grows to edit the held row is part of the change.
                hold.follows_end |= covers_end && in_composer != Some(hold.row);
                hold.offset = hold.offset_in(bounds, in_editor == Some(hold.row), window);
                hold.offset
            }
            Place::End | Place::Scrolled => {
                let offset = held.and_then(|held| held.offset_in(bounds, window));
                if offset.is_some() {
                    // The end may have left the view or come back to it, which shows once the
                    // list is placed.
                    cx.defer_in(window, |view, _, _| view.sync_follow());
                }
                offset
            }
        };
        if let Some(offset) = offset {
            let mut scrolled = self.scroll.offset();
            scrolled.y = offset;
            self.scroll.set_offset(scrolled);
        } else if self.is_following() {
            self.scroll.scroll_to_bottom();
        }
    }

    /// Moves the row held in place, once the list in `list` is placed, as little as brings the line
    /// of the caret into view when the row is open in its editor. While another row is held, typing
    /// or moving the caret has the one with the editor held instead. The editor knows where the
    /// caret is only once it is placed, so the next frame shows it.
    pub(super) fn keep_caret_in_view(
        &mut self,
        list: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(editing) = self.open.editing.as_mut() else {
            return;
        };
        let editor = editing.state.read(cx);
        let cursor = editor.cursor();
        let caret = editor.range_to_bounds(&(cursor..cursor));
        let edited = editing.caret.replace(cursor) != Some(cursor);
        let node_id = editing.node_id;
        let Place::Held(Hold { row: held, .. }) = self.open.place else {
            return;
        };
        let Some(row) = self.row_of(node_id) else {
            return;
        };
        if row != held {
            if !edited {
                return;
            }
            self.hold_drawn_row(row);
        }
        let top = self.child_top(self.list_child_index(row));
        let (Some(caret), Some(top)) = (caret, top) else {
            return;
        };
        let moved = into_view(
            caret.top()..caret.bottom(),
            list.top()..list.bottom() - self.strip_height(),
            px(1. / window.scale_factor()),
        );
        if let Place::Held(hold) = &mut self.open.place
            && hold.row == row
            && let Some(moved) = moved
        {
            hold.top = top + moved;
            hold.follows_end &= moved < px(0.);
            cx.defer_in(window, |_, _, cx| cx.notify());
        }
    }
}

/// How far down `line` moves to be in `view`, at its top if it is higher than that. `None` for less
/// than a `device_pixel`: what is drawn lies on whole ones, so it may never come any closer.
fn into_view(line: Range<Pixels>, view: Range<Pixels>, device_pixel: Pixels) -> Option<Pixels> {
    let bottom = view.end.max(view.start + (line.end - line.start));
    let moved = (view.start - line.start).max((bottom - line.end).min(px(0.)));
    (moved.abs() >= device_pixel).then_some(moved)
}

/// `element`, which records in `laid` where each frame lays it out.
fn tracked(element: AnyElement, laid: &Laid) -> AnyElement {
    Tracked {
        element,
        laid: laid.clone(),
    }
    .into_any_element()
}

struct Tracked {
    element: AnyElement,
    laid: Laid,
}

impl Element for Tracked {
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
        let layout = self.element.request_layout(window, cx);
        self.laid.set(Some(layout));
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
        self.element.prepaint(window, cx);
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
        self.element.paint(window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_out_of_view_moves_to_the_nearest_edge_by_a_device_pixel_or_more() {
        let moved = |top: f32, view_height: f32, scale: f32| {
            let line = px(top)..px(top + 20.);
            into_view(line, px(0.)..px(view_height), px(1. / scale)).map(Pixels::as_f32)
        };
        assert_eq!(moved(50., 100., 1.), None);
        assert_eq!(moved(-15., 100., 1.), Some(15.));
        assert_eq!(moved(95., 100., 1.), Some(-15.));
        assert_eq!(moved(5., 10., 1.), Some(-5.), "in a view lower than it");
        for scale in [1.25, 1.5, 1.75] {
            let (less, more) = (0.9 / scale, 1.1 / scale);
            for (over, under, moves) in [(-less, 80. + less, false), (-more, 80. + more, true)] {
                assert_eq!(moved(over, 100., scale).is_some(), moves, "{scale}");
                assert_eq!(moved(under, 100., scale).is_some(), moves, "{scale}");
            }
        }
    }
}
