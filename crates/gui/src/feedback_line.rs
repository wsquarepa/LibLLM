//! One line of feedback drawn in room the layout already has, so that saying something moves
//! nothing.

use gpui::{
    AnyElement, App, Div, ElementId, InteractiveElement as _, IntoElement, ParentElement as _,
    Pixels, RenderOnce, Role, SharedString, StatefulInteractiveElement as _, Styled as _,
    StyledText, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{ActiveTheme as _, Sizable as _, h_flex};

use crate::app_view::feedback::{show_code_report, show_report};
use crate::cut_text::watch_cut;
use crate::theme::type_scale::{SECONDARY_SIZE, SUPPORTING_LINE_HEIGHT, SUPPORTING_SIZE};

const DETAILS_GAP: Pixels = px(8.);
/// Two of these lines fit in the height of a control.
const CUT_LINE_HEIGHT: Pixels = px(15.);
/// How far the letters of the last line reach below it, where the clamp would cut them.
const CUT_LINE_DESCENT: Pixels = px(1.);

/// What a line of feedback says, which decides its colour.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tone {
    /// Progress, or an outcome with nothing wrong.
    Quiet,
    /// Something to set right that stops nothing from being saved.
    Warning,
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
        two_lines: false,
        action: None,
        spoken: None,
        show: show_report,
    }
}

/// `text` as it is, for a room of fixed height such as that beside the buttons of a dialog's
/// footer: see [`FeedbackLine::two_lines`].
pub(crate) fn cut_line(
    selector: &'static str,
    title: &'static str,
    text: SharedString,
    tone: Tone,
) -> FeedbackLine {
    summed_up_line(selector, title, text.clone(), text, tone).two_lines()
}

#[derive(IntoElement)]
pub(crate) struct FeedbackLine {
    selector: SharedString,
    title: &'static str,
    summary: SharedString,
    report: SharedString,
    tone: Tone,
    two_lines: bool,
    action: Option<AnyElement>,
    spoken: Option<SharedString>,
    /// Opens the whole report, for Details.
    show: fn(&'static str, SharedString, &mut Window, &mut App),
}

impl FeedbackLine {
    /// Reads out `spoken`, if any, in place of what the line shows, which leans on what stands
    /// beside it.
    pub(crate) fn spoken(mut self, spoken: Option<SharedString>) -> Self {
        self.spoken = spoken;
        self
    }

    /// Puts `action` after the text.
    pub(crate) fn action(mut self, action: Option<AnyElement>) -> Self {
        self.action = action;
        self
    }

    /// Has Details set the report in the code font, for one whose columns must line up.
    pub(crate) fn code_report(mut self) -> Self {
        self.show = show_code_report;
        self
    }

    /// Lets the text take two lines, together no taller than a button, and the line all the room
    /// that the buttons beside it leave.
    pub(crate) fn two_lines(mut self) -> Self {
        self.two_lines = true;
        self
    }
}

impl RenderOnce for FeedbackLine {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            selector,
            title,
            summary,
            report,
            tone,
            two_lines,
            action,
            spoken,
            show,
        } = self;
        let details = SharedString::from(details_selector(&selector));
        let cut = window.use_keyed_state(details.clone(), cx, |_, _| false);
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
        let line = h_flex()
            .id(ElementId::Name(selector.clone()))
            .debug_selector(move || selector.to_string())
            // What the line shows and no more: it is read out as soon as it appears, and Details
            // holds the rest.
            .aria_label(spoken.unwrap_or_else(|| summary.clone()))
            .min_w_0()
            .gap(DETAILS_GAP)
            .map(|line| match tone {
                Tone::Failed => line.role(Role::Alert).text_color(cx.theme().danger),
                Tone::Warning => line.role(Role::Status).text_color(cx.theme().warning),
                Tone::Quiet => line.text_color(cx.theme().muted_foreground),
            });
        let room = div().min_w_0();
        let (line, room) = if two_lines {
            let room = room
                .flex_1()
                .line_clamp(2)
                .text_ellipsis()
                .line_height(CUT_LINE_HEIGHT)
                .pb(CUT_LINE_DESCENT);
            (line.flex_1().text_size(SUPPORTING_SIZE), room)
        } else {
            let line = line
                .when(tone == Tone::Quiet, |line| line.role(Role::Status))
                .w_full()
                .text_size(SECONDARY_SIZE)
                .line_height(SUPPORTING_LINE_HEIGHT);
            (line, room.truncate())
        };
        line.child(room.child(shown))
            .child(watch)
            .when(is_cut || report != summary, |line| {
                line.child(details_button(details, title, report, show))
            })
            .children(action)
    }
}

/// The Details button beside text that does not show all of `report`. It opens the whole of it
/// under the heading `title`.
fn details_button(
    selector: SharedString,
    title: &'static str,
    report: SharedString,
    show: fn(&'static str, SharedString, &mut Window, &mut App),
) -> impl IntoElement {
    let id = selector.clone();
    div()
        .debug_selector(move || selector.to_string())
        .flex_shrink_0()
        .child(
            Button::new(id)
                .link()
                .xsmall()
                .label("Details")
                .accessibility_label(format!("Details of {title}"))
                .on_click(move |_, window, cx| show(title, report.clone(), window, cx)),
        )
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

/// [`kept_line`] for a message of two lines, see [`FeedbackLine::two_lines`].
pub(crate) fn kept_two_lines(message: Option<impl IntoElement>) -> Div {
    h_flex()
        .w_full()
        .min_w_0()
        .h(CUT_LINE_HEIGHT * 2. + CUT_LINE_DESCENT)
        .flex_shrink_0()
        .items_start()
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
