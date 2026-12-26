//! The virtual list of a chat's messages, which lays out and draws only those in view.
//!
//! Item `i` of the list is row `i`: a message, or the reply streaming in after the last one. One
//! more item, the last, holds the strip and the room under the messages. The line over the last
//! Summary belongs to the item of that Summary, so that an item's index is always its row's.

use std::cell::Cell;
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

use adamantine_core::config::ChatWidth;
use adamantine_core::session::{NodeId, Role};
use gpui::{
    AnyElement, App, Bounds, ContentMask, Context, Element, ElementId, FocusHandle,
    GlobalElementId, InspectorElementId, InteractiveElement, IntoElement, LayoutId, ListAlignment,
    ListOffset, ListState, ParentElement as _, Pixels, Point, SharedString, Size, Styled as _,
    Window, div, point, px, size,
};
use gpui_base::{Scrollbar, ScrollbarAxis, ScrollbarHandle, TextSelection};
use gpui_component::{ActiveTheme as _, WindowExt as _, v_flex};

use super::held_row::Place;
use super::{
    BOTTOM_TOLERANCE_PX, ChatView, LINE_FOR_THE_TEXT, Open, Row, WAITING_FOR_REPLY, at_bottom,
    message_row,
};
use crate::link_reveal::reveals_links;
use crate::markdown::without_trailing_line_endings;
use crate::theme;

/// How far outside the view rows are laid out, so that a wheel step ends among rows whose heights
/// are known.
const OVERDRAW: Pixels = px(1500.);
/// The height a row counts as having until it is laid out. Rows of one line are lower and long
/// replies higher; it only has to keep a wheel step past the overdraw from passing over rows that
/// would count as nothing.
const USUAL_ROW_HEIGHT: Pixels = px(300.);
/// A row painted out of view goes right under the last one in view, give or take what adding up
/// fractional heights loses.
pub(super) const EDGE_TOLERANCE: Pixels = px(0.5);

/// What tells the message of a row from those of the others.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct RowKey {
    /// `None` while the message, or the reply streaming in, is not stored.
    node: Option<NodeId>,
    role: Role,
}

/// For each of the `new` rows, first to last, which of the `old` ones it goes on as. A row goes on
/// with its message. Of the messages between two that stay, each takes the row that was in its
/// place, as another version of a message does, or a message that has been stored since. A new
/// Summary, which is put in above messages that stay, takes the place of none but a Summary.
fn kept_rows(old: &[RowKey], new: &[RowKey]) -> Vec<Option<usize>> {
    let places: HashMap<NodeId, usize> = old
        .iter()
        .enumerate()
        .filter_map(|(place, key)| Some((key.node?, place)))
        .collect();
    let mut from = 0;
    let same: Vec<Option<usize>> = new
        .iter()
        .map(|key| {
            let place = *places.get(&key.node?)?;
            (place >= from).then(|| {
                from = place + 1;
                place
            })
        })
        .collect();
    let mut limit = old.len();
    let mut limits: Vec<usize> = same
        .iter()
        .rev()
        .map(|same| {
            let before = same.unwrap_or(limit);
            std::mem::replace(&mut limit, before)
        })
        .collect();
    limits.reverse();

    let mut next = 0;
    new.iter()
        .zip(same)
        .zip(limits)
        .map(|((key, same), limit)| {
            let in_its_place = (next < limit)
                .then_some(next)
                .filter(|&place| key.role != Role::Summary || old[place].role == Role::Summary);
            let kept = same.or(in_its_place);
            next = kept.map_or(next, |place| place + 1);
            kept
        })
        .collect()
}

/// The replacements that turn a list of `old` rows into the one whose rows go on as `kept`, first
/// to last: the items replaced, as counted once those before are made, and the new rows that take
/// their place.
fn splices(old: usize, kept: &[Option<usize>]) -> Vec<(Range<usize>, Range<usize>)> {
    let mut splices = Vec::new();
    let (mut old_next, mut new_next) = (0, 0);
    let ends = [(kept.len(), old)];
    let stays = kept
        .iter()
        .enumerate()
        .filter_map(|(new, kept)| Some((new, (*kept)?)));
    for (new, kept) in stays.chain(ends) {
        if kept > old_next || new > new_next {
            splices.push((new_next..new_next + (kept - old_next), new_next..new));
        }
        (old_next, new_next) = (kept + 1, new + 1);
    }
    splices
}

