//! The grey panel beside a step's grid, which describes one card.

use std::sync::Arc;

use gpui::{
    AnyElement, App, Context, Div, Entity, Image, Pixels, SharedString, Window, div, prelude::*, px,
};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::text::TextViewState;
use gpui_component::{ActiveTheme as _, StyledExt as _, h_flex, v_flex};

use super::{NewChatWizard, WIZARD_DETAIL_SELECTOR};
use crate::markdown::read_only_markdown;
use crate::portrait::rounded_portrait;
use crate::theme;
use crate::theme::type_scale::{HEADING_SIZE, SUPPORTING_SIZE};

pub(super) const WIDTH: Pixels = px(280.);
const PADDING: Pixels = px(16.);
const GAP: Pixels = px(10.);
const PICTURE_WIDTH: Pixels = px(48.);
const PICTURE_RADIUS: Pixels = px(10.);
const SMALL_PICTURE_WIDTH: Pixels = px(24.);
const SMALL_PICTURE_RADIUS: Pixels = px(5.);
const MESSAGE_GAP: Pixels = px(8.);
const DIVIDER_HEIGHT: Pixels = px(1.);

/// The panel with `contents` in it. `id` keeps one card's scroll position apart from another's.
pub(super) fn panel(id: SharedString, contents: Vec<AnyElement>, cx: &App) -> Div {
    div()
        .debug_selector(|| WIZARD_DETAIL_SELECTOR.to_owned())
        .w(WIDTH)
        .h_full()
        .flex_shrink_0()
        .bg(cx.theme().muted)
        .border_l_1()
        .border_color(cx.theme().border)
        .child(
            v_flex()
                .p(PADDING)
                .gap(GAP)
                .children(contents)
                .overflow_y_scrollbar()
                .id(id),
        )
}

/// The panel's line when there is no card to describe.
pub(super) fn hint(text: &'static str, cx: &App) -> Div {
    div()
        .text_size(SUPPORTING_SIZE)
        .text_color(cx.theme().muted_foreground)
        .child(text)
}

/// The card's picture and name, with any `remarks` under the name.
pub(super) fn identity(name: &str, picture: Option<Arc<Image>>, remarks: Vec<AnyElement>) -> Div {
    h_flex()
        .flex_shrink_0()
        .gap(GAP)
        .child(rounded_portrait(
            name,
            picture,
            PICTURE_WIDTH,
            PICTURE_RADIUS,
        ))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .text_size(HEADING_SIZE)
                        .font_semibold()
                        .child(name.to_owned()),
                )
                .children(remarks),
        )
}

/// The markdown in `text`, or `missing` without any.
pub(super) fn body_text(
    text: Option<&Entity<TextViewState>>,
    missing: &'static str,
    window: &Window,
    cx: &Context<NewChatWizard>,
) -> Div {
    match text {
        Some(text) => markdown_text(text, window, cx),
        None => div().text_size(SUPPORTING_SIZE).child(missing),
    }
}

fn markdown_text(
    text: &Entity<TextViewState>,
    window: &Window,
    cx: &Context<NewChatWizard>,
) -> Div {
    div().w_full().text_size(SUPPORTING_SIZE).child(
        // Lines the text up with the labels, outside the space its focus ring reserves.
        div()
            .m(-theme::FOCUS_RING_WIDTH)
            .child(read_only_markdown(text, window, cx)),
    )
}

pub(super) fn divider(cx: &App) -> Div {
    div()
        .flex_shrink_0()
        .h(DIVIDER_HEIGHT)
        .w_full()
        .bg(cx.theme().border)
}

/// A first message beside the small picture of who says it.
pub(super) fn first_message(
    name: &str,
    picture: Option<Arc<Image>>,
    message: &Entity<TextViewState>,
    window: &Window,
    cx: &Context<NewChatWizard>,
) -> Div {
    h_flex()
        .items_start()
        .gap(MESSAGE_GAP)
        .child(rounded_portrait(
            name,
            picture,
            SMALL_PICTURE_WIDTH,
            SMALL_PICTURE_RADIUS,
        ))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_color(cx.theme().muted_foreground)
                .child(markdown_text(message, window, cx)),
        )
}
