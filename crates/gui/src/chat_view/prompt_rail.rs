//! The prompt rail: a slim column of ticks over the right edge of the message list, for the prompts
//! of the user, placed by where their messages come in the chat. Hovering a tick previews its
//! prompt, and clicking it scrolls the list there.
//!
//! A rail has room for only so many ticks. In a chat with more messages than that, prompts that
//! come close together share a tick, which stands for the first of them and says how many they are.
//!
//! The ticks are not tab stops. The messages already take Up and Down (see `move_message`), so a
//! tab stop per prompt would only lengthen the way to the composer in a long chat. Each tick is
//! still a button with a label for assistive technology, which can activate it without focus.

use std::ops::Range;

use gpui::{
    Anchor, AnyElement, ClickEvent, Context, Div, ElementId, InteractiveElement as _,
    IntoElement as _, MouseButton, ParentElement as _, Pixels, SharedString,
    StatefulInteractiveElement as _, Styled as _, StyledText, Window, anchored, deferred, div,
    point, prelude::FluentBuilder as _, px, relative,
};
use gpui_component::ActiveTheme as _;

use super::ChatView;
use super::held_row::Reveal;
use super::message_row::one_line;
use crate::theme::type_scale::SECONDARY_SIZE;

pub const PROMPT_RAIL_SELECTOR: &str = "chat-prompt-rail";
/// Names the line of the tick that marks the prompt the list is at.
pub const ACTIVE_TICK_SELECTOR: &str = "chat-prompt-tick-active";
pub const PROMPT_PREVIEW_SELECTOR: &str = "chat-prompt-preview";
/// Names the line of the preview that says how many prompts a tick stands for.
pub const PROMPT_GROUP_SELECTOR: &str = "chat-prompt-group";

/// Names the tick of the prompt that is message `message`, so headless tests can find it.
pub fn prompt_tick_selector(message: usize) -> String {
    format!("chat-prompt-tick-{message}")
}

const RAIL_WIDTH: Pixels = px(16.);
const RAIL_MARGIN: Pixels = px(6.);
const RAIL_INSET_Y: Pixels = px(12.);
/// The most a tick's hit area is high, which is more than the line it draws.
const TICK_HIT_HEIGHT: Pixels = px(12.);
/// The least two ticks are apart: what tells their lines from each other.
const TICK_PITCH: Pixels = px(4.);
const TICK_THICKNESS: Pixels = px(2.);
const TICK_WIDTH: Pixels = px(10.);
const ACTIVE_TICK_WIDTH: Pixels = px(16.);
const PREVIEW_WIDTH: Pixels = px(280.);
const PREVIEW_GAP: Pixels = px(8.);
const PREVIEW_PADDING: Pixels = px(10.);
const PREVIEW_LINES: usize = 4;
/// What of a prompt reaches the preview, so that a prompt of many pages is not laid out whole.
const PREVIEW_CHARS: usize = 400;
const LABEL_WORDS: usize = 8;
const WINDOW_MARGIN: Pixels = px(8.);
const PREVIEW_DRAW_PRIORITY: usize = 100;
/// A prompt whose top is this close under the top of the viewport counts as at it.
const TOP_TOLERANCE: Pixels = px(1.);

/// One tick: the prompts it stands for, as a range of all prompts, the message of the first, and how
/// far down the rail it is, from 0 to 1.
#[derive(Clone, Debug, PartialEq)]
struct Tick {
    prompts: Range<usize>,
    message: usize,
    fraction: f32,
}

/// The ticks the rail draws, how high their hit areas are, and which of them marks the prompt the
/// list is at.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct RailLayout {
    ticks: Vec<Tick>,
    hit_height: Pixels,
    active: usize,
}

