//! The Summary row, which stands in for the condensed messages above it, and the divider over
//! those messages, which are no longer sent to the model.

use adamantine_core::session::Role;
use gpui::{
    AnyElement, App, Context, Div, InteractiveElement as _, IntoElement as _, ParentElement as _,
    Pixels, Styled as _, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{ActiveTheme as _, StyledExt as _, h_flex};

use super::{ChatView, body_selector};
use crate::theme::type_scale::{MESSAGE_BODY_SIZE, SECONDARY_SIZE};

pub const NOT_SENT_DIVIDER_SELECTOR: &str = "chat-not-sent-divider";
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

impl ChatView {
    /// How many of the first messages lie above the last Summary. They stay on screen but are no
    /// longer sent to the model.
    pub fn unsent_count(&self) -> usize {
        self.messages()
            .iter()
            .rposition(|message| message.role == Role::Summary)
            .unwrap_or(0)
    }

    /// What the header of the Summary at row `index` reads, "Summary · condensed N messages",
    /// where N counts the messages between it and the Summary before it. `None` for any other
    /// row.
    pub fn summary_label(&self, index: usize) -> Option<String> {
        let messages = self.messages();
        if messages.get(index)?.role != Role::Summary {
            return None;
        }
        let since = messages[..index]
            .iter()
            .rposition(|message| message.role == Role::Summary)
            .map_or(0, |previous| previous + 1);
        let condensed = index - since;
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

    /// The parts of the Summary at row `index`: its label, its `text` cut to two lines until it
    /// is expanded, and the toggle between the two.
    pub(super) fn summary_parts(
        &self,
        index: usize,
        text: &str,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let expanded = self.is_summary_expanded(index);
        let label = div()
            .debug_selector(|| summary_label_selector(index))
            .text_size(cx.theme().font_size)
            .font_semibold()
            .child(self.summary_label(index).unwrap_or_default());
        let body = div()
            .debug_selector(|| body_selector(index))
            .text_size(MESSAGE_BODY_SIZE)
            // The ellipsis also keeps the expanded text right: gpui-pre's wrapped-line layout
            // cache leaves the line clamp out of its key, so the same text clamped without an
            // ellipsis would come back clamped once expanded. Truncating shapes other text.
            .when(!expanded, |body| {
                body.line_clamp(COLLAPSED_LINES).text_ellipsis()
            })
            .child(text.to_owned());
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
        vec![
            label.into_any_element(),
            body.into_any_element(),
            toggle.into_any_element(),
        ]
    }
}
