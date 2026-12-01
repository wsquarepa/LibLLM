//! The card that stands for a Character or a Persona: a bordered tile holding the rounded 2:3
//! picture with the name below. The caller gives it a width and says what state it is in, and
//! adds the id, role and handlers that make it a control.

use std::sync::Arc;

use gpui::{App, Div, Image, Pixels, SharedString, div, prelude::*, px};
use gpui_component::{ActiveTheme as _, Icon, IconName, Sizable as _, StyledExt as _};

use crate::portrait::{MonogramText, PORTRAIT_ASPECT, rounded_portrait};
use crate::theme::type_scale::SUPPORTING_SIZE;

/// Names the badge on a picked card so headless tests can find it.
pub const PICKED_BADGE_SELECTOR: &str = "portrait-card-picked-badge";

const PICTURE_WIDTH: Pixels = px(72.);
const PICTURE_RADIUS: Pixels = px(12.);
const PADDING: Pixels = px(8.);
const GAP: Pixels = px(6.);
const NAME_LINE_HEIGHT: Pixels = px(18.);
const MARKED_BORDER: Pixels = px(2.);
const BADGE_SIZE: Pixels = px(20.);
/// From the badge to the inside of the card's top and right borders.
const BADGE_INSET: Pixels = px(4.);
const BADGE_ICON_SIZE: Pixels = px(12.);
/// The height of a selected or picked card, the tallest, for layouts with rows of fixed height:
/// both borders, both paddings, the picture, the gap and the name.
pub(crate) const MAX_HEIGHT: Pixels = px(2. * 2. + 2. * 8. + 72. * PORTRAIT_ASPECT + 6. + 18.);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CardState {
    Rest,
    /// The card a keyboard cursor or a selection is on.
    Selected,
    /// Selected, and badged as a choice the user made.
    Picked,
}

/// The tile for `name` at `width`. A missing picture draws the name's monogram.
pub(crate) fn portrait_card(
    name: &str,
    picture: Option<Arc<Image>>,
    width: Pixels,
    state: CardState,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    let name = SharedString::from(name.to_owned());
    div()
        .relative()
        .flex()
        .flex_col()
        .items_center()
        .w(width)
        .flex_shrink_0()
        .gap(GAP)
        .p(PADDING)
        .rounded(theme.radius_lg)
        .cursor_pointer()
        .map(|card| match state {
            CardState::Rest => card.border_1().border_color(theme.border),
            CardState::Selected | CardState::Picked => card
                .border(MARKED_BORDER)
                .border_color(theme.primary)
                .bg(theme.accent),
        })
        .hover(|card| card.bg(theme.accent))
        .child(rounded_portrait(
            &name,
            picture,
            PICTURE_WIDTH,
            PICTURE_RADIUS,
            MonogramText::scaled(PICTURE_WIDTH),
        ))
        .child(
            div()
                .w_full()
                .text_center()
                .text_size(SUPPORTING_SIZE)
                .line_height(NAME_LINE_HEIGHT)
                .font_medium()
                .truncate()
                .child(name),
        )
        .when(state == CardState::Picked, |card| {
            card.child(picked_badge(cx))
        })
}

fn picked_badge(cx: &App) -> impl IntoElement + use<> {
    div()
        .debug_selector(|| PICKED_BADGE_SELECTOR.to_owned())
        .absolute()
        .top(BADGE_INSET)
        .right(BADGE_INSET)
        .size(BADGE_SIZE)
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(cx.theme().primary)
        .child(
            Icon::new(IconName::Check)
                .with_size(BADGE_ICON_SIZE)
                .text_color(cx.theme().primary_foreground),
        )
}
