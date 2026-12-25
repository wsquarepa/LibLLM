//! The Summary row, which stands in for the condensed messages above it, and the line over the
//! last one, which says those messages are no longer sent to the model.

use adamantine_app::message_header::role_name;
use adamantine_core::context::condensed_count;
use adamantine_core::session::Role;
use gpui::{
    AnyElement, App, Context, Div, InteractiveElement as _, IntoElement as _, ParentElement as _,
    Pixels, Styled as _, StyledText, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{ActiveTheme as _, StyledExt as _, h_flex};

use super::message_list::height_of;
use super::message_row::{in_column, row_box};
use super::{ChatView, body_selector};
use crate::feedback_line::{Tone, kept_line, summed_up_line};
use crate::theme::type_scale::{MESSAGE_BODY_SIZE, MESSAGE_LINE_HEIGHT, SECONDARY_SIZE};

pub const NOT_SENT_DIVIDER_SELECTOR: &str = "chat-not-sent-divider";
/// The title of the report of a regeneration that failed.
const REGENERATE_FAILED_TITLE: &str = "The summary could not be regenerated";
const NOT_SENT_LABEL: &str = "Messages above are not sent to the model";
/// The lines a Summary shows until it is expanded.
const COLLAPSED_LINES: usize = 2;
/// How faint the messages above the last Summary are drawn.
pub(super) const UNSENT_OPACITY: f32 = 0.55;
const DIVIDER_GAP: Pixels = px(8.);
const DIVIDER_PADDING_Y: Pixels = px(8.);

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
        condensed_count(self.messages().iter().map(|message| message.role))
    }

    /// Whether the line between the last Summary and the messages above it is drawn, over the row
    /// of that Summary.
    pub(super) fn shows_not_sent_divider(&self) -> bool {
        self.open.unsent > 0
    }

    /// Whether the Summary at row `index` shows all of its text.
    pub fn is_summary_expanded(&self, index: usize) -> bool {
        self.look(index).is_some_and(|look| look.expanded)
    }

    fn toggle_summary(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(node_id) = self.message_node(index) else {
            return;
        };
        self.hold_row(index);
        let expanded = &mut self.look_mut(node_id).expanded;
        *expanded = !*expanded;
        cx.notify();
    }

    /// The line between the last Summary and the messages above it.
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
            .child(div().min_w_0().text_center().child(NOT_SENT_LABEL))
            .child(rule())
    }

    pub(super) fn summary_heading(cx: &Context<Self>) -> Div {
        div()
            .text_size(cx.theme().font_size)
            .font_semibold()
            .child(role_name(Role::Summary))
    }

    /// Why the last regeneration of the Summary at row `index` failed, in the room the row keeps
    /// free under its text, so that it moves nothing.
    pub(super) fn summary_failure_part(&self, index: usize) -> Option<AnyElement> {
        let failure = self.look(index)?.summary_failure.as_ref()?;
        let line = summed_up_line(
            summary_failure_selector(index),
            REGENERATE_FAILED_TITLE,
            format!("Not regenerated. {}", failure.reason).into(),
            failure.report.clone(),
            Tone::Failed,
        );
        let room = kept_line(Some(line)).absolute().top_full().left_0();
        Some(room.into_any_element())
    }

    /// Finds out whether the Summary at row `index`, which is about to be laid out collapsed, is cut
    /// short, so that it has its toggle from the first frame on.
    pub(super) fn sync_summary_cut(&mut self, index: usize, window: &mut Window, cx: &mut App) {
        let (Some(message), Some(list)) = (self.messages().get(index), self.list_bounds) else {
            return;
        };
        let (Some(node_id), Role::Summary) = (message.node_id, message.role) else {
            return;
        };
        if self.is_summary_expanded(index) {
            return;
        }
        let text = StyledText::new(message.text.clone());
        let layout = text.layout().clone();
        let row = row_box(cx).child(summary_text(text, false).flex_1().min_w_0());
        let row = in_column(row, self.chat_width).into_any_element();
        height_of(row, self.list.viewport(list).size.width, window, cx);
        let cut = layout.text() != message.text;
        if cut != self.is_summary_cut(index) {
            self.look_mut(node_id).cut = cut;
        }
    }

    /// Whether the Summary at row `index` was cut short when last laid out collapsed. Its toggle is
    /// offered only then, or while it is expanded.
    pub fn is_summary_cut(&self, index: usize) -> bool {
        self.look(index).is_some_and(|look| look.cut)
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
        let mut parts = vec![
            summary_text(StyledText::new(text.to_owned()), expanded)
                .debug_selector(|| body_selector(index))
                .into_any_element(),
        ];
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
}

/// The text of a Summary, cut to its first lines unless `expanded`.
fn summary_text(text: StyledText, expanded: bool) -> Div {
    div()
        .text_size(MESSAGE_BODY_SIZE)
        .line_height(MESSAGE_LINE_HEIGHT)
        .when(!expanded, |body| {
            body.line_clamp(COLLAPSED_LINES).text_ellipsis()
        })
        .child(text)
}
