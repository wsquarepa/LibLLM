//! Stored message rows and the streaming reply in the chat pane.

use adamantine_app::message_header::role_name;
use adamantine_core::config::ChatWidth;
use adamantine_core::session::Role;
use gpui::{
    AnyElement, App, Context, Div, InteractiveElement as _, IntoElement, MouseButton,
    MouseDownEvent, ParentElement as _, Pixels, SharedString, StatefulInteractiveElement as _,
    Styled, Window, div, prelude::FluentBuilder as _, px, relative,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Textarea;
use gpui_component::text::TextView;
use gpui_component::tooltip::Tooltip;
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, Selectable as _, Sizable as _, StyledExt as _,
    h_flex, v_flex,
};
use gpui_kit_assets::IconName;

use super::MESSAGE_COLUMN_SELECTOR;
use super::file_rows::FILE_ROW_LABEL;
use super::summary_row::UNSENT_OPACITY;
use super::{
    CHAT_ERROR_SELECTOR, ChatMessage, ChatView, DRAFT_BODY_SELECTOR, DRAFT_REASONING_BODY_SELECTOR,
    DRAFT_REASONING_TOGGLE_SELECTOR, DRAFT_SELECTOR, EDIT_SAVE_SELECTOR, EDITOR_SELECTOR,
    MessageHeader, RETRY_SELECTOR, RowBody, SAVE_UNSAVED_SELECTOR, UNSAVED_DRAFT_SELECTOR,
    author_selector, body_selector, display_rules_badge_selector, header_portrait_selector,
    message_selector, raw_selector, reasoning_body_selector, reasoning_toggle_selector,
    thought_brain_selector, thought_chevron_selector, timestamp_selector,
};
use crate::markdown::{literal_markdown, read_only_markdown};
use crate::panes::CHAT_MIN_WIDTH;
use crate::portrait::{MonogramText, rounded_portrait};
use crate::theme;
use crate::theme::type_scale::{MESSAGE_BODY_SIZE, SECONDARY_SIZE, THOUGHT_SIZE};
use crate::tooltip::tooltipped;

const PORTRAIT_WIDTH: Pixels = px(64.);
const PORTRAIT_GAP: Pixels = px(12.);
const HEADER_GAP: Pixels = px(8.);
const COLUMN_GAP: Pixels = px(4.);
const THOUGHT_TOGGLE_GAP: Pixels = px(6.);
const THOUGHT_ICON_SIZE: Pixels = px(14.);
const THINKING_RULE_WIDTH: Pixels = px(2.);
const THINKING_PADDING_X: Pixels = px(12.);
const THINKING_PADDING_Y: Pixels = px(4.);
const FAILURE_GAP: Pixels = px(8.);
/// Noto Sans's own line height as a multiple of the text size, which the design frame uses.
const NORMAL_LINE_HEIGHT: f32 = 1.362;
/// The space between the edges of the message lane and what a message draws.
const LANE_PADDING_X: Pixels = px(20.);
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
/// list's focus ring, so a window resize and the sidebar change it with the pane. Never
/// narrower than the narrowest pane the layout allows, or the composer and its chips would be
/// too cramped to use.
pub(super) fn centered_column<E: Styled>(element: E, width: ChatWidth) -> E {
    element
        .w(relative(f32::from(width.percent()) / 100.))
        .min_w(px(CHAT_MIN_WIDTH) - theme::FOCUS_RING_WIDTH * 2.)
        .mx_auto()
}

/// The side padding between the message column's edge and a row in it, such that what the row
/// draws, inside its own focus ring and padding, keeps the lane's padding. The list's own focus
/// ring is outside the column.
pub(super) fn column_padding() -> Pixels {
    LANE_PADDING_X - ROW_PADDING_X - theme::FOCUS_RING_WIDTH
}

/// Places `row`, one child of the message list, in the message column, with the lane's side
/// padding inside it. The column is made of these per-row wrappers rather than one, so that the list
/// stays the direct parent of the rows it scrolls to and scrolls over the whole pane.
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

