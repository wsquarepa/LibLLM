//! The card that stands for a Character or a Persona: a bordered tile holding the rounded 2:3
//! picture with the name below. The caller gives it a width and says what state it is in, and
//! adds the id, role and handlers that make it a control. No state changes a card's size or moves
//! what it draws.

use gpui::{App, Div, Pixels, SharedString, StyledText, TextLayout, div, prelude::*, px};
use gpui_component::{ActiveTheme as _, Icon, IconName, Sizable as _, StyledExt as _};

use crate::portrait::{Face, PORTRAIT_ASPECT, face_tile};
use crate::theme::type_scale::{SUPPORTING_LINE_HEIGHT, SUPPORTING_SIZE};

/// Names the badge on a picked card so headless tests can find it.
pub const PICKED_BADGE_SELECTOR: &str = "portrait-card-picked-badge";

const PICTURE_WIDTH: Pixels = px(72.);
const PICTURE_RADIUS: Pixels = px(12.);
/// From the card's outer edge, which its border is inside of, to what it draws.
const INSET: Pixels = px(10.);
const GAP: Pixels = px(6.);
const BORDER: Pixels = px(1.);
const HIGHLIGHT_BORDER: Pixels = px(2.);
const BADGE_SIZE: Pixels = px(20.);
/// From the badge to the card's outer top and right edges.
const BADGE_INSET: Pixels = px(6.);
const BADGE_ICON_SIZE: Pixels = px(12.);
/// The width of a card that hugs its picture.
pub(crate) const SNUG_WIDTH: Pixels = px(2. * 10. + 72.);
/// The height of a card: both insets, the picture, the gap and the name.
pub(crate) const HEIGHT: Pixels = px(2. * 10. + 72. * PORTRAIT_ASPECT + 6. + 18.);

/// What a card shows of itself besides its object. The cursor is a heavier frame and a choice a
/// frame in the primary colour, so that a card shows either or both.
#[derive(Clone, Copy, Debug)]
pub(crate) struct CardState {
    /// The keyboard cursor is on the card, which is the one Enter acts on.
    pub(crate) highlighted: bool,
    /// In a grid that picks cards apart from its cursor, whether this one is picked. `None`
    /// makes the card at the cursor the chosen one.
    pub(crate) mark: Option<bool>,
}

/// The tile for `name` at `width`, and the layout of the name under its picture, which tells
/// whether it was cut off. A missing picture draws the name's monogram.
pub(crate) fn portrait_card(
    name: &str,
    face: Face,
    width: Pixels,
    state: CardState,
    cx: &App,
) -> (Div, TextLayout) {
    let theme = cx.theme();
    let name = SharedString::from(name.to_owned());
    let shown = StyledText::new(name.clone());
    let layout = shown.layout().clone();
    let picked = state.mark == Some(true);
    let border = if state.highlighted {
        HIGHLIGHT_BORDER
    } else {
        BORDER
    };
    // A cursor alone is drawn weaker than a choice, so that a card it only passes over does not
    // look chosen.
    let border_color = if state.mark.unwrap_or(state.highlighted) {
        theme.primary
    } else if state.highlighted {
        theme.muted_foreground
    } else {
        theme.border
    };
    let card = div()
        .relative()
        .flex()
        .flex_col()
        .items_center()
        .w(width)
        .flex_shrink_0()
        .gap(GAP)
        .border(border)
        .border_color(border_color)
        .p(INSET - border)
        .rounded(theme.radius_lg)
        .cursor_pointer()
        .when(picked, |card| card.bg(theme.accent))
        .hover(|card| card.bg(theme.accent))
        .child(face_tile(&name, face, PICTURE_WIDTH, PICTURE_RADIUS, cx))
        .child(
            div()
                .w_full()
                .text_center()
                .text_size(SUPPORTING_SIZE)
                .line_height(SUPPORTING_LINE_HEIGHT)
                .font_medium()
                .truncate()
                .child(shown),
        )
        .when(picked, |card| {
            card.child(picked_badge(BADGE_INSET - border, cx))
        });
    (card, layout)
}

/// The badge of a pick, `inset` from the inside of the card's top and right borders.
fn picked_badge(inset: Pixels, cx: &App) -> impl IntoElement + use<> {
    div()
        .debug_selector(|| PICKED_BADGE_SELECTOR.to_owned())
        .absolute()
        .top(inset)
        .right(inset)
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