/// What besides the width of the list the heights of all rows depend on.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Look {
    chat_width: ChatWidth,
    font_size: Pixels,
    font_family: SharedString,
    show_thinking: bool,
}

/// Where an element was last painted, and in which frame.
pub(super) type Painted = Rc<Cell<Option<(usize, Bounds<Pixels>)>>>;

/// The rows as the last frame drew them.
pub(super) struct MessageList {
    pub(super) state: ListState,
    /// Counts the frames, so that a row can tell whether the last one drew it.
    frame: usize,
    /// The strip under the messages, whose end is that of the chat.
    strip: Painted,
    /// How wide the focus ring around the rows is drawn, in whole device pixels.
    pub(super) ring: Pixels,
    /// How much room there is under the strip.
    pub(super) room: Pixels,
    /// How much of that the last item had when it was last laid out. The list goes on counting it
    /// as that high for as long as it is out of view.
    counted_room: Pixels,
    /// Whether the list has forgotten the heights that stand in for those of rows not laid out.
    hints_due: bool,
    look: Option<Look>,
    /// What Tab reached since the last frame, for the next one to show.
    reached: Reached,
    /// How much of the rows' room is covered at its end by the lines and the question that float
    /// over the composer now.
    covered: Rc<Cell<Pixels>>,
}

/// `view`, the room of the rows, without the last `covered` of it.
fn without_covered(mut view: Bounds<Pixels>, covered: Pixels) -> Bounds<Pixels> {
    view.size.height = (view.size.height - covered).max(px(0.));
    view
}

/// From where to where down the window something was painted that Tab reached, if anything.
type Reached = Rc<Cell<Option<Range<Pixels>>>>;

/// As high as the highest control in a message, the portrait with its focus ring, or higher.
const CONTROL_HEIGHT: Pixels = px(100.);

/// The room that [`ReachedInList`] tells the toolkit there is to scroll in, either way. It is more
/// than any message needs, and little enough for a place in it to be exact to a part of a pixel.
const ROOM_TO_SCROLL: Pixels = px(500_000.);

/// Has the toolkit tell where a control in the list is that a key reaches out of view. It tells
/// only how far to scroll for that, going by where the control is painted, which is not where its
/// row belongs when that is out of view. So the list is not scrolled here, but by the next frame,
/// which knows better.
struct ReachedInList {
    state: ListState,
    reached: Reached,
    covered: Rc<Cell<Pixels>>,
}

impl ScrollbarHandle for ReachedInList {
    fn viewport_bounds(&self) -> Bounds<Pixels> {
        without_covered(self.state.viewport_bounds(), self.covered.get())
    }

    fn offset(&self) -> Point<Pixels> {
        point(px(0.), -ROOM_TO_SCROLL)
    }

    fn set_offset(&self, offset: Point<Pixels>) {
        let view = self.viewport_bounds();
        let down = offset.y - self.offset().y;
        // The control goes to the edge of the view that it is past.
        self.reached.set(Some(if down > px(0.) {
            let top = view.top() - down;
            top..top + CONTROL_HEIGHT
        } else {
            let bottom = view.bottom() - down;
            bottom - CONTROL_HEIGHT..bottom
        }));
    }

    fn content_size(&self) -> Size<Pixels> {
        let view = self.viewport_bounds().size;
        size(view.width, view.height + ROOM_TO_SCROLL * 2.)
    }
}

impl MessageList {
    pub(super) fn new(cx: &mut Context<ChatView>) -> Self {
        let state = ListState::new(1, ListAlignment::Top, OVERDRAW);
        let view = cx.entity().downgrade();
        // A long text and one that goes on from the former are parsed in the background.
        state.set_item_measurement_readiness(move |item, cx| {
            view.upgrade()
                .is_none_or(|view| view.read(cx).shows_its_text(item, cx))
        });
        Self {
            state,
            frame: 0,
            strip: Painted::default(),
            ring: theme::FOCUS_RING_WIDTH,
            room: px(0.),
            counted_room: px(0.),
            hints_due: true,
            look: None,
            reached: Rc::default(),
            covered: Rc::default(),
        }
    }

