//! Keeps a message where it is on screen while the message list changes: the one the user changes,
//! such as by showing another version of it, and the one they are on when the list changes size,
//! which wraps every message above it anew.

use std::ops::Range;

use gpui::{App, Bounds, Context, ListOffset, Pixels, Window, px};

use super::message_list::EDGE_TOLERANCE;
use super::{ChatView, composer};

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
    row: usize,
    /// How far under the top edge of the list the row starts.
    top: Pixels,
    /// How high the list was when the row was first held.
    list_height: Pixels,
    /// Where the last frame scrolled the list for it.
    pub(super) offset: ListOffset,
    /// Whether the end of the messages stays in view too, which it does once the dock has grown
    /// over it since, until that would keep the caret over the list.
    follows_end: bool,
}

/// The row that stays in place should the list change size, as the last frame drew it.
pub(super) struct HeldRow {
    row: usize,
    /// How far under the top edge of the list the row starts.
    top: Pixels,
    height: Pixels,
}

/// A row to scroll into view, which the first frame does that has the texts it would show parsed.
/// A chat not drawn before starts there without waiting, or at its end if the row will be in view
/// there, and is scrolled again once they are.
#[derive(Clone, Copy)]
pub(super) enum Reveal {
    /// To the top edge of the list.
    AtTop(usize),
    /// As little as shows the whole of it, or its top when it is higher than the list.
    Nearest(usize),
    /// To this far under the top edge of the list, which shows what Tab reached in it. The list
    /// goes on following its end if it is there then.
    To(usize, Pixels),
}