/// The rail, `height` high, for the `prompts` among `messages` messages, given by the index of
/// their message, with the list at message `at`. `None` for fewer than two prompts.
///
/// The rail is cut into places as far apart as ticks have to be, or one for each message where that
/// is fewer, and the prompts of one place share a tick.
fn place(prompts: &[usize], messages: usize, height: Pixels, at: usize) -> Option<RailLayout> {
    if prompts.len() < 2 {
        return None;
    }
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a rail is some hundred pixels high, and one of a negative height has one place"
    )]
    let most = (height / TICK_PITCH) as usize;
    let places = most.clamp(1, messages.max(1));
    let mut ticks = Vec::new();
    let mut first = 0;
    while let Some(&message) = prompts.get(first) {
        let place = message * places / messages;
        let next_place = ((place + 1) * messages).div_ceil(places);
        let next = prompts.partition_point(|&prompt| prompt < next_place);
        ticks.push(Tick {
            prompts: first..next,
            message,
            fraction: place as f32 / places as f32,
        });
        first = next;
    }
    let hit_height = ticks
        .windows(2)
        .map(|pair| height * (pair[1].fraction - pair[0].fraction))
        .fold(TICK_HIT_HEIGHT, Pixels::min);
    let started = prompts.partition_point(|&prompt| prompt <= at);
    let active = ticks
        .partition_point(|tick| tick.prompts.start < started)
        .saturating_sub(1);
    Some(RailLayout {
        ticks,
        hit_height,
        active,
    })
}

/// The row the list is at when `in_view` are in view: the last to have reached its top edge, as the
/// first in view may have or not (`at_top`). At the end of the chat the last prompt may be too close
/// to it to get there, so then it is the last row in view.
fn row_read(in_view: Range<usize>, at_top: bool, at_end: bool) -> usize {
    if at_end {
        in_view.end - 1
    } else if at_top {
        in_view.start
    } else {
        in_view.start.saturating_sub(1)
    }
}

/// The first words of `text`, for the label of a tick.
fn first_words(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().take(LABEL_WORDS + 1).collect();
    if words.len() > LABEL_WORDS {
        format!("{}\u{2026}", words[..LABEL_WORDS].join(" "))
    } else {
        words.join(" ")
    }
}

/// What assistive technology reads for the tick of `prompts`, counted from zero, the first of which
/// is `text`.
fn tick_label(prompts: &Range<usize>, text: &str) -> String {
    let (first, words) = (prompts.start + 1, first_words(text));
    match prompts.len() {
        1 => format!("Jump to prompt {first}: {words}"),
        count => format!("Jump to prompt {first}, the first of {count} here: {words}"),
    }
}

/// What the preview of a tick says over its prompt when it stands for more than that.
fn group_line(prompts: &Range<usize>) -> Option<String> {
    let (first, count) = (prompts.start + 1, prompts.len());
    (count > 1).then(|| format!("First of {count} prompts, {first} to {}", prompts.end))
}

/// `text` as one line, cut short of `PREVIEW_CHARS` characters.
fn preview_text(text: &str) -> String {
    let line = one_line(text);
    match line.char_indices().nth(PREVIEW_CHARS) {
        Some((end, _)) => format!("{}\u{2026}", line[..end].trim_end()),
        None => line,
    }
}

impl ChatView {
    /// The rail by where the last frame drew the messages. `None` when it is not shown: fewer than
    /// two prompts, or too little free width beside the message column to hold it.
    fn rail_layout(&self) -> Option<RailLayout> {
        let (list, first) = self.list_bounds.zip(self.first_row_in_view())?;
        let row = self.drawn_row(first)?;
        let view = self.list.viewport(list);
        if view.right() - row.right() < RAIL_WIDTH + RAIL_MARGIN {
            return None;
        }
        let at = row_read(
            first..self.last_row_in_view()? + 1,
            row.top() <= view.top() + TOP_TOLERANCE,
            self.is_at_bottom(),
        );
        place(
            &self.open.prompts,
            self.messages().len(),
            list.size.height - RAIL_INSET_Y * 2.,
            at,
        )
    }

    /// The rail, drawn over the message list when it is shown, and what it shows.
    pub(super) fn prompt_rail(&self, cx: &mut Context<Self>) -> Option<(Div, RailLayout)> {
        let layout = self.rail_layout()?;
        Some((self.rail(&layout, cx), layout))
    }

    /// Asks for another frame when the list, now laid out, puts the ticks elsewhere than `drawn`,
    /// which this frame drew by where the last one laid the rows out.
    pub(super) fn keep_rail_in_step(
        &self,
        drawn: Option<&RailLayout>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.rail_layout().as_ref() != drawn {
            cx.defer_in(window, |_, _, cx| cx.notify());
        }
    }