    /// Has `area`, which the list is drawn in, scroll the list just so far that what Tab moves the
    /// focus to is in view: a control, or a link of a text.
    pub(super) fn shows_what_tab_reaches<E: InteractiveElement>(&self, area: E) -> E {
        let controls = ReachedInList {
            state: self.state.clone(),
            reached: self.reached.clone(),
            covered: self.covered.clone(),
        };
        let controls = Rc::new(controls);
        let area = Scrollbar::bind_scroll_parent(area, controls.clone(), ScrollbarAxis::Vertical);
        let reached = self.reached.clone();
        reveals_links(
            area,
            move || controls.viewport_bounds().size.height,
            move |link, window, _| {
                reached.set(Some(link.top()..link.bottom()));
                window.refresh();
            },
        )
    }

    /// Starts the list of another chat, of no rows yet.
    pub(super) fn clear(&mut self) {
        self.state.reset(1);
        self.counted_room = px(0.);
        self.hints_due = true;
    }

    /// Where what Tab reached since the last frame was painted, once.
    pub(super) fn take_reached(&self) -> Option<Range<Pixels>> {
        self.reached.take()
    }

    /// Has every row out of view laid out again before its height is used, counting on the former
    /// one until then.
    pub(super) fn forget_heights(&self) {
        self.state.remeasure_items(0..self.state.item_count());
    }

    /// Starts a frame whose list is laid out in another width than the last one if `new_width`.
    pub(super) fn begin_frame(&mut self, new_width: bool, window: &Window) {
        self.frame += 1;
        self.ring = window.pixel_snap(theme::FOCUS_RING_WIDTH);
        self.hints_due |= new_width;
    }

    /// The part of `outer`, the message list with its focus ring, that its rows are drawn in.
    pub(super) fn viewport(&self, outer: Bounds<Pixels>) -> Bounds<Pixels> {
        outer.inset(self.ring)
    }

    /// The part of [`Self::viewport`] that nothing floats over.
    pub(super) fn uncovered(&self, outer: Bounds<Pixels>) -> Bounds<Pixels> {
        without_covered(self.viewport(outer), self.covered.get())
    }

    /// Notes that the last `height` of the message list with its focus ring is covered now.
    pub(super) fn set_covered(&self, height: Pixels) {
        self.covered.set((height - self.ring).max(px(0.)));
    }

    fn painted(&self, element: &Painted) -> Option<Bounds<Pixels>> {
        let (frame, bounds) = element.get()?;
        (frame == self.frame).then_some(bounds)
    }

    /// Whether the list, scrolled since it was last laid out, is at the end of its messages as far
    /// as the heights of its rows are known.
    pub(super) fn is_scrolled_to_end(&self) -> bool {
        let end = (self.state.max_offset_for_scrollbar().y - self.counted_room).max(px(0.));
        at_bottom(
            self.state.scroll_px_offset_for_scrollbar().y.as_f32(),
            end.as_f32(),
        )
    }

    /// Names the place of the list by the row that is at its top edge. A wheel that went past the
    /// rows laid out leaves it named by one farther up, with more of that scrolled out than it
    /// turned out to be high.
    fn name_place_by_top_row(&self) {
        let top = self.state.logical_scroll_top();
        let (mut item, mut offset) = (top.item_ix, top.offset_in_item);
        while item + 1 < self.state.item_count()
            && let Some(row) = self.state.bounds_for_item(item)
            && offset >= row.size.height
        {
            offset -= row.size.height;
            item += 1;
        }
        if item != top.item_ix {
            self.state.scroll_to(ListOffset {
                item_ix: item,
                offset_in_item: offset,
            });
        }
    }

    /// Gives the rows not laid out a height to count with. The list forgets it at its first layout
    /// and in every new width, and a new row has none.
    fn give_hints(&mut self) {
        if std::mem::take(&mut self.hints_due) {
            // The handle shares its state with the list's own.
            drop(
                self.state
                    .clone()
                    .with_uniform_item_height(USUAL_ROW_HEIGHT),
            );
        }
    }
}

