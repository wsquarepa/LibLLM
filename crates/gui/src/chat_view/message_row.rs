//! Stored message rows and the streaming reply in the chat pane.

use std::cell::Cell;
use std::rc::Rc;

use adamantine_app::message_header::{role_name, sent_label};
use adamantine_core::config::ChatWidth;
use adamantine_core::session::{Role, now_iso8601};
use gpui::{
    AnyElement, App, Bounds, Context, Div, Entity, InteractiveElement as _, IntoElement,
    MouseButton, MouseDownEvent, ParentElement as _, Pixels, Rems, SharedString,
    StatefulInteractiveElement as _, Styled, Window, div, prelude::FluentBuilder as _, px,
    relative, rems,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Textarea;
use gpui_component::text::TextViewState;
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, Selectable as _, Sizable as _, Size, StyledExt as _,
    h_flex, v_flex,
};
use gpui_kit_assets::IconName;

use super::MESSAGE_COLUMN_SELECTOR;
use super::file_rows::FILE_ROW_LABEL;
use super::message_actions::Pill;
use super::summary_row::UNSENT_OPACITY;
use super::{
    ChatMessage, ChatView, DRAFT_BODY_SELECTOR, DRAFT_REASONING_BODY_SELECTOR,
    DRAFT_REASONING_TOGGLE_SELECTOR, DRAFT_SELECTOR, EDITOR_SELECTOR, Editing, MessageHeader,
    UNSAVED_DRAFT_SELECTOR, author_selector, body_selector, covered_name_selector,
    display_rules_badge_selector, header_portrait_selector, message_selector, raw_selector,
    reasoning_body_selector, reasoning_toggle_selector, thought_brain_selector,
    thought_chevron_selector, timestamp_selector, uncovered_badge_selector,
    uncovered_time_selector,
};
use crate::dialog_controls::revealed_on_focus;
use crate::link_reveal::locates_links;
use crate::markdown::read_only_markdown;
use crate::portrait::{MonogramText, rounded_portrait};
use crate::theme;
use crate::theme::type_scale::{
    MESSAGE_BODY_SIZE, MESSAGE_LINE_HEIGHT, SECONDARY_SIZE, THOUGHT_SIZE,
};
use crate::tooltip::tooltipped;

/// The size whose input padding is least: none above and below the text.
const EDITOR_SIZE: Size = Size::XSmall;
const PORTRAIT_WIDTH: Pixels = px(64.);
const PORTRAIT_GAP: Pixels = px(12.);
const HEADER_GAP: Pixels = px(8.);
/// The width of the room every header keeps beside the time for the display rules icon, as wide
/// as its button, so that a rule that first matches moves nothing.
const BADGE_ROOM: Rems = rems(1.25);
/// A longer name ends in an ellipsis.
const NAME_LINES: usize = 2;
/// Room for the widest action pill, that of a reply with three-digit branch numbers.
const PILL_ROOM: Pixels = px(200.);
const COLUMN_GAP: Pixels = px(4.);
const THOUGHT_TOGGLE_GAP: Pixels = px(6.);
const THOUGHT_ICON_SIZE: Pixels = px(14.);
const THINKING_RULE_WIDTH: Pixels = px(2.);
const THINKING_PADDING_X: Pixels = px(12.);
const THINKING_PADDING_Y: Pixels = px(4.);
/// Noto Sans's own line height as a multiple of the text size, which the design frame uses.
const NORMAL_LINE_HEIGHT: f32 = 1.362;
/// The space between the edges of the message lane and what a message draws.
const LANE_PADDING_X: Pixels = px(20.);
/// The column's width below which a share of the pane would make its lines too short to read and
/// its composer too cramped to use: about 60 characters of a message.
const READABLE_WIDTH: Pixels = px(480.);
const LANE_PADDING_TOP: Pixels = px(16.);
const MESSAGE_GAP: Pixels = px(24.);
const ROW_PADDING_X: Pixels = px(4.);
/// The part of the gap between two messages that a row owns under its own text, so that the
/// pointer between two messages is still over the row above.
const ROW_PADDING_BOTTOM: Pixels = px(18.);