    fn rail(&self, layout: &RailLayout, cx: &mut Context<Self>) -> Div {
        div()
            .debug_selector(|| PROMPT_RAIL_SELECTOR.to_owned())
            .absolute()
            .top(RAIL_INSET_Y)
            .bottom(RAIL_INSET_Y)
            .right(RAIL_MARGIN)
            .w(RAIL_WIDTH)
            .children(layout.ticks.iter().enumerate().map(|(position, tick)| {
                self.tick(tick, layout.hit_height, position == layout.active, cx)
            }))
    }

    fn tick(
        &self,
        tick: &Tick,
        hit_height: Pixels,
        active: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let message = tick.message;
        let text = self
            .messages()
            .get(message)
            .map_or("", |message| message.text.as_str());
        let hovered = self.open.hovered_prompt == Some(message);
        let colors = cx.theme();
        let line = div()
            .h(TICK_THICKNESS)
            .w(if active || hovered {
                ACTIVE_TICK_WIDTH
            } else {
                TICK_WIDTH
            })
            .rounded_full()
            .when(active, |line| {
                line.debug_selector(|| ACTIVE_TICK_SELECTOR.to_owned())
            })
            .bg(if active || hovered {
                colors.foreground
            } else {
                colors.muted_foreground
            });
        div()
            .id(ElementId::from((
                SharedString::from("chat-prompt-tick"),
                message,
            )))
            .debug_selector(|| prompt_tick_selector(message))
            .role(gpui::Role::Button)
            .aria_label(tick_label(&tick.prompts, text))
            .absolute()
            .top(relative(tick.fraction))
            .mt(-(hit_height / 2.))
            .w_full()
            .h(hit_height)
            .cursor_pointer()
            .on_hover(cx.listener(move |view, entered: &bool, _, cx| {
                if *entered {
                    view.open.hovered_prompt = Some(message);
                } else if view.open.hovered_prompt == Some(message) {
                    view.open.hovered_prompt = None;
                }
                cx.notify();
            }))
            // A press inside the pane would otherwise move the focus to the pane, away from the
            // composer, which the user is likely typing in.
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .on_click(cx.listener(move |view, _: &ClickEvent, _, cx| {
                view.reveal(Reveal::AtTop(message));
                cx.notify();
            }))
            .child(
                div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_end()
                    .child(line),
            )
            .when(hovered, |element| {
                element.child(preview_card(group_line(&tick.prompts), text, cx))
            })
            .into_any_element()
    }
}

/// The card to the left of the rail, with the start of the prompt in it, under `group`.
fn preview_card(group: Option<String>, text: &str, cx: &mut Context<ChatView>) -> AnyElement {
    let text = preview_text(text);
    let colors = cx.theme();
    deferred(
        anchored()
            .anchor(Anchor::TopRight)
            .offset(point(-(RAIL_WIDTH + PREVIEW_GAP), px(0.)))
            .snap_to_window_with_margin(WINDOW_MARGIN)
            .child(
                div()
                    .debug_selector(|| PROMPT_PREVIEW_SELECTOR.to_owned())
                    .w(PREVIEW_WIDTH)
                    .p(PREVIEW_PADDING)
                    .bg(colors.popover)
                    .text_color(colors.popover_foreground)
                    .border_1()
                    .border_color(colors.border)
                    .rounded(colors.radius_lg)
                    .shadow_md()
                    .children(group.map(|line| {
                        div()
                            .debug_selector(|| PROMPT_GROUP_SELECTOR.to_owned())
                            .text_size(SECONDARY_SIZE)
                            .text_color(colors.muted_foreground)
                            .child(line)
                    }))
                    .child(preview_lines(StyledText::new(text.clone())).debug_selector(|| text)),
            ),
    )
    .with_priority(PREVIEW_DRAW_PRIORITY)
    .into_any_element()
}

