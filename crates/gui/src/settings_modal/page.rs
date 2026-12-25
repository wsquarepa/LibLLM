//! Settings' page: the header with the breadcrumb, and the grouped rows below it.

use gpui::{Context, Div, Pixels, div, prelude::*, px};
use gpui_component::{ActiveTheme as _, StyledExt as _, h_flex, v_flex};

use super::catalog::BACKUPS_HEADING;
use super::rows::Divider;
use super::{
    BODY_PADDING_Y, BREADCRUMB_SELECTOR, CLOSE_SELECTOR, EMPTY_SEARCH_SELECTOR, PAGE_PADDING_X,
    Row, RowStatus, SettingsModal,
};
use crate::dialog_controls::{CONTROL_SIZE, close_button, header_bar, page};
use crate::feedback_line::feedback_line;
use crate::theme::type_scale::{BASE_LINE_HEIGHT, HEADING_SIZE, SECONDARY_SIZE};

/// Names the line of the header for what no row owns.
pub const NOTICE_SELECTOR: &str = "settings-notice";
const HEADER_GAP: Pixels = px(8.);
const CRUMB_GAP: Pixels = px(4.);
/// Between a heading and its rows, and between rows.
const BODY_GAP: Pixels = px(4.);
const GROUP_GAP: Pixels = px(16.);

impl SettingsModal {
    pub(super) fn header(&self, cx: &Context<Self>) -> impl IntoElement {
        // What leads to the shown page is cut short before the page's own name.
        let trail = self.breadcrumb(cx);
        let (leading, name) = trail
            .rsplit_once(" / ")
            .map_or((None, trail.as_str()), |(leading, name)| {
                (Some(format!("{leading} /")), name)
            });
        let title = h_flex()
            .debug_selector(|| BREADCRUMB_SELECTOR.to_owned())
            .min_w_0()
            .gap(CRUMB_GAP)
            .text_size(HEADING_SIZE)
            .children(leading.map(|leading| {
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(cx.theme().muted_foreground)
                    .child(leading)
            }))
            .child(
                div()
                    .flex_shrink_0()
                    .max_w_full()
                    .truncate()
                    .font_semibold()
                    .child(name.to_owned()),
            );
        header_bar(title, close_button(CLOSE_SELECTOR, cx), cx)
            .relative()
            .px(PAGE_PADDING_X)
            .border_b_0()
            // In the room below the breadcrumb, beside the close button, so that the page stays.
            .children(self.header_message().map(|RowStatus { text, tone }| {
                div()
                    .absolute()
                    .bottom_0()
                    .left(PAGE_PADDING_X)
                    .right(PAGE_PADDING_X + CONTROL_SIZE + HEADER_GAP)
                    .child(feedback_line(NOTICE_SELECTOR, "Settings", text, tone))
            }))
    }

    /// Rows that share a heading, under it, with a divider between one row and the next. `rows`
    /// must not be empty.
    fn group(&self, rows: &[Row], cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let rows_heading = rows[0].heading();
        // Said once for the rows below that it disables.
        let notice = (rows_heading == Some(BACKUPS_HEADING))
            .then(|| self.index_notice_line())
            .flatten()
            .map(|notice| div().flex_1().min_w_0().child(notice));
        let heading = rows_heading.map(|heading| {
            let title = div()
                .flex_shrink_0()
                .debug_selector(move || format!("settings-heading-{heading}"))
                .text_base()
                .line_height(BASE_LINE_HEIGHT)
                .font_semibold()
                .child(heading);
            // As tall as the title, so that a notice beside it moves nothing.
            h_flex()
                .h(BASE_LINE_HEIGHT)
                .gap(HEADER_GAP)
                .child(title)
                .children(notice)
        });
        let last = rows.len() - 1;
        let rows = rows
            .iter()
            .enumerate()
            .map(|(at, &row)| {
                let divider = if at < last {
                    Divider::Below
                } else {
                    Divider::Omitted
                };
                self.row(row, divider, cx)
            })
            .collect::<Vec<_>>();
        v_flex().gap(BODY_GAP).children(heading).children(rows)
    }

    pub(super) fn content(&self, cx: &mut Context<Self>) -> Div {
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
        let content = v_flex()
            // The padding also keeps the controls' focus rings clear of the scroll area's clip.
            .px(PAGE_PADDING_X)
            .py(BODY_PADDING_Y)
            .gap(GROUP_GAP)
            .children(groups)
            .children(empty);
        page("settings-content", &self.scroll, content)
    }
}