impl Reveal {
    fn row_mut(&mut self) -> &mut usize {
        match self {
            Self::AtTop(row) | Self::Nearest(row) | Self::To(row, _) => row,
        }
    }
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
        if let Some(top) = self.row_top(row) {
            self.hold_row_at(row, top);
        }
    }

    /// Brings row `row`, which is out of view, to the top edge of the list and holds it there.
    pub(super) fn show_and_hold_row(&mut self, row: usize) {
        self.hold_row_at(row, self.list.ring);
    }

    fn hold_row_at(&mut self, row: usize, top: Pixels) {
        if let Some(list) = self.list_bounds {
            self.open.place = Place::Held(Hold {
                row,
                top,
                list_height: list.size.height,
                offset: self.list.state.logical_scroll_top(),
                follows_end: false,
            });
            self.open.reveal = None;
        }
    }

    /// Scrolls the list to show a row, and then stops following its end.
    pub(super) fn reveal(&mut self, reveal: Reveal) {
        self.open.reveal = Some(reveal);
    }

    /// Goes to the end of the list and follows it.
    pub(super) fn follow_end(&mut self) {
        self.open.place = Place::End;
        self.open.reveal = None;
    }

    /// Lets go of a row held in place, and follows the end again if the list is there.
    pub(super) fn sync_follow(&mut self) {
        self.open.place = if self.is_at_bottom() {
            Place::End
        } else {
            Place::Scrolled
        };
    }

    /// Re-reads where the list is after a scroll event over it, which scrolls something in it, or
    /// nothing, when the list stays where the hold put it.
    pub(super) fn list_scrolled(&mut self) {
        let at = self.list.state.logical_scroll_top();
        if matches!(&self.open.place, Place::Held(hold) if hold.offset == at) {
            return;
        }
        self.open.reveal = None;
        self.open.place = if self.list.is_scrolled_to_end() {
            Place::End
        } else {
            // The rows that come into view may be lower than they counted as.
            self.open.end_may_have_moved = true;
            Place::Scrolled
        };
    }

    /// Has the list scrolled to show what Tab reached since the last frame, if that is out of view.
    pub(super) fn show_reached(&mut self, window: &Window, cx: &App) {
        let (Some(reached), Some(list)) = (self.list.take_reached(), self.list_bounds) else {
            return;
        };
        let view = self.list.uncovered(list);
        let mut rows = self.open.rows.iter();
        let row = rows.position(|row| row.focus.contains_focused(window, cx));
        let shown = row.and_then(|row| {
            let top = self.top_to_show(row, reached, view.top()..view.bottom(), window)?;
            Some((row, top))
        });
        if let Some((row, top)) = shown {
            self.reveal(Reveal::To(row, top));
        }
    }

    /// How far under the top edge of the list row `row` has to start for its `line` to be in
    /// `view`, at the top of that if it is higher. Goes by where the last frame painted both.
    /// `None` when the line is in view.
    fn top_to_show(
        &self,
        row: usize,
        line: Range<Pixels>,
        view: Range<Pixels>,
        window: &Window,
    ) -> Option<Pixels> {
        let list = self.list_bounds?;
        let (top, painted) = (self.row_top(row)?, self.painted_top(row)?);
        // From where the row is painted to where it counts as being.
        let line_at = |at: Pixels| at - painted + list.top() + top;
        let moved = into_view(
            line_at(line.start)..line_at(line.end),
            view,
            px(1. / window.scale_factor()),
        )?;
        Some(top + moved)
    }

    /// Lets go of the row held in place once the window has another size.
    pub(super) fn drop_stale_hold(&mut self, window: &Window) {
        let size = window.viewport_size();
        let resized = self.drawn_in.replace(size) != Some(size);
        if resized && matches!(self.open.place, Place::Held(_)) {
            self.sync_follow();
        }
    }

    /// Has what waits for a row go on with it at the place `place_of` gives for its former one, and
    /// lets go of a row that is gone.
    pub(super) fn follow_moved_rows(&mut self, place_of: impl Fn(usize) -> Option<usize>) {
        if let Some(mut reveal) = self.open.reveal.take() {
            self.open.reveal = place_of(*reveal.row_mut()).map(|row| {
                *reveal.row_mut() = row;
                reveal
            });
        }
        if let Place::Held(hold) = &mut self.open.place {
            match place_of(hold.row) {
                Some(row) => hold.row = row,
                None => self.sync_follow(),
            }
        }
    }

    /// Whether the list holds a row in place with the whole of row `row` in view, as last drawn.
    pub(super) fn holds_in_view(&self, row: usize) -> bool {
        matches!(self.open.place, Place::Held(_))
            && self
                .list_bounds
                .zip(self.drawn_row(row))
                .is_some_and(|(list, row)| self.past_edge(row, list).is_none())
    }

    /// The edge that cuts off some of what was drawn at `drawn`, its focus ring included, in the
    /// message list at `list`: the top one if both do.
    fn past_edge(&self, drawn: Bounds<Pixels>, list: Bounds<Pixels>) -> Option<Edge> {
        let view = self.list.viewport(list);
        if drawn.top() < view.top() - EDGE_TOLERANCE {
            Some(Edge::Top)
        } else if drawn.bottom() > view.bottom() + EDGE_TOLERANCE {
            Some(Edge::Bottom)
        } else {
            None
        }
    }

    /// How far under the top edge of the list row `row` starts, as last drawn.
    fn row_top(&self, row: usize) -> Option<Pixels> {
        Some(self.drawn_row(row)?.top() - self.list_bounds?.top())
    }

    /// What stays in place should the list change size: the message that has the focus or is being
    /// edited, if it is in view, and otherwise the one at the top edge. `None` for a list that
    /// goes on following its end, as it always does while a reply streams. Also `None` while the
    /// row the user changed is held, which stays through every change.
    pub(super) fn held_row(&self, window: &Window, cx: &App) -> Option<HeldRow> {
        let rows = &self.open.rows;
        if matches!(self.open.place, Place::Held(_))
            || (self.is_following() && self.is_generating())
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
        let row = match on {
            // The end of the last message is the end of the list.
            Some(row) if !self.is_following() || row + 1 < rows.len() => row,
            _ if self.is_following() => return None,
            _ => self
                .first_row_in_view()
                .filter(|row| self.row_top(*row) <= Some(self.list.ring + EDGE_TOLERANCE))?,
        };
        Some(HeldRow {
            row,
            top: self.row_top(row)?,
            height: self.drawn_row(row)?.size.height,
        })
    }

    /// What the list keeps empty under its last message for what floats over the composer.
    pub(super) fn strip_height(&self) -> Pixels {
        composer::STATUS_HEIGHT + self.open.who_speaks_room
    }

    /// Scrolls the list, about to be placed in `bounds`, to where the row held for the user's
    /// change or `held` stays in place, to the row it is to show, or to its end while it follows
    /// that. Called ahead of the list's own prepaint, so that no frame shows the row anywhere else.
    pub(super) fn keep_place(
        &mut self,
        held: Option<&HeldRow>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let placed = self.list_bounds;
        if placed.is_none_or(|placed| placed.size.height != bounds.size.height) {
            // What floats over the list is placed by the height that was last recorded.
            cx.defer_in(window, |_, _, cx| cx.notify());
        }
        let dock_grew = placed.is_some_and(|placed| bounds.size.height < placed.size.height);
        let covers_end = dock_grew && self.is_at_bottom();
        let reaches = matches!(self.open.reveal, Some(Reveal::To(..)));
        let reveal = self.open.reveal.map(|reveal| self.reveal_top(reveal));
        let chat_is_new = self.first_row_in_view().is_none();
        self.list_bounds = Some(bounds);
        self.list.begin_frame(
            placed.is_none_or(|placed| placed.size.width != bounds.size.width),
            window,
        );
        let new_look = self.sync_look(cx);
        let resized = new_look || placed.is_none_or(|placed| placed.size != bounds.size);

        let mut rows = Rows {
            view: self,
            list: bounds,
            window,
            cx,
        };
        let mut waits_for_text = false;
        let revealed = reveal.flatten().and_then(|(row, edge)| {
            let offset = rows.offset_revealing(row, edge);
            waits_for_text = !rows.are_parsed_at(offset);
            // A chat not drawn yet has no other place to show until the texts are parsed, except
            // for its end if that is where the row will be.
            let goes_ahead = chat_is_new && !rows.shows_end_at(offset);
            (goes_ahead || !waits_for_text).then_some(offset)
        });
        if revealed.is_some() || matches!(reveal, Some(None)) {
            self.open.place = Place::Scrolled;
            if !waits_for_text {
                self.open.reveal = None;
            }
        }

        let in_composer = self.composer_edit_node().and_then(|node| self.row_of(node));
        if let Place::Held(hold) = &mut self.open.place {
            // The dock that grows to edit the held row is part of the change.
            hold.follows_end |= covers_end && in_composer != Some(hold.row);
        }
        // No row in view needs more than a list as high as the window to stay there.
        self.list.room = match self.open.place {
            Place::Held(_) => window.viewport_size().height,
            Place::End | Place::Scrolled => px(0.),
        };

        let mut rows = Rows {
            view: self,
            list: bounds,
            window,
            cx,
        };
        let offset = if revealed.is_some() {
            revealed
        } else if matches!(rows.view.open.place, Place::Held(_)) {
            rows.offset_of_hold()
        } else {
            held.filter(|_| resized)
                .map(|held| rows.offset_of_held(held))
        };
        if let Some(offset) = offset {
            // The end may have left the view or come back to it, which shows once the list is
            // laid out.
            self.open.end_may_have_moved |=
                (revealed.is_none() || reaches) && !matches!(self.open.place, Place::Held(_));
            self.list.state.scroll_to(offset);
        } else if self.is_following() {
            self.list.state.scroll_to_end();
        }
    }

    /// The row to show and which of its edges goes to that of the list, going by where the last
    /// frame drew it. `None` when the whole of it is in view.
    fn reveal_top(&self, reveal: Reveal) -> Option<(usize, Edge)> {
        let row = match reveal {
            Reveal::AtTop(row) => return Some((row, Edge::Top)),
            Reveal::To(row, top) => return Some((row, Edge::UnderTop(top))),
            Reveal::Nearest(row) => row,
        };
        let above = self.first_row_in_view().is_none_or(|first| row < first);
        let Some((drawn, list)) = self.drawn_row(row).zip(self.list_bounds) else {
            return Some((row, if above { Edge::Top } else { Edge::Bottom }));
        };
        self.past_edge(drawn, list).map(|edge| (row, edge))
    }

    /// Moves the row held in place, once the list is laid out, as little as brings the line
    /// of the caret into view when the row is open in its editor. While another row is held, typing
    /// or moving the caret has the one with the editor held instead. The editor knows where the
    /// caret is only once it is placed, so the next frame shows it.
    pub(super) fn keep_caret_in_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(editing), Some(list)) = (self.open.editing.as_mut(), self.list_bounds) else {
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
        let Some(caret) = caret else { return };
        let line = caret.top()..caret.bottom();
        let view = list.top()..list.bottom() - self.strip_height();
        let top = self.top_to_show(row, line, view, window);
        if let Place::Held(hold) = &mut self.open.place
            && hold.row == row
            && let Some(top) = top
        {
            let moves_up = top < hold.top;
            hold.top = top;
            hold.follows_end &= moves_up;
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

#[derive(Clone, Copy)]
enum Edge {
    Top,
    /// Not at an edge, but this far under the top one.
    UnderTop(Pixels),
    Bottom,
}

/// Works out where the list in `list` has to be scrolled for a row to start at a given place. Only
/// the rows between it and the top edge matter for that. They are laid out here, ahead of the list,
/// which knows how high they are only once it has laid them out itself. A place is measured from
/// the top edge of the list down.
struct Rows<'a, 'cx> {
    view: &'a mut ChatView,
    list: Bounds<Pixels>,
    window: &'a mut Window,
    cx: &'a mut Context<'cx, ChatView>,
}

impl Rows<'_, '_> {
    fn width(&self) -> Pixels {
        self.view.list.viewport(self.list).size.width
    }

    fn item_height(&mut self, item: usize) -> Pixels {
        self.view
            .item_height(item, self.width(), self.window, self.cx)
    }

    fn height_over_row(&mut self, row: usize) -> Pixels {
        self.view
            .height_over_row(row, self.width(), self.window, self.cx)
    }

    fn row_height(&mut self, row: usize) -> Pixels {
        self.item_height(row) - self.height_over_row(row)
    }

    /// Where the list is scrolled when row `row` starts at `top`, or higher when there is not that
    /// much over it.
    fn offset_with_row_at(&mut self, row: usize, top: Pixels) -> ListOffset {
        let top = top - self.height_over_row(row);
        self.offset_with_item_at(row, top)
    }

    fn offset_with_item_at(&mut self, item: usize, top: Pixels) -> ListOffset {
        let top = top - self.view.list.ring;
        let (mut item_ix, mut above) = (item, px(0.));
        while above < top && item_ix > 0 {
            item_ix -= 1;
            above += self.item_height(item_ix);
        }
        ListOffset {
            item_ix,
            offset_in_item: (above - top).max(px(0.)),
        }
    }

    /// The lowest place of a row `height` high that shows the whole of it, or its top when it is
    /// higher than the list.
    fn lowest_top(&self, height: Pixels) -> Pixels {
        let ring = self.view.list.ring;
        (self.list.size.height - ring - height).max(ring)
    }

    /// Where the list is scrolled for row `row` to be at `edge`.
    fn offset_revealing(&mut self, row: usize, edge: Edge) -> ListOffset {
        let top = match edge {
            Edge::Top => self.view.list.ring,
            Edge::UnderTop(top) => top,
            Edge::Bottom => {
                let height = self.row_height(row);
                self.lowest_top(height)
            }
        };
        self.offset_with_row_at(row, top)
    }

    /// Whether every text in view with the list scrolled to `offset` is parsed. The parsing of
    /// those never drawn starts here.
    fn are_parsed_at(&mut self, offset: ListOffset) -> bool {
        let below = offset.item_ix..self.view.open.rows.len();
        let above = (0..offset.item_ix).rev();
        let mut room = self.list.size.height + offset.offset_in_item;
        let mut parsed = true;
        // A list that would be scrolled past its end shows more of the rows above instead.
        for row in below.chain(above) {
            if room <= px(0.) {
                break;
            }
            room -= self.item_height(row);
            parsed &= !self.view.is_parsing(row, self.cx);
        }
        parsed
    }

    /// Whether the messages from `offset` on are too low to fill the list, which then shows its
    /// end. Not while one of them is still parsed, for it may turn out higher.
    fn shows_end_at(&mut self, offset: ListOffset) -> bool {
        let view = self.view.list.viewport(self.list).size.height;
        let mut room = view - self.view.strip_height() + offset.offset_in_item;
        for row in offset.item_ix..self.view.open.rows.len() {
            room -= self.item_height(row);
            if room <= px(0.) || self.view.is_parsing(row, self.cx) {
                return false;
            }
        }
        true
    }

    /// Where the list is scrolled for `held` to stay in place.
    fn offset_of_held(&mut self, held: &HeldRow) -> ListOffset {
        let height = self.row_height(held.row);
        let top = if held.top < px(0.) {
            // The same part of its text stays at the edge.
            held.top * (height / held.height)
        } else {
            held.top.min(self.lowest_top(height))
        };
        self.offset_with_row_at(held.row, top)
    }

    /// Where the list is scrolled for the row the user changed to stay in place. One open in its
    /// editor goes where its caret needs it, also when that leaves less of it in view than another
    /// row keeps.
    fn offset_of_hold(&mut self) -> Option<ListOffset> {
        let Place::Held(hold) = &self.view.open.place else {
            return None;
        };
        let (row, top, list_height) = (hold.row, hold.top, hold.list_height);
        let follows_end = hold.follows_end;
        let editing = self.view.open.editing.as_ref();
        let in_editor = editing.is_some_and(|it| self.view.row_of(it.node_id) == Some(row));
        let height = self.row_height(row);
        let out_of_view = !in_editor && top + height < LEAST_SHOWN;
        let top = if out_of_view {
            px(0.)
        } else if self.list.size.height < list_height {
            top.min(self.list.size.height - LEAST_SHOWN)
        } else {
            top
        };
        if follows_end && self.end_is_below(row, top + height) {
            let strip = self.view.open.rows.len();
            let end = self.list.size.height - self.view.list.ring;
            let top = end - self.view.strip_height();
            return Some(self.offset_with_item_at(strip, top));
        }
        Some(self.offset_with_row_at(row, top))
    }

    /// Whether the end of the messages is out of view under the list when row `row` ends at `end`.
    fn end_is_below(&mut self, row: usize, mut end: Pixels) -> bool {
        let edge = self.list.size.height - self.view.list.ring;
        end += self.view.strip_height();
        for item in row + 1..self.view.open.rows.len() {
            if end > edge {
                return true;
            }
            end += self.item_height(item);
        }
        end > edge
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