/// Pads the top and bottom of the message list so that what its rows draw, inside their own
/// focus rings and padding, keeps the lane's padding.
pub(super) fn lane_padding<E: Styled>(list: E) -> E {
    list.pt(LANE_PADDING_TOP - row_padding_top() - theme::FOCUS_RING_WIDTH * 2.)
        // GPUI leaves a scroll box's border, here the list's focus ring, out of how far it
        // scrolls. This much padding under the last row keeps its end in reach.
        .pb(theme::FOCUS_RING_WIDTH * 2.)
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
    let Some(focus) = header.picture.as_ref().and(view.portrait_focus.get(index)) else {
        return portrait.into_any_element();
    };
    let ring = div()
        .id(("chat-portrait", index))
        .role(gpui::Role::Button)
        .aria_label(format!("View the portrait of {}", header.name))
        .cursor_pointer()
        .track_focus(focus)
        .flex_shrink_0()
        .m(-theme::FOCUS_RING_WIDTH)
        .rounded(cx.theme().radius_lg);
    theme::focus_ring(ring, false, cx)
        .focus(|style| theme::focus_ring(style, true, cx))
        .on_click(cx.listener(move |view, _, window, cx| {
            view.open_portrait_viewer(index, window, cx);
        }))
        .child(portrait)
        .into_any_element()
}

/// What fills the free width of a line up to the action `pill` at its far end.
fn pushed_to_the_end(line: Div, pill: Option<Div>) -> Div {
    line.when_some(pill, |line, pill| {
        line.child(div().flex_1()).child(pill.self_center())
    })
}

/// The label line of a row with no author, a Summary or a "File" row: its `label`, and the
/// action `pill` at the far end.
fn label_line(label: Div, pill: Option<Div>) -> Div {
    pushed_to_the_end(h_flex().gap(HEADER_GAP).child(label), pill)
}

/// The name with the timestamp beside it, then the display rules `badge` and the chips of the
/// message's files, and the action `pill` at the far end. The user's own header is the mirror
/// image, ending at the right with its pill at the left.
fn header_line(
    index: usize,
    role: Role,
    header: MessageHeader,
    badge: Option<gpui::Stateful<Div>>,
    chips: Option<Div>,
    pill: Option<Div>,
    cx: &App,
) -> Div {
    let MessageHeader { name, sent_at, .. } = header;
    let line = h_flex()
        .items_baseline()
        .gap(HEADER_GAP)
        .when(role == Role::User, |line| line.flex_row_reverse())
        .child(
            div()
                .min_w_0()
                .debug_selector(|| author_selector(index))
                .text_size(cx.theme().font_size)
                .font_semibold()
                .child(name),
        )
        .when_some(sent_at, |line, sent_at| {
            line.child(
                div()
                    .flex_shrink_0()
                    .debug_selector(|| timestamp_selector(index))
                    .text_size(SECONDARY_SIZE)
                    .text_color(cx.theme().muted_foreground)
                    .child(sent_at),
            )
        })
        .when_some(badge, |line, badge| line.child(badge))
        .when_some(chips, |line, chips| line.child(chips));
    pushed_to_the_end(line, pill)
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
}

