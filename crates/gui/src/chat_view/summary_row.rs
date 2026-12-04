//! The Summary row, which stands in for the condensed messages above it, and the divider over
//! those messages, which are no longer sent to the model.

use adamantine_core::session::{NodeId, Role};
use gpui::{
    AnyElement, App, Context, Div, InteractiveElement as _, IntoElement as _, ParentElement as _,
    Pixels, StatefulInteractiveElement as _, Styled as _, StyledText, TextLayout, canvas, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{ActiveTheme as _, Sizable as _, StyledExt as _, h_flex};

use super::{ChatMessage, ChatView, body_selector};
use crate::theme::type_scale::{MESSAGE_BODY_SIZE, SECONDARY_SIZE};

pub const NOT_SENT_DIVIDER_SELECTOR: &str = "chat-not-sent-divider";
pub const SUMMARY_EDIT_CANCEL_SELECTOR: &str = "chat-summary-edit-cancel";
/// Why an edited Summary is not saved yet: a reply or condensing that stores messages runs.
pub const SUMMARY_SAVE_WAITS: &str =
    "The summary can be saved once the reply or condensing under way has ended.";
const NOT_SENT_LABEL: &str = "Not sent to the model";
/// The lines a Summary shows until it is expanded.
const COLLAPSED_LINES: usize = 2;
/// How faint the messages above the last Summary are drawn.
pub(super) const UNSENT_OPACITY: f32 = 0.55;
const DIVIDER_GAP: Pixels = px(8.);
const DIVIDER_PADDING_Y: Pixels = px(8.);

fn summary_label_selector(index: usize) -> String {
    format!("chat-summary-label-{index}")
}

pub fn summary_toggle_selector(index: usize) -> String {
    format!("chat-summary-toggle-{index}")
}

pub fn summary_regenerate_selector(index: usize) -> String {
    format!("chat-summary-regenerate-{index}")
}

pub fn summary_failure_selector(index: usize) -> String {
    format!("chat-summary-failure-{index}")
}

impl ChatView {
    /// How many of the first messages lie above the last Summary. They stay on screen but are no
    /// longer sent to the model.
    pub fn unsent_count(&self) -> usize {
        self.messages()
            .iter()
            .rposition(|message| message.role == Role::Summary)
            .unwrap_or(0)
    }

    /// Whether the "not sent" divider is drawn, as the first child of the message list.
    pub(super) fn shows_not_sent_divider(&self) -> bool {
        self.unsent_count() > 0
    }

    /// Where row `row`, a message or the reply streaming in, is among the children of the
    /// message list, which the divider shifts down by one.
    pub(super) fn list_child_index(&self, row: usize) -> usize {
        row + usize::from(self.shows_not_sent_divider())
    }

    /// What the header of the Summary at row `index` reads, "Summary · condensed N messages",
    /// where N counts the stored messages between it and the Summary before it, file snapshots
    /// included. `None` for any other row.
    pub fn summary_label(&self, index: usize) -> Option<String> {
        let messages = self.messages();
        if messages.get(index)?.role != Role::Summary {
            return None;
        }
        let since = messages[..index]
            .iter()
            .rposition(|message| message.role == Role::Summary)
            .map_or(0, |previous| previous + 1);
        let condensed: usize = messages[since..index]
            .iter()
            .map(ChatMessage::stored_count)
            .sum();
        let noun = if condensed == 1 {
            "message"
        } else {
            "messages"
        };
        Some(format!("Summary \u{b7} condensed {condensed} {noun}"))
    }

    /// Whether the Summary at row `index` shows all of its text.
    pub fn is_summary_expanded(&self, index: usize) -> bool {
        self.message_node(index)
            .is_some_and(|node_id| self.expanded_summaries.contains(&node_id))
    }

    fn toggle_summary(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(node_id) = self.message_node(index) else {
            return;
        };
        if !self.expanded_summaries.remove(&node_id) {
            self.expanded_summaries.insert(node_id);
        }
        cx.notify();
    }

    /// The divider over the messages above the last Summary.
    pub(super) fn not_sent_divider(cx: &App) -> Div {
        let rule = || div().flex_1().h(px(1.)).bg(cx.theme().border);
        h_flex()
            .debug_selector(|| NOT_SENT_DIVIDER_SELECTOR.to_owned())
            .flex_shrink_0()
            .items_center()
            .gap(DIVIDER_GAP)
            .py(DIVIDER_PADDING_Y)
            .text_size(SECONDARY_SIZE)
            .text_color(cx.theme().muted_foreground)
            .child(rule())
            .child(NOT_SENT_LABEL)
            .child(rule())
    }

    pub(super) fn summary_heading(&self, index: usize, cx: &Context<Self>) -> Div {
        div()
            .debug_selector(|| summary_label_selector(index))
            .text_size(cx.theme().font_size)
            .font_semibold()
            .child(self.summary_label(index).unwrap_or_default())
    }

    pub(super) fn summary_failure_part(
        &self,
        index: usize,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let message = self.summary_failures.get(&self.message_node(index)?)?;
        Some(
            div()
                .id(("chat-summary-failure", index))
                .debug_selector(|| summary_failure_selector(index))
                .role(gpui::Role::Alert)
                .text_size(SECONDARY_SIZE)
                .text_color(cx.theme().danger)
                .child(message.clone())
                .into_any_element(),
        )
    }

    pub(super) fn summary_cancel_button(index: usize, cx: &Context<Self>) -> Div {
        div()
            .debug_selector(|| SUMMARY_EDIT_CANCEL_SELECTOR.to_owned())
            .child(
                Button::new(("chat-summary-edit-cancel", index))
                    .label("Cancel")
                    .ghost()
                    .xsmall()
                    .on_click(cx.listener(|view, _, window, cx| view.cancel_edit(window, cx))),
            )
    }

    /// Whether the Summary at row `index` was cut short when last drawn collapsed. Its toggle is
    /// offered only then, or while it is expanded.
    pub fn is_summary_cut(&self, index: usize) -> bool {
        self.message_node(index)
            .is_some_and(|node_id| self.cut_summaries.contains(&node_id))
    }

    /// The Summary text, cut to two lines until it is expanded, and its expand toggle when the
    /// text does not fit in two lines.
    pub(super) fn summary_parts(
        &self,
        index: usize,
        text: &str,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let expanded = self.is_summary_expanded(index);
        let shown = StyledText::new(text.to_owned());
        let layout = shown.layout().clone();
        let body = div()
            .debug_selector(|| body_selector(index))
            .text_size(MESSAGE_BODY_SIZE)
            // The ellipsis also keeps the expanded text right: gpui-pre's wrapped-line layout
            // cache leaves the line clamp out of its key, so the same text clamped without an
            // ellipsis would come back clamped once expanded. Truncating shapes other text.
            .when(!expanded, |body| {
                body.line_clamp(COLLAPSED_LINES).text_ellipsis()
            })
            .child(shown);
        let mut parts = vec![body.into_any_element()];
        if let Some(node_id) = self.message_node(index)
            && !expanded
        {
            parts.push(self.cut_watch(node_id, text.to_owned(), layout, cx));
        }
        if !expanded && !self.is_summary_cut(index) {
            return parts;
        }
        let toggle_label = if expanded { "Show less" } else { "Show more" };
        let toggle = div()
            .self_start()
            .debug_selector(|| summary_toggle_selector(index))
            .child(
                Button::new(("chat-summary-toggle", index))
                    .ghost()
                    .h_auto()
                    .p_0()
                    .aria_expanded(expanded)
                    .accessibility_label(toggle_label)
                    .on_click(cx.listener(move |view, _, _, cx| view.toggle_summary(index, cx)))
                    .child(
                        div()
                            .text_size(SECONDARY_SIZE)
                            .text_color(cx.theme().muted_foreground)
                            .child(toggle_label),
                    ),
            );
        parts.push(toggle.into_any_element());
        parts
    }

    /// An empty element that, once the collapsed Summary `node_id` is laid out, records whether
    /// `layout` cut `text` short, and draws the view again when that changed. Layout is only
    /// known while the frame is drawn, which no longer takes changes, so the record waits for the
    /// next frame.
    fn cut_watch(
        &self,
        node_id: NodeId,
        text: String,
        layout: TextLayout,
        cx: &Context<Self>,
    ) -> AnyElement {
        let was_cut = self.cut_summaries.contains(&node_id);
        let view = cx.entity().downgrade();
        canvas(
            |_, _, _| {},
            move |_, (), window, _| {
                let cut = layout.text() != text;
                if cut == was_cut {
                    return;
                }
                window.on_next_frame(move |_, cx| {
                    // Nothing to record once the view has gone.
                    view.update(cx, |view, cx| {
                        if cut {
                            view.cut_summaries.insert(node_id);
                        } else {
                            view.cut_summaries.remove(&node_id);
                        }
                        cx.notify();
                    })
                    .ok();
                });
            },
        )
        .absolute()
        .into_any_element()
    }
}
