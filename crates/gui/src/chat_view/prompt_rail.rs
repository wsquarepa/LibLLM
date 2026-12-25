//! The prompt rail: a slim column of ticks over the right edge of the message list, one per
//! prompt of the user, placed by where its message lies in the whole transcript. Hovering a tick
//! previews its prompt, and clicking it scrolls the transcript there.
//!
//! The ticks are not tab stops. The messages already take Up and Down (see `move_message`), so a
//! tab stop per prompt would only lengthen the way to the composer in a long chat. Each tick is
//! still a button with a label for assistive technology, which can activate it without focus.

use adamantine_core::session::Role;
use gpui::{
    Anchor, AnyElement, ClickEvent, Context, Div, ElementId, InteractiveElement as _,
    IntoElement as _, MouseButton, ParentElement as _, Pixels, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, anchored, canvas, deferred, div, point,
    prelude::FluentBuilder as _, px, relative,
};
use gpui_component::ActiveTheme as _;

use super::held_row::{Place, messages_max_offset};
use super::message_row::one_line;
use super::{ChatView, at_bottom};

pub const PROMPT_RAIL_SELECTOR: &str = "chat-prompt-rail";
pub const PROMPT_PREVIEW_SELECTOR: &str = "chat-prompt-preview";

/// Names the tick of the prompt that is message `message`, so headless tests can find it.
pub fn prompt_tick_selector(message: usize) -> String {
    format!("chat-prompt-tick-{message}")
}

const RAIL_WIDTH: Pixels = px(16.);
const RAIL_MARGIN: Pixels = px(6.);
const RAIL_INSET_Y: Pixels = px(12.);
/// The height of a tick's hit area, which is taller than the line it draws.
const TICK_HIT_HEIGHT: Pixels = px(12.);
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
const TOP_TOLERANCE_PX: f32 = 1.;

/// A prompt of the user and where its row is among the children of the message list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct PromptRow {
    message: usize,
    child: usize,
}

/// One tick: the prompt, and how far down the transcript it starts, from 0 to 1.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Tick {
    message: usize,
    fraction: f32,
}

/// The ticks the rail draws and which of them marks the prompt the transcript is at.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct RailLayout {
    ticks: Vec<Tick>,
    active: usize,
}

/// What `place` needs of the laid-out message list, in pixels. A top is measured from the top of
/// the list's content, which is where it stays however far the list is scrolled.
struct ListMeasure {
    tops: Vec<f32>,
    content_height: f32,
    viewport_height: f32,
    scrolled: f32,
    max_scrolled: f32,
    /// The free width between the end of the message column and the edge of the list.
    gutter: f32,
}

/// The rail for `prompts` laid out as `measure` says. `None` when it is not shown: fewer than
/// two prompts, or a gutter too narrow to hold the rail without covering the messages.
fn place(prompts: &[PromptRow], measure: &ListMeasure) -> Option<RailLayout> {
    let room = (RAIL_WIDTH + RAIL_MARGIN).as_f32();
    if prompts.len() < 2 || measure.gutter < room || measure.content_height <= 0. {
        return None;
    }
    let ticks = prompts
        .iter()
        .zip(&measure.tops)
        .map(|(prompt, top)| Tick {
            message: prompt.message,
            fraction: (top / measure.content_height).clamp(0., 1.),
        })
        .collect();
    // At the end of the transcript the last prompt may be too close to it to reach the top, so
    // there the prompt is the last one that has started on screen.
    let reference = if at_bottom(-measure.scrolled, measure.max_scrolled) {
        measure.scrolled + measure.viewport_height
    } else {
        measure.scrolled + TOP_TOLERANCE_PX
    };
    let active = measure
        .tops
        .iter()
        .rposition(|top| *top <= reference)
        .unwrap_or(0);
    Some(RailLayout { ticks, active })
}