/// What of the gap between two messages their focus rings and the padding under a row leave
/// over.
fn row_padding_top() -> Pixels {
    MESSAGE_GAP - ROW_PADDING_BOTTOM - theme::FOCUS_RING_WIDTH * 2.
}

/// Sizes and centers `element` as the message column or the dock under it, in a container as
/// wide as the message list's content: `width`'s share of the chat pane's width less the
/// list's focus ring, so a window resize and the sidebar change it with the pane. A share below
/// [`READABLE_WIDTH`] gives way to that, or to all of a pane that is narrower still.
pub(super) fn centered_column<E: Styled>(element: E, width: ChatWidth) -> E {
    element
        .w(READABLE_WIDTH)
        .max_w_full()
        .min_w(relative(f32::from(width.percent()) / 100.))
        .mx_auto()
}

/// The side padding between the message column's edge and a row in it, such that what the row
/// draws, inside its own focus ring and padding, keeps the lane's padding. The list's own focus
/// ring is outside the column.
pub(super) fn column_padding() -> Pixels {
    LANE_PADDING_X - ROW_PADDING_X - theme::FOCUS_RING_WIDTH
}

/// Places `row`, of the message list, in the message column, with the lane's side padding inside it.
/// The column is made of these per-row wrappers rather than one, so that the list draws each row by
/// itself and scrolls over the whole pane.
pub(super) fn in_column(row: impl IntoElement, width: ChatWidth) -> Div {
    centered_column(
        v_flex()
            .debug_selector(|| MESSAGE_COLUMN_SELECTOR.to_owned())
            .flex_shrink_0()
            .px(column_padding())
            .child(row),
        width,
    )
}

/// What every message row is drawn in: its focus ring, not shown, and its padding.
pub(super) fn row_box(cx: &App) -> Div {
    theme::focus_ring(h_flex(), false, cx)
        .flex_shrink_0()
        .px(ROW_PADDING_X)
        .pt(row_padding_top())
        .pb(ROW_PADDING_BOTTOM)
        .items_start()
        .gap(PORTRAIT_GAP)
}

/// The space over the first row that has what it draws, inside its own focus ring and padding, keep
/// the lane's padding.
pub(super) fn lane_padding_top() -> Pixels {
    LANE_PADDING_TOP - row_padding_top() - theme::FOCUS_RING_WIDTH * 2.
}

/// `text` with each run of whitespace, line breaks included, as one space.
pub(super) fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Holds a text field of a row, where a right-click belongs to the text and opens no row menu.
fn text_field_area() -> Div {
    div().on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
}

/// The portrait of an author, which opens their whole picture when there is one: a button with
/// a tab stop of its own. Its focus ring lies in a margin that cancels it, so that the tile
/// takes the same room with and without a picture.
fn portrait_tile(
    index: usize,
    header: &MessageHeader,
    view: &ChatView,
    cx: &Context<ChatView>,
) -> AnyElement {
    let portrait = div()
        .flex_shrink_0()
        .debug_selector(|| header_portrait_selector(index))
        .child(rounded_portrait(
            &header.name,
            header.picture.clone(),
            PORTRAIT_WIDTH,
            cx.theme().radius_lg,
            MonogramText::scaled(PORTRAIT_WIDTH),
        ));
    let Some(row) = header.picture.as_ref().and(view.open.rows.get(index)) else {
        return portrait.into_any_element();
    };
    let ring = div()
        .id(("chat-portrait", index))
        .role(gpui::Role::Button)
        .aria_label(format!("View the portrait of {}", header.name))
        .cursor_pointer()
        .track_focus(&row.portrait)
        .flex_shrink_0()
        .m(-theme::FOCUS_RING_WIDTH)
        .rounded(cx.theme().radius_lg);
    let ring = theme::focus_ring(ring, false, cx)
        .focus_visible(|style| theme::focus_ring(style, true, cx))
        .on_click(cx.listener(move |view, _, window, cx| {
            view.open_portrait_viewer(index, window, cx);
        }))
        .child(portrait);
    revealed_on_focus(ring).into_any_element()
}