impl ChatView {
    /// How many rows the list draws: the messages and the reply streaming in.
    pub(super) fn row_count(&self) -> usize {
        self.messages().len() + usize::from(self.open.turn.draft().is_some())
    }

    fn row_keys(&self) -> impl Iterator<Item = RowKey> {
        let draft = self.open.turn.draft().map(|_| RowKey {
            node: None,
            role: Role::Assistant,
        });
        let stored = self.messages().iter().map(|message| RowKey {
            node: message.node_id,
            role: message.role,
        });
        stored.chain(draft)
    }

    /// For each row to draw, which of the rows there are now it goes on as, or `None` when these
    /// are the same.
    pub(super) fn changed_rows(&self) -> Option<Vec<Option<usize>>> {
        let former = self.open.rows.iter().map(|row| row.key);
        if former.clone().eq(self.row_keys()) {
            return None;
        }
        let new: Vec<_> = self.row_keys().collect();
        Some(kept_rows(&former.collect::<Vec<_>>(), &new))
    }

    /// Makes the rows those that the list draws, each with a focus handle for every file it shows,
    /// and tells the list what changed.
    pub(super) fn sync_rows(&mut self, cx: &mut Context<Self>) {
        if let Some(kept) = self.changed_rows() {
            self.change_rows(&kept, cx);
        }
        let messages = self.open.session.iter().flat_map(|shown| &shown.messages);
        for (row, message) in self.open.rows.iter_mut().zip(messages) {
            row.files.resize_with(message.attachments.len(), || {
                cx.focus_handle().tab_stop(true)
            });
        }
    }

    fn change_rows(&mut self, kept: &[Option<usize>], cx: &mut Context<Self>) {
        let keys: Vec<_> = self.row_keys().collect();
        let mut former: Vec<_> = std::mem::take(&mut self.open.rows)
            .into_iter()
            .map(Some)
            .collect();
        let splices = splices(former.len(), kept);
        self.open.rows = keys
            .into_iter()
            .zip(kept)
            .map(
                |(key, kept)| match kept.and_then(|place| former[place].take()) {
                    Some(row) => Row { key, ..row },
                    None => Row::new(key, cx),
                },
            )
            .collect();
        for (items, rows) in splices {
            let handles = self.open.rows[rows]
                .iter()
                .map(|row| Some(row.focus.clone()));
            self.list.state.splice_focusable(items, handles);
        }
        // Also has the heights of the rows that stay forgotten.
        self.list.hints_due = true;
        self.open.unsent = self.unsent_count();
        self.open.prompts = self
            .messages()
            .iter()
            .enumerate()
            .filter(|(_, message)| message.role == Role::User)
            .map(|(row, _)| row)
            .collect();
        self.follow_moved_rows(|former| kept.iter().position(|kept| *kept == Some(former)));
    }

    /// Has the reply streaming in shown as it is now.
    pub(super) fn sync_draft(&mut self) {
        let row = self.messages().len();
        let Open { session, turn, .. } = &mut self.open;
        let Some(draft) = turn.draft_mut() else {
            return;
        };
        let shown = Some(draft.show(session.as_ref(), &self.display));
        if draft.shown != shown {
            draft.shown = shown;
            self.list.state.remeasure_items(row..row + 1);
        }
    }

    /// Makes the rendered markdown of row `row`, which is about to be drawn, follow its text. A
    /// text that did not change is not parsed again, and the renderer appends to one that only
    /// grew.
    fn sync_markdown(&mut self, row: usize, cx: &mut App) {
        let Open {
            session,
            turn,
            rows,
            ..
        } = &mut self.open;
        let messages = session.as_ref().map_or(&[][..], |shown| &shown.messages);
        let text = match messages.get(row) {
            Some(message) if message.role == Role::Summary || message.is_file_row() => return,
            Some(message) => &message.text,
            None => {
                let Some(draft) = turn.draft() else {
                    return;
                };
                let text = draft.shown.as_ref().map_or("", |shown| &shown.text);
                match (
                    without_trailing_line_endings(text),
                    draft.reasoning.is_empty(),
                ) {
                    ("", true) => WAITING_FOR_REPLY,
                    ("", false) => LINE_FOR_THE_TEXT,
                    (text, _) => text,
                }
            }
        };
        rows[row].show(text, cx);
    }