/// Sets a message's rendered `markdown` in its column. `selector` names the box around it.
fn message_text(placement: TextPlacement, selector: String, markdown: impl IntoElement) -> Div {
    text_slot(placement).child(text_box().debug_selector(|| selector).child(markdown))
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
    /// What a screen reader announces for row `index`: "Summary", "File", "System message", or
    /// the role and author of any other message, the reply streaming in after the last message
    /// included. A row that is none of these has no label.
    pub fn row_label(&self, index: usize, cx: &App) -> Option<String> {
        let role = match self.messages().get(index) {
            Some(message) if message.is_file_row() => return Some(FILE_ROW_LABEL.to_owned()),
            Some(message) => message.role,
            None if self.draft.is_some() && index == self.messages().len() => Role::Assistant,
            None => return None,
        };
        announced(role, self.message_header(index, cx).as_ref())
    }

    /// What every message row is, stored or still streaming: an article that takes the keyboard
    /// focus and notices the pointer, with its author's portrait beside a column of the header
    /// and `parts`. The header ends in the action `pill`, and so does the label of a Summary or a
    /// "File" row, which have no author. The user's own row is the mirror image. A reply has the same
    /// element id in both states, so a button focused while it streams stays focused once it is
    /// stored.
    fn row_frame(
        &self,
        index: usize,
        role: Role,
        selector: String,
        parts: Vec<AnyElement>,
        pill: Option<Div>,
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
            Role::Summary => Some(self.summary_heading(index, cx)),
            _ if file_row => Some(Self::file_row_heading(cx)),
            _ => None,
        };
        let head = match header {
            Some(header) => Some(header_line(
                index,
                role,
                header,
                self.display_rules_badge(index, cx),
                chips,
                pill,
                cx,
            )),
            None => heading.map(|heading| label_line(heading, pill)),
        };
        let mirrored = role == Role::User;
        h_flex()
            .id(("chat-message", index))
            .flex_shrink_0()
            .role(gpui::Role::Article)
            .when_some(label, |row, label| row.aria_label(label))
            .when(index < self.unsent_count(), |row| {
                row.opacity(UNSENT_OPACITY)
            })
            .track_focus(&self.message_focus[index])
            .map(|element| theme::focus_ring(element, false, cx))
            .focus_visible(|style| theme::focus_ring(style, true, cx))
            .rounded(cx.theme().radius)
            .px(ROW_PADDING_X)
            .pt(row_padding_top())
            .pb(ROW_PADDING_BOTTOM)
            .items_start()
            .gap(PORTRAIT_GAP)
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
                    let Some(focus) = view.message_focus.get(index) else {
                        return;
                    };
                    window.focus(focus, cx);
                    view.open_message_menu(index, event.position, window, cx);
                }),
            )
            .debug_selector(move || selector)
            .when_some(portrait.as_ref(), |row, header| {
                row.child(portrait_tile(index, header, self, cx))
            })
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    // The user's text hangs from the right, so it stays clear of the column
                    // where the replies' portraits stand.
                    .when(mirrored, |column| column.pl(PORTRAIT_WIDTH + PORTRAIT_GAP))
                    .line_height(relative(NORMAL_LINE_HEIGHT))
                    .child(
                        v_flex()
                            .gap(COLUMN_GAP)
                            .when_some(head, |content, head| content.child(head))
                            .children(parts),
                    ),
            )
    }

    fn display_rules_badge(&self, index: usize, cx: &Context<Self>) -> Option<gpui::Stateful<Div>> {
        let message = self.messages().get(index)?;
        message.node_id?;
        if message.matched_display_rules.is_empty() {
            return None;
        }

        let label = SharedString::from(format!(
            "Changed by display rules: {}",
            message.matched_display_rules.join(", ")
        ));
        let raw = self.raw_state(index).is_some();
        let button = Button::new(("chat-display-rules", index))
            .icon(IconName::Regex)
            .ghost()
            .xsmall()
            .accessibility_label(label.clone())
            .selected(raw)
            .toggled(raw)
            .on_click(cx.listener(move |view, _, window, cx| view.toggle_raw(index, window, cx)));
        Some(tooltipped(display_rules_badge_selector(index), Some(label), button).flex_shrink_0())
    }

    pub(super) fn stored_row(
        &self,
        index: usize,
        message: &ChatMessage,
        body: &RowBody,
        window: &Window,
        cx: &Context<Self>,
    ) -> gpui::Stateful<Div> {
        let reasoning_open = self.is_reasoning_open(index);
        let editing_here = self
            .editing
            .as_ref()
            .filter(|editing| message.node_id == Some(editing.node_id));
        let shown: Vec<AnyElement> = match editing_here {
            Some(editing) => vec![
                text_field_area()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().debug_selector(|| EDITOR_SELECTOR.to_owned()).child(
                        Textarea::new(&editing.state).aria_label(
                            if message.role == Role::Summary {
                                "Edit summary"
                            } else {
                                "Edit message"
                            },
                        ),
                    ))
                    .child(
                        h_flex()
                            .gap_1()
                            .child(
                                div()
                                    .debug_selector(|| EDIT_SAVE_SELECTOR.to_owned())
                                    .child(
                                        Button::new(("chat-edit-save", index))
                                            .label("Save")
                                            .xsmall()
                                            .disabled(
                                                message.role == Role::Summary
                                                    && !self.can_condense(),
                                            )
                                            .on_click(cx.listener(|view, _, window, cx| {
                                                view.commit_edit(window, cx);
                                            })),
                                    ),
                            )
                            .when(message.role == Role::Summary, |buttons| {
                                buttons.child(Self::summary_cancel_button(index, cx))
                            }),
                    )
                    .into_any_element(),
            ],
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
                None => vec![
                    message_text(
                        TextPlacement::of(message.role, body.has_table),
                        body_selector(index),
                        read_only_markdown(
                            &body.state,
                            self.code_block_header(index, window, cx),
                            window,
                            cx,
                        ),
                    )
                    .into_any_element(),
                ],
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
            && let Some(failure) = self.summary_failure_part(index, cx)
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

    /// Why the last request failed, under the messages and wrapped in full as text that can be
    /// selected, with a Retry beside it when the reply can be asked for again. The reason is
    /// also in the line's tooltip and in what a screen reader announces.
    pub(super) fn failure_line(&self, reason: SharedString, cx: &Context<Self>) -> Div {
        let shown = literal_markdown(&one_line(&reason));
        let full = reason.clone();
        h_flex()
            .flex_shrink_0()
            .items_start()
            .gap(FAILURE_GAP)
            .px(ROW_PADDING_X + theme::FOCUS_RING_WIDTH)
            .py(row_padding_top() + theme::FOCUS_RING_WIDTH)
            .child(
                div()
                    .id("chat-failure-reason")
                    .debug_selector(|| CHAT_ERROR_SELECTOR.to_owned())
                    .role(gpui::Role::Alert)
                    .aria_label(reason)
                    .tooltip(move |window, cx| Tooltip::new(full.clone()).build(window, cx))
                    .flex_1()
                    .min_w_0()
                    .text_color(cx.theme().danger)
                    .child(TextView::markdown("chat-failure-reason-text", shown)),
            )
            .when(self.can_retry(), |line| {
                line.child(
                    div()
                        .flex_shrink_0()
                        .debug_selector(|| RETRY_SELECTOR.to_owned())
                        .child(Button::new("chat-retry").label("Retry").on_click(
                            cx.listener(|view, _, window, cx| view.retry_failed(window, cx)),
                        )),
                )
            })
    }

    /// The reply streaming in, or the one that arrived but could not be stored, marked so.
    pub(super) fn streaming_row(&self, window: &Window, cx: &Context<Self>) -> gpui::Stateful<Div> {
        let index = self.messages().len();
        let reasoning = self
            .draft_shown
            .as_ref()
            .and_then(|draft| draft.reasoning.clone());
        let mut parts = reasoning.map_or_else(Vec::new, |reasoning| {
            Self::reasoning_parts(
                index,
                self.draft_reasoning_label(),
                reasoning,
                self.is_draft_reasoning_open(),
                (
                    DRAFT_REASONING_TOGGLE_SELECTOR.to_owned(),
                    DRAFT_REASONING_BODY_SELECTOR.to_owned(),
                ),
                |view, _, cx| view.toggle_draft_reasoning(cx),
                cx,
            )
        });
        parts.push(
            message_text(
                TextPlacement::Start,
                DRAFT_BODY_SELECTOR.to_owned(),
                read_only_markdown(
                    &self.draft_body.state,
                    self.code_block_header(index, window, cx),
                    window,
                    cx,
                ),
            )
            .into_any_element(),
        );
        if self.is_draft_unsaved() {
            parts.push(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .debug_selector(|| UNSAVED_DRAFT_SELECTOR.to_owned())
                            .text_size(SECONDARY_SIZE)
                            .text_color(cx.theme().danger)
                            .child("Not saved"),
                    )
                    .child(
                        div()
                            .debug_selector(|| SAVE_UNSAVED_SELECTOR.to_owned())
                            .child(
                                Button::new("chat-draft-save")
                                    .label("Save")
                                    .xsmall()
                                    .loading(self.reply_save.is_some())
                                    .disabled(self.condensing.is_some())
                                    .on_click(cx.listener(|view, _, _, cx| {
                                        view.save_unsaved_reply(cx);
                                    })),
                            ),
                    )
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
        self.with_message_keys(row, index, window, cx)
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
}