/// The text of a preview, cut to its first lines.
fn preview_lines(text: StyledText) -> Div {
    div().line_clamp(PREVIEW_LINES).text_ellipsis().child(text)
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, size};

    use super::*;

    fn rail(prompts: &[usize], messages: usize, height: f32, at: usize) -> RailLayout {
        place(prompts, messages, px(height), at).expect("the rail is shown")
    }

    #[test]
    fn a_tick_sits_where_its_message_comes_in_the_chat() {
        let layout = rail(&[0, 2, 7], 10, 400., 0);
        let ticks: Vec<_> = layout
            .ticks
            .iter()
            .map(|tick| (tick.message, tick.fraction))
            .collect();
        assert_eq!(ticks, [(0, 0.), (2, 0.2), (7, 0.7)]);
        assert_eq!(layout.hit_height, TICK_HIT_HEIGHT);
    }

    #[test]
    fn the_rail_needs_two_prompts() {
        assert_eq!(place(&[0], 2, px(400.), 0), None);
    }

    #[test]
    fn a_long_chat_has_no_more_ticks_than_the_rail_has_room_for() {
        let prompts: Vec<usize> = (0..3000).step_by(2).collect();
        let layout = rail(&prompts, 3000, 400., 0);

        assert_eq!(layout.ticks.len(), 100);
        let covered: Vec<usize> = layout
            .ticks
            .iter()
            .flat_map(|tick| tick.prompts.clone())
            .collect();
        assert_eq!(covered, (0..prompts.len()).collect::<Vec<_>>());
        for tick in &layout.ticks {
            assert_eq!(tick.message, prompts[tick.prompts.start]);
        }
        // No hit area reaches into the next one.
        assert!((layout.hit_height - TICK_PITCH).abs() < px(0.01));
    }

    #[test]
    fn the_list_is_at_the_last_row_to_reach_its_top_or_at_its_end_the_last_in_view() {
        assert_eq!(row_read(4..8, true, false), 4);
        assert_eq!(row_read(4..8, false, false), 3);
        assert_eq!(row_read(0..8, false, false), 0);
        assert_eq!(row_read(4..8, false, true), 7);
        assert_eq!(row_read(4..8, true, true), 7);
    }

    #[test]
    fn the_active_tick_holds_the_last_prompt_up_to_where_the_list_is() {
        for (at, active) in [(0, 0), (3, 0), (4, 1), (9, 2)] {
            assert_eq!(rail(&[2, 4, 8], 10, 400., at).active, active, "at {at}");
        }
        // Ten messages to a tick.
        let prompts: Vec<usize> = (0..1000).step_by(2).collect();
        for (at, active) in [(9, 0), (18, 1), (19, 1), (999, 99)] {
            let layout = rail(&prompts, 1000, 400., at);
            assert_eq!(layout.active, active, "at {at}");
        }
    }

    #[test]
    fn a_label_keeps_the_first_words_of_a_prompt() {
        assert_eq!(first_words("  one two\nthree  "), "one two three");
        assert_eq!(
            first_words("a b c d e f g h i j"),
            "a b c d e f g h\u{2026}"
        );
    }

    #[test]
    fn a_tick_is_labelled_with_its_place_and_the_start_of_its_prompt() {
        assert_eq!(
            tick_label(&(2..3), "Why is the sky blue?"),
            "Jump to prompt 3: Why is the sky blue?"
        );
        assert_eq!(
            tick_label(&(2..6), "Why is the sky blue?"),
            "Jump to prompt 3, the first of 4 here: Why is the sky blue?"
        );
    }

    #[test]
    fn a_preview_is_one_line_cut_short_of_a_long_prompt() {
        assert_eq!(preview_text("one\n\ntwo"), "one two");
        let long = "word ".repeat(200);
        let preview = preview_text(&long);
        assert!(preview.ends_with('\u{2026}'));
        assert!(preview.chars().count() <= PREVIEW_CHARS + 1);
    }

    #[gpui::test]
    fn a_preview_too_long_for_its_lines_ends_in_an_ellipsis(cx: &mut TestAppContext) {
        let prompt = "word ".repeat(60);
        let text = StyledText::new(prompt.clone());
        let layout = text.layout().clone();

        cx.add_empty_window()
            .draw(point(px(0.), px(0.)), size(px(260.), px(400.)), |_, _| {
                preview_lines(text)
            });

        let drawn = layout.text();
        assert!(drawn.ends_with('\u{2026}'), "{drawn}");
        assert!(drawn.len() < prompt.len(), "{drawn}");
    }
}