    /// Whether row `row` shows all of its text, and not a former one until it is parsed. The reply
    /// streaming in always counts as doing so: its text is seldom parsed to the end, and it is laid
    /// out again as it grows.
    fn shows_its_text(&self, row: usize, cx: &App) -> bool {
        let body = self.open.rows.get(row).and_then(|row| row.body.as_ref());
        row >= self.messages().len()
            || body.is_none_or(|body| {
                let shown = body.state.read(cx).rendered_text();
                shown.source().len() == body.markdown.len()
            })
    }

    /// Whether the text of row `row` is still being parsed, until which it shows none of it.
    pub(super) fn is_parsing(&self, row: usize, cx: &App) -> bool {
        let body = self.open.rows.get(row).and_then(|row| row.body.as_ref());
        body.is_some_and(|body| body.state.read(cx).is_parsing())
    }

    /// What the item of row `row` holds over it: the space over the first message, or the line
    /// over the last Summary.
    fn over_row(&self, row: usize, cx: &App) -> Option<AnyElement> {
        if row == 0 {
            let space = div().h(message_row::lane_padding_top());
            return Some(space.into_any_element());
        }
        (self.shows_not_sent_divider() && row == self.open.unsent).then(|| {
            message_row::in_column(Self::not_sent_divider(cx), self.chat_width).into_any_element()
        })
    }

    /// Item `item` of the list.
    pub(super) fn list_item(
        &mut self,
        item: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if item >= self.open.rows.len() {
            self.list.counted_room = self.list.room;
            return v_flex()
                .w_full()
                .child(self.watched(div().h(self.strip_height()), &self.list.strip))
                .child(div().h(self.list.room))
                .into_any_element();
        }
        self.sync_markdown(item, cx);
        self.sync_summary_cut(item, window, cx);
        let row = match self.messages().get(item) {
            Some(message) => Some(self.stored_row(item, message, window, cx)),
            None => self.streaming_row(window, cx),
        };
        let row = row.map(|row| {
            let row = message_row::in_column(row, self.chat_width);
            self.watched(row, &self.open.rows[item].painted)
        });
        // The column centres itself, which the root of an item cannot.
        v_flex()
            .w_full()
            .children(self.over_row(item, cx))
            .children(row)
            .into_any_element()
    }

    /// `element`, which records in `painted` where this frame paints it.
    fn watched(&self, element: impl IntoElement, painted: &Painted) -> Watched {
        Watched {
            element: element.into_any_element(),
            painted: painted.clone(),
            frame: self.list.frame,
            covered: self.list.covered.get(),
        }
    }

    /// How high the item of row `row` is over the row itself in a list `width` wide.
    pub(super) fn height_over_row(
        &self,
        row: usize,
        width: Pixels,
        window: &mut Window,
        cx: &mut App,
    ) -> Pixels {
        self.over_row(row, cx)
            .map_or(px(0.), |over| height_of(over, width, window, cx))
    }