/// What the user's row leaves free on its left. Their text hangs from the right, so it and the
/// chips of their files stay clear of the column where the replies' portraits stand.
fn users_indent() -> Pixels {
    PORTRAIT_WIDTH + PORTRAIT_GAP
}

/// What the shown action pill lies over in a row's header, as the row was last laid out. The pill
/// floats over the header, so what it would half cover gives way to it and nothing moves: the time
/// and the display rules icon are not drawn, and the name ends before the pill.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Covered {
    /// The width left to the name, where the pill reaches it.
    name_room: Option<Pixels>,
    time: bool,
    badge: bool,
}

impl Covered {
    /// `mirrored` for the user's row, whose header ends at the right and has its pill at the left.
    fn of(
        name: Bounds<Pixels>,
        [time, badge]: [Bounds<Pixels>; 2],
        pill: Bounds<Pixels>,
        mirrored: bool,
    ) -> Self {
        let name_room = name.intersects(&pill).then(|| {
            let room = if mirrored {
                name.right() - pill.right()
            } else {
                pill.left() - name.left()
            };
            (room - HEADER_GAP).max(px(0.))
        });
        Self {
            name_room,
            time: time.intersects(&pill),
            badge: badge.intersects(&pill),
        }
    }
}

/// Where the parts of a header that the pill can reach were last laid out.
#[derive(Default)]
struct HeaderPlaces {
    name: Cell<Option<Bounds<Pixels>>>,
    /// The time, then the room of the display rules icon.
    beside_name: Cell<Option<[Bounds<Pixels>; 2]>>,
}

impl HeaderPlaces {
    fn covered_by(&self, pill: Bounds<Pixels>, mirrored: bool) -> Option<Covered> {
        let (name, beside_name) = (self.name.get()?, self.beside_name.get()?);
        Some(Covered::of(name, beside_name, pill, mirrored))
    }
}

/// How a header gives way to the pill: what is `covered` now, and where to record its `places`.
struct HeaderFit {
    covered: Covered,
    places: Rc<HeaderPlaces>,
}

