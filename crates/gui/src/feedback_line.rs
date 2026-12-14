//! One line of feedback drawn in room the layout already has, so that saying something moves
//! nothing.

use gpui::{
    AnyElement, App, Div, ElementId, InteractiveElement as _, IntoElement, ParentElement as _,
    Pixels, RenderOnce, Role, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _,
    StyledText, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{ActiveTheme as _, h_flex};

use crate::cut_text::watch_cut;
use crate::dialog_controls::details_button;
use crate::theme::type_scale::{SECONDARY_SIZE, SUPPORTING_LINE_HEIGHT};

const DETAILS_GAP: Pixels = px(8.);

/// What a line of feedback says, which decides its colour.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tone {
    /// Progress, or an outcome with nothing wrong.
    Quiet,
    Failed,
}

/// Names the Details button of the line named `selector`.
pub(crate) fn details_selector(selector: &str) -> String {
    format!("{selector}-details")
}

/// The first line of `text`, cut off when too long, named `selector`. When that is not all of it,
/// Details shows the whole in a dialog titled `title`.
pub(crate) fn feedback_line(
    selector: impl Into<SharedString>,
    title: &'static str,
    text: impl Into<SharedString>,
    tone: Tone,
) -> FeedbackLine {
    let text = text.into();
    let summary = SharedString::from(text.lines().next().unwrap_or_default().to_owned());
    summed_up_line(selector, title, summary, text, tone)
}

/// [`feedback_line`] for a `report` that `summary` sums up better than its first line does.
pub(crate) fn summed_up_line(
    selector: impl Into<SharedString>,
    title: &'static str,
    summary: SharedString,
    report: SharedString,
    tone: Tone,
) -> FeedbackLine {
    FeedbackLine {
        selector: selector.into(),
        title,
        summary,
        report,
        tone,
        action: None,
    }
}

#[derive(IntoElement)]
pub(crate) struct FeedbackLine {
    selector: SharedString,
    title: &'static str,
    summary: SharedString,
    report: SharedString,
    tone: Tone,
    action: Option<AnyElement>,
}

impl FeedbackLine {
    /// Puts `action` after the text.
    pub(crate) fn action(mut self, action: Option<AnyElement>) -> Self {
        self.action = action;
        self
    }
}

impl RenderOnce for FeedbackLine {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let selector = self.selector;
        let details = details_selector(&selector).into();
        let theme = cx.theme();
        let line = h_flex()
            .id(ElementId::Name(selector.clone()))
            .debug_selector(move || selector.to_string())
            .role(if self.tone == Tone::Failed {
                Role::Alert
            } else {
                Role::Status
            })
            // What the line shows and no more: it is read out as soon as it appears, and Details
            // holds the rest.
            .aria_label(self.summary.clone())
            .w_full()
            .min_w_0()
            .gap(DETAILS_GAP)
            .text_size(SECONDARY_SIZE)
            .line_height(SUPPORTING_LINE_HEIGHT)
            .text_color(if self.tone == Tone::Failed {
                theme.danger
            } else {
                theme.muted_foreground
            });
        let room = div().min_w_0().truncate();
        let report = Report {
            details_selector: details,
            title: self.title,
            text: self.report,
        };
        with_details(line, room, self.summary, report, window, cx).children(self.action)
    }
}

/// The whole of what a line sums up, which Details opens under the heading `title`.
pub(crate) struct Report {
    pub(crate) details_selector: SharedString,
    pub(crate) title: &'static str,
    pub(crate) text: SharedString,
}

/// `line` with `summary` in `room`, which clamps it, and then Details, only when the `report` says
/// more than the summary or the summary is cut short.
pub(crate) fn with_details(
    line: Stateful<Div>,
    room: Div,
    summary: SharedString,
    report: Report,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let cut = window.use_keyed_state(report.details_selector.clone(), cx, |_, _| false);
    let is_cut = *cut.read(cx);
    let shown = StyledText::new(summary.clone());
    let watch = watch_cut(
        shown.layout().clone(),
        summary.clone(),
        is_cut,
        move |now_cut, cx| {
            cut.update(cx, |cut, cx| {
                *cut = now_cut;
                cx.notify();
            });
        },
    );
    line.child(room.child(shown))
        .child(watch)
        .when(is_cut || report.text != summary, |line| {
            line.child(details_button(
                report.details_selector,
                report.title,
                report.text,
            ))
        })
}

/// A line kept for `message` whether or not there is one.
pub(crate) fn kept_line(message: Option<impl IntoElement>) -> Div {
    div()
        .w_full()
        .min_w_0()
        .h(SUPPORTING_LINE_HEIGHT)
        .flex_shrink_0()
        .children(message)
}

/// `label` with `message` in the room to its right, which adds no height.
pub(crate) fn beside(label: impl IntoElement, message: Option<impl IntoElement>) -> Div {
    h_flex()
        .w_full()
        .gap(DETAILS_GAP)
        .child(div().flex_shrink_0().child(label))
        .child(
            div()
                .relative()
                .flex_1()
                .min_w_0()
                .self_stretch()
                .children(message.map(|message| {
                    h_flex()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left_0()
                        .right_0()
                        .child(message)
                })),
        )
}
