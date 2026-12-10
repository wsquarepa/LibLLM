//! One line of feedback drawn in room the layout already has, so that saying something moves
//! nothing.

use gpui::{
    App, Div, ElementId, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Role,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{ActiveTheme as _, Sizable as _, h_flex};

use crate::app_view::feedback;
use crate::theme::type_scale::{SECONDARY_SIZE, SUPPORTING_LINE_HEIGHT};

const DETAILS_GAP: Pixels = px(8.);

/// What a line of feedback says, which decides its colour and whether it offers Details.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tone {
    /// Progress, or an outcome with nothing wrong. Details only for a report of several lines.
    Quiet,
    /// Nothing failed, but it can be too long for the line, so Details always shows all of it.
    Long,
    Failed,
}

/// Names the Details button of the line named `selector`.
pub(crate) fn details_selector(selector: &str) -> String {
    format!("{selector}-details")
}

/// The first line of `text`, cut off when too long, named `selector`. Details, offered as `tone`
/// says and for a text of several lines, shows all of it in a dialog titled `title`.
pub(crate) fn feedback_line(
    selector: impl Into<SharedString>,
    title: &'static str,
    text: impl Into<SharedString>,
    tone: Tone,
    cx: &App,
) -> Stateful<Div> {
    let text = text.into();
    let summary = SharedString::from(text.lines().next().unwrap_or_default().to_owned());
    summed_up_line(selector, title, summary, text, tone, cx)
}

/// [`feedback_line`] for a `report` that `summary` sums up better than its first line does.
pub(crate) fn summed_up_line(
    selector: impl Into<SharedString>,
    title: &'static str,
    summary: SharedString,
    report: SharedString,
    tone: Tone,
    cx: &App,
) -> Stateful<Div> {
    let selector = selector.into();
    let details = details_selector(&selector);
    let has_details = tone != Tone::Quiet || report.lines().nth(1).is_some();
    let theme = cx.theme();
    h_flex()
        .id(ElementId::Name(selector.clone()))
        .debug_selector(move || selector.to_string())
        .role(if tone == Tone::Failed {
            Role::Alert
        } else {
            Role::Status
        })
        .aria_label(report.clone())
        .w_full()
        .min_w_0()
        .gap(DETAILS_GAP)
        .text_size(SECONDARY_SIZE)
        .line_height(SUPPORTING_LINE_HEIGHT)
        .text_color(if tone == Tone::Failed {
            theme.danger
        } else {
            theme.muted_foreground
        })
        .child(div().min_w_0().truncate().child(summary))
        .when(has_details, |line| {
            let selector = details.clone();
            line.child(
                div()
                    .debug_selector(move || selector)
                    .flex_shrink_0()
                    .child(
                        Button::new(SharedString::from(details))
                            .link()
                            .xsmall()
                            .label("Details")
                            .accessibility_label(format!("Details of {title}"))
                            .on_click(move |_, window, cx| {
                                feedback::show_report(title, report.clone(), window, cx);
                            }),
                    ),
            )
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