/// The name with the timestamp and the display rules `badge` beside it, then the chips of the
/// message's files. What does not fit beside the name goes under it. The user's own header is the
/// mirror image, ending at the right.
fn header_line(
    index: usize,
    role: Role,
    header: MessageHeader,
    badge: Option<gpui::Stateful<Div>>,
    chips: Option<Div>,
    fit: HeaderFit,
    cx: &App,
) -> Div {
    let MessageHeader {
        name,
        sent_at,
        name_colour,
        ..
    } = header;
    let HeaderFit { covered, places } = fit;
    let users = role == Role::User;
    let mirrored = |line: Div| line.when(users, |line| line.flex_row_reverse());
    let indent = if users { users_indent() } else { px(0.) };
    let badge = badge.map(|badge| {
        let badge = div().child(badge).map(|shown| {
            if covered.badge {
                shown.opacity(0.)
            } else {
                shown.debug_selector(|| uncovered_badge_selector(index))
            }
        });
        // Its button is a little higher than the time's line, which it must not make higher.
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .child(badge)
    });
    let time = div()
        .debug_selector(|| timestamp_selector(index))
        .text_size(SECONDARY_SIZE)
        .text_color(cx.theme().muted_foreground)
        // A reply has no time before it has ended, and keeps the room of one.
        .when(sent_at.is_none(), Styled::invisible)
        .child(
            div()
                .map(|time| {
                    if covered.time {
                        time.opacity(0.)
                    } else {
                        time.debug_selector(|| uncovered_time_selector(index))
                    }
                })
                .child(sent_at.unwrap_or_else(|| sent_label(&now_iso8601()))),
        );
    let places_beside = places.clone();
    // A rule can first match while a reply streams, so a header keeps the icon's room. One with
    // chips does not: only a sent message has files, and the room would part them from the time.
    let keeps_badge_room = badge.is_some() || chips.is_none();
    // One piece, so that the icon stays beside the time.
    let beside_name = mirrored(h_flex())
        .on_children_prepainted(move |bounds, _, _| {
            if let [time, rest @ ..] = bounds.as_slice() {
                let badge = rest.first().unwrap_or(time);
                places_beside.beside_name.set(Some([*time, *badge]));
            }
        })
        .items_baseline()
        .flex_shrink_0()
        .gap(HEADER_GAP)
        .child(time)
        // Text of the name's size, so that the room is the name's line and the icon in it is
        // centred on that.
        .when(keeps_badge_room, |beside| {
            beside.child(
                div()
                    .relative()
                    .w(BADGE_ROOM)
                    .text_size(cx.theme().font_size)
                    .child("\u{a0}")
                    .children(badge),
            )
        });
    h_flex()
        .on_children_prepainted(move |bounds, _, _| {
            places.name.set(bounds.first().copied());
        })
        .flex_wrap()
        .items_baseline()
        .gap_x(HEADER_GAP)
        // Puts what is under the name clear of the action pill, which is as high as a line.
        .gap_y_px()
        .map(mirrored)
        .child(
            div()
                .relative()
                .max_w_full()
                .min_w_0()
                .debug_selector(|| author_selector(index))
                .text_size(cx.theme().font_size)
                .font_semibold()
                .when_some(name_colour, |name, colour| name.text_color(colour))
                // The whole name stays laid out under its shortened form, so that the header
                // keeps its size.
                .child(
                    div()
                        .line_clamp(NAME_LINES)
                        .text_ellipsis()
                        .when(covered.name_room.is_some(), |whole| whole.opacity(0.))
                        .child(name.clone()),
                )
                .when_some(covered.name_room, |header, room| {
                    header.child(
                        div()
                            .debug_selector(|| covered_name_selector(index))
                            .absolute()
                            .top_0()
                            .map(|cut| if users { cut.right_0() } else { cut.left_0() })
                            .w(room)
                            .truncate()
                            .child(name),
                    )
                }),
        )
        .child(beside_name)
        .when_some(chips, |line, chips| {
            line.child(
                mirrored(h_flex())
                    .self_center()
                    .max_w_full()
                    .pl(indent)
                    .child(
                        chips
                            .flex_shrink_0()
                            .max_w_full()
                            .when(users, Styled::justify_end),
                    )
                    // Keeps them out from under the action pill, on a line of their own if need
                    // be, where this gives way. The indent is part of that room.
                    .child(div().w(PILL_ROOM - indent)),
            )
        })
}

/// What the toggle over the reasoning of row `index` shows: a brain, `label` and a chevron that
/// points to where the reasoning is or would be.
fn thought_toggle_face(index: usize, label: String, open: bool, cx: &App) -> Div {
    let icon = |name: IconName, selector: String| {
        div()
            .flex_shrink_0()
            .debug_selector(|| selector)
            .child(Icon::new(name).with_size(THOUGHT_ICON_SIZE))
    };
    let chevron = if open {
        IconName::ChevronUp
    } else {
        IconName::ChevronDown
    };
    h_flex()
        .gap(THOUGHT_TOGGLE_GAP)
        .line_height(relative(NORMAL_LINE_HEIGHT))
        .text_size(THOUGHT_SIZE)
        .text_color(cx.theme().muted_foreground)
        .child(icon(IconName::Brain, thought_brain_selector(index)))
        .child(label)
        .child(icon(chevron, thought_chevron_selector(index, open)))
}

/// Where a message's rendered text goes in its column.
#[derive(Clone, Copy)]
enum TextPlacement {
    /// Across the whole column.
    Start,
    /// A block as wide as its longest line, against the right edge. The lines in it stay
    /// aligned left because GPUI looks up the character under the pointer without the text
    /// alignment, so links and selection would miss any line that alignment had moved.
    End,
}

impl TextPlacement {
    /// Where the text of a message of `role` goes, by whether it `has_table`.
    fn of(role: Role, has_table: bool) -> Self {
        match role {
            // A table has no width of its own to take and would be squeezed to its narrowest
            // columns, so it keeps the whole column.
            Role::User if !has_table => Self::End,
            Role::User | Role::Assistant | Role::System | Role::Summary => Self::Start,
        }
    }
}

/// The part of a message's column that its text has to itself, by `placement`.
fn text_slot(placement: TextPlacement) -> Div {
    let slot = div().flex().flex_col();
    match placement {
        TextPlacement::Start => slot,
        TextPlacement::End => slot.self_end().max_w_full(),
    }
}

