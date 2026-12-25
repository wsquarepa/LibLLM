//! A radio group that is one tab stop, the chosen option, inside which the arrow keys move the
//! choice and the focus together (ADR-0011).

use gpui::{
    App, Context, FocusHandle, Orientation, Pixels, Role, SharedString, Window, div, prelude::*, px,
};
use gpui_base::Radio;
use gpui_component::ActiveTheme as _;

use crate::keyboard::{CursorDirection, NextItem, PreviousItem, RADIO_CONTEXT, cursor_step};
use crate::theme;
use crate::tooltip::tooltipped;

const RADIO_GAP: Pixels = px(12.);
const RADIO_LABEL_GAP: Pixels = px(8.);
const RADIO_SIZE: Pixels = px(16.);
const RADIO_DOT_SIZE: Pixels = px(6.);

/// One option of a radio group.
pub(crate) struct RadioOption {
    /// Unique within the group.
    pub(crate) id: &'static str,
    pub(crate) label: &'static str,
    /// Names the option's button so headless tests can click it.
    pub(crate) selector: &'static str,
    /// What the option does, where its label does not say.
    pub(crate) tooltip: Option<&'static str>,
}

/// A horizontal radio group of `options`, labelled `label` for assistive technology, with the
/// option at `chosen` checked. `focus` holds one handle per option, in order, which the owner
/// keeps across renders. Clicking an option, or an arrow key moving onto it, calls `choose`
/// with its position.
pub(crate) fn radio_group<V: 'static>(
    id: &'static str,
    label: &'static str,
    options: &[RadioOption],
    chosen: usize,
    focus: &[FocusHandle],
    choose: fn(&mut V, usize, &mut Context<V>),
    cx: &Context<V>,
) -> impl IntoElement + use<V> {
    let count = options.len();
    let neighbour = |position: usize, direction: CursorDirection| {
        cursor_step(Some(position), count, direction)
            .and_then(|to| focus.get(to).map(|handle| (to, handle.clone())))
    };
    let radios = options
        .iter()
        .zip(focus)
        .enumerate()
        .map(|(position, (option, handle))| {
            let checked = position == chosen;
            let selector = option.selector;
            let previous = neighbour(position, CursorDirection::Previous);
            let next = neighbour(position, CursorDirection::Next);
            let this = cx.entity().downgrade();
            let radio = Radio::new(option.id)
                .track_focus(handle)
                // Only the chosen option is a tab stop; the arrows reach the others.
                .tab_stop(checked)
                .checked(checked)
                .set_position(position + 1, count)
                .accessibility_label(option.label)
                .debug_selector(move || selector.to_owned())
                .key_context(RADIO_CONTEXT)
                .on_action(cx.listener(move |view, _: &PreviousItem, window, cx| {
                    move_choice(view, previous.as_ref(), choose, window, cx);
                }))
                .on_action(cx.listener(move |view, _: &NextItem, window, cx| {
                    move_choice(view, next.as_ref(), choose, window, cx);
                }))
                .on_change(move |_, _, _, cx| {
                    this.update(cx, |view, cx| choose(view, position, cx)).ok();
                })
                .flex()
                .items_center()
                .gap(RADIO_LABEL_GAP)
                .rounded(cx.theme().radius)
                .map(|radio| theme::focus_ring(radio, false, cx))
                .focus_visible(|style| theme::focus_ring(style, true, cx))
                .child(radio_indicator(checked, cx))
                .child(option.label);
            let tooltip = option.tooltip.map(SharedString::from);
            tooltipped(format!("{selector}-hint"), tooltip, radio)
        })
        .collect::<Vec<_>>();
    // Not the toolkit's `RadioGroup`, which takes over its radios' tab stop and arrow keys: it
    // picks the stop while laying out and asks for a redraw that gpui ignores during a draw, so
    // until something else redraws, Tab passes over a group that has just appeared. Switch to
    // it, dropping the focus handles and arrow actions here, once it applies the stop in the
    // frame that picks it.
    div()
        .id(id)
        .role(Role::RadioGroup)
        .aria_orientation(Orientation::Horizontal)
        .aria_label(label)
        .flex()
        .flex_wrap()
        .gap(RADIO_GAP)
        .children(radios)
}

/// Takes the focus and the choice to `to`, the option beside the focused one, if there is one.
fn move_choice<V: 'static>(
    view: &mut V,
    to: Option<&(usize, FocusHandle)>,
    choose: fn(&mut V, usize, &mut Context<V>),
    window: &mut Window,
    cx: &mut Context<V>,
) {
    if let Some((position, handle)) = to {
        window.focus(handle, cx);
        choose(view, *position, cx);
    }
}

/// The circle of a radio button, filled with a dot when it is chosen.
fn radio_indicator(checked: bool, cx: &App) -> impl IntoElement + use<> {
    let theme = cx.theme();
    div()
        .flex()
        .items_center()
        .justify_center()
        .size(RADIO_SIZE)
        .flex_shrink_0()
        .rounded_full()
        .border_1()
        .border_color(if checked {
            theme.primary
        } else {
            // As the toolkit edges an unchecked box: the input's edge all but vanishes.
            theme.muted_foreground
        })
        .when(checked, |circle| {
            circle.bg(theme.primary).child(
                div()
                    .size(RADIO_DOT_SIZE)
                    .rounded_full()
                    .bg(theme.primary_foreground),
            )
        })
}