    /// How high item `item` is in a list `width` wide.
    pub(super) fn item_height(
        &mut self,
        item: usize,
        width: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Pixels {
        let item = self.list_item(item, window, cx);
        height_of(item, width, window, cx)
    }

    /// Where the last frame drew row `row`. One out of view that was drawn all the same, for the
    /// focus in it, counts as right over the list when it is above what is in view.
    pub(super) fn drawn_row(&self, row: usize) -> Option<Bounds<Pixels>> {
        let mut drawn = self.list.painted(&self.open.rows.get(row)?.painted)?;
        if !self.shows(drawn) && self.first_row_in_view().is_some_and(|first| row < first) {
            drawn.origin.y = self.list_bounds?.top() - drawn.size.height;
        }
        Some(drawn)
    }

    /// Where the last frame painted the top edge of row `row`, wherever it counts as being.
    pub(super) fn painted_top(&self, row: usize) -> Option<Pixels> {
        let painted = self.list.painted(&self.open.rows.get(row)?.painted)?;
        Some(painted.top())
    }

    /// Whether any of what was painted at `drawn` is in the list as last drawn.
    fn shows(&self, drawn: Bounds<Pixels>) -> bool {
        self.list_bounds.is_some_and(|list| {
            let view = self.list.viewport(list);
            drawn.bottom() > view.top() && drawn.top() < view.bottom() - EDGE_TOLERANCE
        })
    }

    /// The rows any of which was in view when last drawn, first to last.
    fn rows_in_view(&self) -> impl DoubleEndedIterator<Item = usize> {
        self.open
            .rows
            .iter()
            .enumerate()
            .filter(|(_, row)| {
                self.list
                    .painted(&row.painted)
                    .is_some_and(|drawn| self.shows(drawn))
            })
            .map(|(row, _)| row)
    }

    pub(super) fn first_row_in_view(&self) -> Option<usize> {
        self.rows_in_view().next()
    }

    pub(super) fn last_row_in_view(&self) -> Option<usize> {
        self.rows_in_view().next_back()
    }

    /// Whether any of row `row` was in view when last drawn.
    pub(super) fn row_in_view(&self, row: usize) -> bool {
        self.drawn_row(row).is_some_and(|drawn| self.shows(drawn))
    }

    /// Whether the list, as last drawn, is scrolled to the end of its messages, or on into the
    /// room under them.
    pub fn is_at_bottom(&self) -> bool {
        self.list_bounds.is_none_or(|list| {
            let view = self.list.viewport(list);
            self.list
                .painted(&self.list.strip)
                .is_some_and(|strip| strip.bottom() <= view.bottom() + px(BOTTOM_TOLERANCE_PX))
        })
    }

    /// Has the heights of all rows forgotten once something else than the list's width has changed
    /// them. Returns whether it has.
    pub(super) fn sync_look(&mut self, cx: &App) -> bool {
        let look = Look {
            chat_width: self.chat_width,
            font_size: cx.theme().font_size,
            font_family: cx.theme().font_family.clone(),
            show_thinking: self.show_thinking,
        };
        if self.list.look.as_ref() == Some(&look) {
            return false;
        }
        self.list.look = Some(look);
        self.list.forget_heights();
        true
    }

    /// Brings what depends on where the rows are up to date, once the list is laid out and before
    /// it is painted.
    pub(super) fn list_laid_out(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.list.name_place_by_top_row();
        if std::mem::take(&mut self.open.end_may_have_moved) {
            self.sync_follow();
        }
        if let Place::Held(hold) = &mut self.open.place {
            hold.offset = self.list.state.logical_scroll_top();
        }
        self.list.give_hints();
        self.end_selection_out_of_view(window, cx);
    }

    /// Ends a selection across messages once one that holds a part of it is out of view. The
    /// toolkit takes the order of the texts from the order they are painted in, and a row out of
    /// view is painted last or not at all, so that a copy would give other text than was marked.
    fn end_selection_out_of_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !TextSelection::has_selection(window, cx) {
            return;
        }
        let drawn_since = self.list.frame - 1;
        for row in &mut self.open.rows {
            // Asking for the selected text goes through all of a text, and a row takes up a
            // selection only while it is drawn.
            let drawn = row.painted.get();
            if row.holds_selection || drawn.is_some_and(|(frame, _)| frame >= drawn_since) {
                let body = row.body.as_ref();
                row.holds_selection =
                    body.is_some_and(|body| !body.state.read(cx).selected_text().is_empty());
            }
        }
        let rows = self.open.rows.iter().enumerate();
        let holding: Vec<usize> = rows
            .filter(|(_, row)| row.holds_selection)
            .map(|(row, _)| row)
            .collect();
        if holding.len() > 1 && !holding.iter().all(|&row| self.row_in_view(row)) {
            TextSelection::clear(window, cx);
        }
    }

    /// Remembers which row has the focus, for as long as a dialog has it instead.
    pub(super) fn note_focused_row(&mut self, window: &mut Window, cx: &mut App) {
        let mut rows = self.open.rows.iter().map(|row| &row.focus);
        let focused = rows.find(|focus| focus.contains_focused(window, cx));
        if focused.is_some() || self.open.focused_row.is_some() && !window.has_active_dialog(cx) {
            self.open.focused_row = focused.cloned();
        }
    }