/// The box of a message's rendered text, pulled out by the focus outline the markdown reserves
/// around itself so that the text lines up with the header. The pull is on its own box inside
/// the slot: on the slot itself it would not widen a slot that takes the width of its text, and
/// that text would wrap short of the column.
fn text_box() -> Div {
    div()
        .m(-theme::FOCUS_RING_WIDTH)
        .text_size(MESSAGE_BODY_SIZE)
        .line_height(MESSAGE_LINE_HEIGHT)
}

/// Sets a message's text, drawn as `markdown`, in its column. `selector` names the box around it.
fn message_text(
    placement: TextPlacement,
    selector: String,
    text: &Entity<TextViewState>,
    markdown: impl IntoElement,
) -> Div {
    let text_box = locates_links(text_box(), text);
    text_slot(placement).child(text_box.debug_selector(|| selector).child(markdown))
}

/// The editor of a Summary, Assistant or System row, set where the row's text was and in its
/// size and line height, so that opening it moves nothing. The editor's own padding is
/// cancelled by a margin on the same sides, and it has no border or background.
fn row_editor(editing: &Editing, role: Role) -> AnyElement {
    let label = if role == Role::Summary {
        "Edit summary"
    } else {
        "Edit message"
    };
    text_field_area()
        .mx(-EDITOR_SIZE.input_px())
        .debug_selector(|| EDITOR_SELECTOR.to_owned())
        .child(
            Textarea::new(&editing.state)
                .appearance(false)
                .with_size(EDITOR_SIZE)
                .text_size(MESSAGE_BODY_SIZE)
                .line_height(MESSAGE_LINE_HEIGHT)
                .aria_label(label)
                .readonly(editing.is_saving()),
        )
        .into_any_element()
}

/// What a screen reader announces for a row of `role` whose header is `header`.
fn announced(role: Role, header: Option<&MessageHeader>) -> Option<String> {
    match role {
        Role::Summary => Some(role_name(role).to_owned()),
        Role::System => Some(format!("{} message", role_name(role))),
        Role::User | Role::Assistant => {
            header.map(|header| format!("{} message by {}", role_name(role), header.name))
        }
    }
}

impl ChatView {
    /// What a screen reader announces for row `index`: "Summary", "Attachments",
    /// "System message", or the role and author of any other message, the reply streaming in after
    /// the last message included. A row that is none of these has no label.
    pub fn row_label(&self, index: usize, cx: &App) -> Option<String> {
        let role = match self.messages().get(index) {
            Some(message) if message.is_file_row() => return Some(FILE_ROW_LABEL.to_owned()),
            Some(message) => message.role,
            None if self.open.turn.draft().is_some() && index == self.messages().len() => {
                Role::Assistant
            }
            None => return None,
        };
        announced(role, self.message_header(index, cx).as_ref())
    }

