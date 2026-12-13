//! Settings' page: the header with the breadcrumb, and the grouped rows below it.

use gpui::{Context, FontWeight, HighlightStyle, Pixels, StyledText, div, prelude::*, px};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{
    ActiveTheme as _, Disableable as _, IconName, Sizable as _, StyledExt as _, h_flex, v_flex,
};

use super::{
    BODY_PADDING_Y, BREADCRUMB_SELECTOR, CLOSE_SELECTOR, EMPTY_SEARCH_SELECTOR, PAGE_PADDING_X,
    Row, SETTINGS_BACK_SELECTOR, SettingsModal,
};
use crate::dialog_controls::close_button;
use crate::feedback_line::{Tone, feedback_line};
use crate::theme::type_scale::{BASE_LINE_HEIGHT, HEADING_SIZE, SECONDARY_SIZE};

/// Names the line of the header that says why something did not happen.
pub const ERROR_SELECTOR: &str = "settings-error";
const HEADER_HEIGHT: Pixels = px(56.);
const HEADER_GAP: Pixels = px(8.);
/// Between a heading and its rows, and between rows.
const BODY_GAP: Pixels = px(4.);
const GROUP_GAP: Pixels = px(16.);

impl SettingsModal {
    pub(super) fn header(&self, cx: &Context<Self>) -> impl IntoElement {
        let back = self.passkey_form.is_some().then(|| {
            div()
                .debug_selector(|| SETTINGS_BACK_SELECTOR.to_owned())
                .child(
                    Button::new("settings-back")
                        .small()
                        .ghost()
                        .icon(IconName::ArrowLeft)
                        .label("Back")
                        .disabled(self.is_changing_passkey(cx))
                        .on_click(cx.listener(|view, _, _, cx| view.leave_passkey_form(cx))),
                )
        });
        let trail = self.breadcrumb();
        // What leads to the shown page is muted; the page's own name is not.
        let name_start = trail.rfind('/').map_or(0, |slash| slash + 1);
        let highlights = [
            (
                0..name_start,
                HighlightStyle {
                    color: Some(cx.theme().muted_foreground),
                    ..Default::default()
                },
            ),
            (
                name_start..trail.len(),
                HighlightStyle {
                    font_weight: Some(FontWeight::SEMIBOLD),
                    ..Default::default()
                },
            ),
        ];
        h_flex()
            .relative()
            .flex_shrink_0()
            .justify_between()
            .h(HEADER_HEIGHT)
            .px(PAGE_PADDING_X)
            .gap(HEADER_GAP)
            .child(
                h_flex()
                    .flex_shrink_0()
                    .gap(HEADER_GAP)
                    .children(back)
                    .child(
                        div()
                            .debug_selector(|| BREADCRUMB_SELECTOR.to_owned())
                            .text_size(HEADING_SIZE)
                            .child(StyledText::new(trail).with_highlights(highlights)),
                    ),
            )
            .child(div().debug_selector(|| CLOSE_SELECTOR.to_owned()).child(
                close_button("settings-close", cx.theme().foreground).on_click(cx.listener(
                    |_, _, window, cx| {
                        window.dispatch_action(Box::new(gpui_component::dialog::Cancel), cx);
                    },
                )),
            ))
            // Why something that no row owns did not happen, in the room below the breadcrumb,
            // which is as wide as the page, so that the page stays.
            .children(self.shown_error().cloned().map(|message| {
                div()
                    .absolute()
                    .bottom_0()
                    .left(PAGE_PADDING_X)
                    .right(PAGE_PADDING_X)
                    .child(feedback_line(
                        ERROR_SELECTOR,
                        "Settings",
                        message,
                        Tone::Failed,
                        cx,
                    ))
            }))
    }

    /// Rows that share a heading, under it. `rows` must not be empty.
    fn group(&self, rows: &[Row], cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let heading = rows[0].heading();
        let rows = rows
            .iter()
            .map(|&row| self.row(row, cx))
            .collect::<Vec<_>>();
        v_flex()
            .gap(BODY_GAP)
            .child(
                div()
                    .debug_selector(move || format!("settings-heading-{heading}"))
                    .text_base()
                    .line_height(BASE_LINE_HEIGHT)
                    .font_semibold()
                    .child(heading),
            )
            .children(rows)
    }

    pub(super) fn content(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let has_query = !self.query(cx).is_empty();
        let sections = self.visible_rows(cx);
        let empty = sections.is_empty().then(|| {
            div()
                .debug_selector(|| EMPTY_SEARCH_SELECTOR.to_owned())
                .text_color(cx.theme().muted_foreground)
                .child("No settings match")
        });
        let groups = sections
            .into_iter()
            .map(|(section, rows)| {
                let section_label = has_query.then(|| {
                    div()
                        .text_size(SECONDARY_SIZE)
                        .font_medium()
                        .text_color(cx.theme().muted_foreground)
                        .child(section.label())
                });
                let groups = rows
                    .chunk_by(|a, b| a.heading() == b.heading())
                    .map(|group| self.group(group, cx))
                    .collect::<Vec<_>>();
                v_flex()
                    .gap(GROUP_GAP)
                    .children(section_label)
                    .children(groups)
            })
            .collect::<Vec<_>>();
        v_flex()
            .id("settings-content")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            // The padding also keeps the controls' focus rings clear of the scroll area's clip.
            .px(PAGE_PADDING_X)
            .py(BODY_PADDING_Y)
            .gap(GROUP_GAP)
            .children(groups)
            .children(empty)
    }
}