/// The rail as the list laid out in the last frame, `None` while it is not laid out for
/// `prompts` yet.
fn measure(scroll: &ScrollHandle, prompts: &[PromptRow]) -> Option<RailLayout> {
    if prompts.len() < 2 {
        return None;
    }
    let viewport = scroll.bounds();
    let rows = prompts
        .iter()
        .map(|prompt| scroll.bounds_for_item(prompt.child))
        .collect::<Option<Vec<_>>>()?;
    let max_scrolled = messages_max_offset(scroll).as_f32();
    let measure = ListMeasure {
        tops: rows
            .iter()
            .map(|row| (row.top() - viewport.top()).as_f32())
            .collect(),
        content_height: viewport.size.height.as_f32() + max_scrolled,
        viewport_height: viewport.size.height.as_f32(),
        scrolled: -scroll.offset().y.as_f32(),
        max_scrolled,
        gutter: (viewport.right() - rows.first()?.right()).as_f32(),
    };
    place(prompts, &measure)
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

/// What assistive technology reads for the tick of the prompt `position` places down the rail,
/// counting from zero.
fn tick_label(position: usize, text: &str) -> String {
    format!("Jump to prompt {}: {}", position + 1, first_words(text))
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
    /// The user's own messages, in order, with where their rows are in the message list.
    fn prompt_rows(&self) -> Vec<PromptRow> {
        self.messages()
            .iter()
            .enumerate()
            .filter(|(_, message)| message.role == Role::User && !message.is_file_row())
            .map(|(message, _)| PromptRow {
                message,
                child: self.list_child_index(message),
            })
            .collect()
    }

    /// Scrolls the transcript to put message `message` at the top and stops following the end.
    fn jump_to_prompt(&mut self, message: usize, cx: &mut Context<Self>) {
        self.open.place = Place::Scrolled;
        self.scroll
            .scroll_to_top_of_item(self.list_child_index(message));
        cx.notify();
    }

    /// What is drawn over the message list for the rail: the rail itself when it is shown, and
    /// a watcher, which asks for another frame when the list, once laid out and painted, put the
    /// ticks elsewhere than this frame drew them. That takes a frame after every change of the
    /// transcript, its size or the scroll, since the ticks follow where the last frame laid
    /// the rows out.
    pub(super) fn prompt_rail(&self, cx: &mut Context<Self>) -> (AnyElement, Option<Div>) {
        let prompts = self.prompt_rows();
        let layout = measure(&self.scroll, &prompts);
        let watcher = {
            let (scroll, view, drawn) = (self.scroll.clone(), cx.entity(), layout.clone());
            canvas(
                |_, _, _| (),
                move |_, (), _, cx| {
                    if measure(&scroll, &prompts) != drawn {
                        view.update(cx, |_, cx| cx.notify());
                    }
                },
            )
            .absolute()
            .size_0()
            .into_any_element()
        };
        let rail = layout.map(|layout| self.rail(&layout, cx));
        (watcher, rail)
    }

    fn rail(&self, layout: &RailLayout, cx: &mut Context<Self>) -> Div {
        div()
            .debug_selector(|| PROMPT_RAIL_SELECTOR.to_owned())
            .absolute()
            .top(RAIL_INSET_Y)
            .bottom(RAIL_INSET_Y)
            .right(RAIL_MARGIN)
            .w(RAIL_WIDTH)
            .children(
                layout.ticks.iter().enumerate().map(|(position, tick)| {
                    self.tick(position, *tick, position == layout.active, cx)
                }),
            )
    }

    fn tick(
        &self,
        position: usize,
        tick: Tick,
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
            .aria_label(tick_label(position, text))
            .absolute()
            .top(relative(tick.fraction))
            .mt(-(TICK_HIT_HEIGHT / 2.))
            .w_full()
            .h(TICK_HIT_HEIGHT)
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
                view.jump_to_prompt(message, cx);
            }))
            .child(
                div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_end()
                    .child(line),
            )
            .when(hovered, |tick| tick.child(preview_card(text, cx)))
            .into_any_element()
    }
}

/// The card to the left of the rail, with the start of the prompt in it.
fn preview_card(text: &str, cx: &mut Context<ChatView>) -> AnyElement {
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
                    .child(
                        div()
                            .debug_selector(|| text.clone())
                            .line_clamp(PREVIEW_LINES)
                            .child(text),
                    ),
            ),
    )
    .with_priority(PREVIEW_DRAW_PRIORITY)
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prompts(count: usize) -> Vec<PromptRow> {
        (0..count)
            .map(|message| PromptRow {
                message: message * 2,
                child: message * 2,
            })
            .collect()
    }

    fn list(tops: &[f32], scrolled: f32) -> ListMeasure {
        ListMeasure {
            tops: tops.to_vec(),
            content_height: 1000.,
            viewport_height: 400.,
            scrolled,
            max_scrolled: 600.,
            gutter: 100.,
        }
    }

    #[test]
    fn ticks_sit_at_their_share_of_the_transcript() {
        let layout = place(&prompts(2), &list(&[0., 500.], 0.)).expect("the rail is shown");
        let fractions: Vec<f32> = layout.ticks.iter().map(|tick| tick.fraction).collect();
        assert_eq!(fractions, [0., 0.5]);
        let messages: Vec<usize> = layout.ticks.iter().map(|tick| tick.message).collect();
        assert_eq!(messages, [0, 2]);
    }

    #[test]
    fn the_rail_needs_two_prompts_and_a_gutter_to_hold_it() {
        assert_eq!(place(&prompts(1), &list(&[0.], 0.)), None);
        let narrow = ListMeasure {
            gutter: 21.,
            ..list(&[0., 500.], 0.)
        };
        assert_eq!(place(&prompts(2), &narrow), None);
    }

    #[test]
    fn the_active_tick_is_the_last_prompt_at_or_above_the_top_of_the_viewport() {
        let tops = [0., 300., 700.];
        for (scrolled, active) in [(0., 0), (299., 1), (300., 1), (450., 1), (550., 1)] {
            let layout = place(&prompts(3), &list(&tops, scrolled)).expect("shown");
            assert_eq!(layout.active, active, "scrolled {scrolled}");
        }
    }

    #[test]
    fn at_the_end_the_active_tick_is_the_last_prompt_on_screen() {
        let layout = place(&prompts(3), &list(&[0., 300., 700.], 600.)).expect("shown");
        assert_eq!(layout.active, 2);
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
            tick_label(2, "Why is the sky blue?"),
            "Jump to prompt 3: Why is the sky blue?"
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
}