    /// What every message row is, stored or still streaming: an article that takes the keyboard
    /// focus and notices the pointer, with its author's portrait beside a column of the header
    /// and `parts`. The action `pill` floats over the far end of the header, or of the label of a
    /// Summary or a "File" row, which have no author, so that its buttons can come and go without
    /// moving anything. The user's own row is the mirror image. A reply has the same element id in
    /// both states, so a button focused while it streams stays focused once it is stored.
    fn row_frame(
        &self,
        index: usize,
        role: Role,
        selector: String,
        parts: Vec<AnyElement>,
        pill: Option<Pill>,
        cx: &Context<Self>,
    ) -> gpui::Stateful<Div> {
        let label = self.row_label(index, cx);
        let message = self.messages().get(index);
        let file_row = message.is_some_and(ChatMessage::is_file_row);
        let files = message
            .filter(|_| !file_row)
            .map_or(&[][..], |message| &message.attachments);
        // A Summary and a "File" row name themselves in their own label line and have no author.
        let header = (role != Role::Summary && !file_row)
            .then(|| self.message_header(index, cx))
            .flatten();
        let chips = (!files.is_empty()).then(|| self.file_chips(index, files, cx));
        let portrait = header.clone();
        let heading = match role {
            Role::Summary => Some(Self::summary_heading(cx)),
            _ if file_row => Some(Self::file_row_heading(cx)),
            _ => None,
        };
        let mirrored = role == Role::User;
        let measured = self.open.rows[index].covered;
        let pill_shown = pill.as_ref().is_some_and(|pill| pill.shown);
        let places = Rc::<HeaderPlaces>::default();
        // Only a header can be half covered, and only by a pill.
        let watched = (header.is_some() && pill.is_some()).then(|| places.clone());
        let head = match header {
            Some(header) => {
                let covered = if pill_shown {
                    measured
                } else {
                    Covered::default()
                };
                // A button that is not drawn takes no focus; the pill's own does its job.
                let badge = self.display_rules_badge(index, covered.badge, cx);
                let fit = HeaderFit { covered, places };
                Some(header_line(index, role, header, badge, chips, fit, cx))
            }
            None => heading,
        };
        let node = message.and_then(|message| message.node_id);
        let edited = node.is_some() && node == self.edited_node();
        let pill = pill.map(|pill| {
            let pill = pill.element.absolute().top_0();
            if mirrored {
                pill.left_0()
            } else {
                pill.right_0()
            }
        });
        row_box(cx)
            .id(("chat-message", index))
            .role(gpui::Role::Article)
            // Only the rows in view are in the accessibility tree.
            .aria_position_in_set(index + 1)
            .aria_size_of_set(self.row_count())
            .when_some(label, |row, label| row.aria_label(label))
            .when(index < self.open.unsent, |row| row.opacity(UNSENT_OPACITY))
            .track_focus(&self.open.rows[index].focus)
            .focus_visible(|style| theme::focus_ring(style, true, cx))
            .rounded(cx.theme().radius)
            .when(edited, |row| row.bg(cx.theme().accent))
            .when(mirrored, |row| row.flex_row_reverse())
            .on_hover(cx.listener(move |view, hovered: &bool, _, cx| {
                view.hover_row(index, *hovered, cx);
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |view, event: &MouseDownEvent, window, cx| {
                    // Stopping here also keeps the row's own mouse-down focus from taking the
                    // focus back from the menu, so the row is focused first, by hand.
                    cx.stop_propagation();
                    // A right-click can reach the previous frame's listeners after a session
                    // switch cleared the rows, so a row that is gone is ignored.
                    let Some(row) = view.open.rows.get(index) else {
                        return;
                    };
                    window.focus(&row.focus, cx);
                    view.open_message_menu(index, event.position, window, cx);
                }),
            )
            .debug_selector(move || selector)
            .when_some(portrait.as_ref(), |row, header| {
                row.child(portrait_tile(index, header, self, cx))
            })
            .child(
                v_flex()
                    .when_some(watched, |column, places| {
                        let view = cx.entity().downgrade();
                        column.on_children_prepainted(move |bounds, window, cx| {
                            // The head, then the pill over it.
                            let [_, pill, ..] = bounds[..] else {
                                return;
                            };
                            let Some(covered) = places.covered_by(pill, mirrored) else {
                                return;
                            };
                            if covered != measured {
                                let view = view.clone();
                                window.defer(cx, move |_, cx| {
                                    // A chat view that is gone has no row to draw again.
                                    view.update(cx, |view, cx| {
                                        view.set_covered(index, covered, cx)
                                    })
                                    .ok();
                                });
                            }
                        })
                    })
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .line_height(relative(NORMAL_LINE_HEIGHT))
                    .gap(COLUMN_GAP)
                    .children(head)
                    // Ahead of the parts, as its buttons are in the Tab order.
                    .children(pill)
                    .child(
                        v_flex()
                            .gap(COLUMN_GAP)
                            .when(mirrored, |text| text.pl(users_indent()))
                            .children(parts),
                    ),
            )
    }

    fn set_covered(&mut self, index: usize, covered: Covered, cx: &mut Context<Self>) {
        if let Some(row) = self.open.rows.get_mut(index)
            && row.covered != covered
        {
            row.covered = covered;
            cx.notify();
        }
    }

    /// The icon of a row that display rules change, out of the Tab order while the pill has it
    /// `covered`.
    fn display_rules_badge(
        &self,
        index: usize,
        covered: bool,
        cx: &Context<Self>,
    ) -> Option<gpui::Stateful<Div>> {
        let (rules, stored) = match self.messages().get(index) {
            Some(message) => (&message.matched_display_rules, message.node_id.is_some()),
            None => (&self.shown_draft(index)?.matched_display_rules, false),
        };
        if rules.is_empty() {
            return None;
        }

        let label = SharedString::from(format!("Changed by display rules: {}", rules.join(", ")));
        let raw = self.raw_state(index).is_some();
        let button = Button::new(("chat-display-rules", index))
            .icon(IconName::Regex)
            .ghost()
            .xsmall()
            .accessibility_label(label.clone())
            .tab_stop(!covered)
            .selected(raw)
            .toggled(raw)
            // It toggles the stored text, and there is none yet while the reply streams.
            .disabled(!stored)
            .on_click(cx.listener(move |view, _, window, cx| view.toggle_raw(index, window, cx)));
        Some(tooltipped(display_rules_badge_selector(index), Some(label), button).flex_shrink_0())
    }

    pub(super) fn stored_row(
        &self,
        index: usize,
        message: &ChatMessage,
        window: &Window,
        cx: &Context<Self>,
    ) -> gpui::Stateful<Div> {
        let body = self.open.rows[index].body.as_ref();
        let reasoning_open = self.is_reasoning_open(index);
        let editing_here = self
            .open
            .editing
            .as_ref()
            .filter(|editing| message.node_id == Some(editing.node_id));
        let shown: Vec<AnyElement> = match editing_here {
            Some(editing) => vec![row_editor(editing, message.role)],
            None => match self.raw_state(index) {
                Some(raw) => vec![
                    text_field_area()
                        .debug_selector(|| raw_selector(index))
                        .font_family(cx.theme().mono_font_family.clone())
                        .child(
                            Textarea::new(raw)
                                .aria_label("Stored message text")
                                .readonly(true),
                        )
                        .into_any_element(),
                ],
                None if message.role == Role::Summary => {
                    self.summary_parts(index, &message.text, cx)
                }
                None if message.is_file_row() => {
                    self.file_row_parts(index, &message.attachments, cx)
                }
                None => body
                    .map(|body| {
                        message_text(
                            TextPlacement::of(message.role, body.has_table),
                            body_selector(index),
                            &body.state,
                            read_only_markdown(
                                &body.state,
                                self.code_block_header(index, window, cx),
                                window,
                                cx,
                            ),
                        )
                        .into_any_element()
                    })
                    .into_iter()
                    .collect(),
            },
        };
        let mut parts = message
            .reasoning
            .clone()
            .map_or_else(Vec::new, |reasoning| {
                Self::reasoning_parts(
                    index,
                    self.reasoning_label(index).unwrap_or_default(),
                    reasoning,
                    reasoning_open,
                    (
                        reasoning_toggle_selector(index),
                        reasoning_body_selector(index),
                    ),
                    move |view, _, cx| view.toggle_reasoning(index, cx),
                    cx,
                )
            });
        parts.extend(shown);
        if message.role == Role::Summary
            && let Some(failure) = self.summary_failure_part(index)
        {
            parts.push(failure);
        }
        let row = self.row_frame(
            index,
            message.role,
            message_selector(index),
            parts,
            self.action_pill(index, window, cx),
            cx,
        );
        self.with_message_keys(row, index, window, cx)
    }

    /// The reasoning of row `index`: a toggle reading `label`, and under it `text` while
    /// `open`. `toggle` runs when the toggle is clicked.
    fn reasoning_parts(
        index: usize,
        label: String,
        text: String,
        open: bool,
        selectors: (String, String),
        toggle: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let (toggle_selector, body_selector) = selectors;
        let muted = cx.theme().muted_foreground;
        let button = Button::new(("chat-reasoning", index))
            .ghost()
            .h_auto()
            .p_0()
            .accessibility_label(label.clone())
            .aria_expanded(open)
            .on_click(cx.listener(move |view, _, window, cx| toggle(view, window, cx)))
            .child(thought_toggle_face(index, label, open, cx));
        let toggle = div()
            .self_start()
            .debug_selector(|| toggle_selector)
            .child(button)
            .into_any_element();
        let thinking = open.then(|| {
            div()
                .debug_selector(|| body_selector)
                .border_l(THINKING_RULE_WIDTH)
                .border_color(cx.theme().border)
                .px(THINKING_PADDING_X)
                .py(THINKING_PADDING_Y)
                .text_size(THOUGHT_SIZE)
                .text_color(muted)
                .child(text)
                .into_any_element()
        });
        [toggle].into_iter().chain(thinking).collect()
    }

    /// The reply streaming in, or the one that arrived but could not be stored, marked so.
    pub(super) fn streaming_row(
        &self,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<gpui::Stateful<Div>> {
        let index = self.messages().len();
        let draft = self.open.turn.draft()?;
        let reasoning = draft
            .shown
            .as_ref()
            .and_then(|shown| shown.reasoning.clone());
        let mut parts = reasoning.map_or_else(Vec::new, |reasoning| {
            Self::reasoning_parts(
                index,
                draft.thought.label(),
                reasoning,
                draft.reasoning_open.unwrap_or(self.show_thinking),
                (
                    DRAFT_REASONING_TOGGLE_SELECTOR.to_owned(),
                    DRAFT_REASONING_BODY_SELECTOR.to_owned(),
                ),
                |view, _, cx| view.toggle_draft_reasoning(cx),
                cx,
            )
        });
        parts.extend(self.open.rows[index].body.as_ref().map(|body| {
            message_text(
                TextPlacement::Start,
                DRAFT_BODY_SELECTOR.to_owned(),
                &body.state,
                read_only_markdown(
                    &body.state,
                    self.code_block_header(index, window, cx),
                    window,
                    cx,
                ),
            )
            .into_any_element()
        }));
        if self.is_draft_unsaved() {
            parts.push(
                div()
                    .debug_selector(|| UNSAVED_DRAFT_SELECTOR.to_owned())
                    .text_size(SECONDARY_SIZE)
                    .text_color(cx.theme().danger)
                    .child("Not saved")
                    .into_any_element(),
            );
        }
        let row = self.row_frame(
            index,
            Role::Assistant,
            DRAFT_SELECTOR.to_owned(),
            parts,
            self.action_pill(index, window, cx),
            cx,
        );
        Some(self.with_message_keys(row, index, window, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A headless click cannot show where a line was drawn, because GPUI looks positions up
    /// without the alignment, so the alignment itself is what is checked.
    #[test]
    fn message_text_is_never_moved_from_where_gpui_looks_for_it() {
        let slots = [TextPlacement::Start, TextPlacement::End].map(text_slot);

        for mut part in slots.into_iter().chain([text_box()]) {
            assert_eq!(part.style().text.text_align, None);
        }
    }

    #[test]
    fn a_name_the_pill_reaches_is_left_the_width_up_to_the_pill_on_either_side() {
        let bounds = |x: f32, width: f32| {
            Bounds::new(gpui::point(px(x), px(0.)), gpui::size(px(width), px(20.)))
        };
        // A reply's header starts at the left and its pill ends at the right.
        let reply = Covered::of(
            bounds(0., 150.),
            [bounds(158., 40.), bounds(206., 20.)],
            bounds(100., 100.),
            false,
        );
        assert_eq!(reply.name_room, Some(px(100.) - HEADER_GAP));
        assert!(reply.time);
        assert!(!reply.badge);
        // The user's is the mirror image.
        let users = Covered::of(
            bounds(50., 150.),
            [bounds(30., 40.), bounds(2., 20.)],
            bounds(0., 100.),
            true,
        );
        assert_eq!(users.name_room, Some(px(100.) - HEADER_GAP));
        assert!(users.time && users.badge);

        let short = Covered::of(
            bounds(0., 30.),
            [bounds(38., 40.), bounds(86., 10.)],
            bounds(100., 100.),
            false,
        );
        assert_eq!(short, Covered::default());
    }
}