    /// The message in whose text something had the focus that is now gone from the window, while
    /// the loss of it is handled.
    pub(crate) fn message_losing_focus(&self, window: &Window, cx: &App) -> Option<FocusHandle> {
        let around = window.focus_lost_restore_target(cx)?;
        let row = self.open.rows.iter().find(|row| {
            let body = row.body.as_ref();
            body.is_some_and(|body| *body.state.read(cx).focus_handle() == around)
        })?;
        Some(row.focus.clone())
    }

    /// The rows that the list left out but that have to be drawn: the one open in its editor, which
    /// would have no place in the Tab order, and the one a dialog gives the focus back to, which
    /// could not take it. The list draws a row out of view only while the focus is in it.
    pub(super) fn kept_rows_not_drawn(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let editing = self.open.editing.as_ref();
        let edited = editing.and_then(|editing| self.row_of(editing.node_id));
        let focused = self.open.focused_row.as_ref().and_then(|focus| {
            let mut rows = self.open.rows.iter();
            rows.position(|row| row.focus == *focus)
        });
        let kept = edited
            .into_iter()
            .chain(focused.filter(|_| focused != edited));
        kept.filter(|&row| self.drawn_row(row).is_none())
            .collect::<Vec<_>>()
            .into_iter()
            .map(|row| self.list_item(row, window, cx))
            .collect()
    }
}

/// How high `element` is in `width`.
pub(super) fn height_of(
    mut element: AnyElement,
    width: Pixels,
    window: &mut Window,
    cx: &mut App,
) -> Pixels {
    let space = gpui::size(width.into(), gpui::AvailableSpace::MinContent);
    element.layout_as_root(space, window, cx).height
}

/// A part of the message list that records where it is painted, and keeps what is in it from
/// scrolling the list: the list would lay its rows out twice in one frame, which the accessibility
/// tree does not allow. It paints nothing where the list is covered, because the toolkit
/// scrolls to a control only when that is clipped to the view that is told to it.
struct Watched {
    element: AnyElement,
    painted: Painted,
    frame: usize,
    covered: Pixels,
}

impl Element for Watched {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.element.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        (): &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.painted.set(Some((self.frame, bounds)));
        self.element.prepaint(window, cx);
        window.take_autoscroll();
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
        let bounds = without_covered(window.content_mask().bounds, self.covered);
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            self.element.paint(window, cx);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(node: impl Into<Option<NodeId>>, role: Role) -> RowKey {
        RowKey {
            node: node.into(),
            role,
        }
    }

    fn replies(nodes: &[NodeId]) -> Vec<RowKey> {
        nodes
            .iter()
            .map(|&node| row(node, Role::Assistant))
            .collect()
    }

    #[test]
    fn a_summary_put_in_above_takes_no_row_and_moves_those_after_it() {
        let old = [replies(&[1, 2]), vec![row(None, Role::User)], replies(&[8])].concat();
        let new = [
            replies(&[1, 2]),
            vec![row(9, Role::Summary), row(7, Role::User)],
            replies(&[8]),
        ]
        .concat();

        let kept = kept_rows(&old, &new);

        assert_eq!(kept, [Some(0), Some(1), None, Some(2), Some(3)]);
        assert_eq!(splices(old.len(), &kept), [(2..2, 2..3)]);
    }

    #[test]
    fn another_version_takes_the_row_in_its_place_and_what_followed_goes() {
        let (old, new) = (replies(&[1, 2, 3, 4, 5]), replies(&[1, 6, 7]));

        let kept = kept_rows(&old, &new);

        assert_eq!(kept, [Some(0), Some(1), Some(2)]);
        assert_eq!(splices(old.len(), &kept), [(3..5, 3..3)]);
    }

    #[test]
    fn rows_come_and_go_in_several_places_at_once() {
        let (old, new) = (replies(&[1, 2, 3, 4]), replies(&[5, 1, 4, 6, 7]));

        let kept = kept_rows(&old, &new);

        assert_eq!(kept, [None, Some(0), Some(3), None, None]);
        // The second counts from the list the first one leaves: 5, 1, 2, 3, 4.
        assert_eq!(
            splices(old.len(), &kept),
            [(0..0, 0..1), (2..4, 2..2), (3..3, 3..5)]
        );
    }
}
