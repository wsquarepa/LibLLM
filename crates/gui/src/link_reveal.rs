//! Brings a link of rendered text into view when Tab moves the focus to it.
//!
//! The toolkit scrolls to a control of its own that a key reaches, as the Copy button of a code
//! block is, but gpui-base 1.1 does not let the links in a text say where they are. They are found
//! here instead: by counting the Tab stops of the text, in the order of the links in its source,
//! and by asking the text where it drew that part of its source. A toolkit whose links report their
//! place as its controls do would replace this module.

use std::cell::Cell;
use std::ops::RangeInclusive;

use gpui::{
    Action, App, Bounds, Entity, FocusHandle, InteractiveElement, KeystrokeEvent, Modifiers,
    Pixels, Window,
};
use gpui_base::text::CaretAffinity;
use gpui_component::text::TextViewState;

use crate::markdown::tab_stops;

/// Asks what is around the focus to show the link that has it. The text the link is in fills in
/// where that is, then what scrolls it scrolls.
#[derive(Action, Clone, Default, PartialEq)]
#[action(no_json, no_register)]
struct RevealLink(Cell<Option<Bounds<Pixels>>>);

/// After a Tab in a window, has a link that got the focus shown.
pub(crate) fn reveal_after_tab(event: &KeystrokeEvent, window: &mut Window, cx: &mut App) {
    let keystroke = &event.keystroke;
    let modifiers = keystroke.modifiers;
    if keystroke.key != "tab" || (modifiers != Modifiers::none() && modifiers != Modifiers::shift())
    {
        return;
    }
    // The key is handled by then.
    window.defer(cx, |window, cx| {
        if let Some(focus) = window.focused(cx) {
            focus.dispatch_action(&RevealLink::default(), window, cx);
        }
    });
}

/// Has `around`, which `text` is drawn in, tell where the links of it are.
pub(crate) fn locates_links<E: InteractiveElement>(around: E, text: &Entity<TextViewState>) -> E {
    let text = text.clone();
    around.on_action(move |reveal: &RevealLink, window, cx| {
        reveal.0.set(focused_link(&text, window, cx));
        cx.propagate();
    })
}

/// Has `control`, a Tab stop in a text that is not a link, keep out of it.
pub(crate) fn is_no_link<E: InteractiveElement>(control: E) -> E {
    control.on_action(|_: &RevealLink, _, _| {})
}

/// Has `area` run `show` with where a link in it is when Tab reaches that.
pub(crate) fn reveals_links<E: InteractiveElement>(
    area: E,
    show: impl Fn(Bounds<Pixels>, &mut Window, &mut App) + 'static,
) -> E {
    area.on_action(
        move |reveal: &RevealLink, window, cx| match reveal.0.get() {
            Some(link) => show(link, window, cx),
            None => cx.propagate(),
        },
    )
}

/// Where the link of `text` that has the focus was last drawn, in view or not.
fn focused_link(
    text: &Entity<TextViewState>,
    window: &mut Window,
    cx: &mut App,
) -> Option<Bounds<Pixels>> {
    let (place, count) = place_in_text(text.read(cx).focus_handle().clone(), window, cx)?;
    let text = text.read(cx);
    let stops = tab_stops(text.rendered_text().source());
    let last = stops.len().checked_sub(1)?;
    let candidates = candidates(place, count, stops.len());
    stops[(*candidates.start()).min(last)..=(*candidates.end()).min(last)]
        .iter()
        .filter_map(|source| {
            let start = text.bounds_for_source_offset(source.start, CaretAffinity::Downstream)?;
            let end = text.bounds_for_source_offset(source.end, CaretAffinity::Upstream)?;
            Some(start.union(&end))
        })
        .reduce(|shown, stop| shown.union(&stop))
}

/// Which of the Tab stops within `text` has the focus, and how many there are, going by the last
/// frame. The focus moves along them and back, which nothing notices before the next frame.
fn place_in_text(text: FocusHandle, window: &mut Window, cx: &mut App) -> Option<(usize, usize)> {
    let focused = window.focused(cx)?;
    let mut steps_within = |step: fn(&mut Window, &mut App)| {
        let mut steps = 0;
        loop {
            step(window, cx);
            // A window with no other Tab stop comes round to the same one.
            if focused.is_focused(window) || !text.contains_focused(window, cx) {
                break;
            }
            steps += 1;
        }
        window.focus(&focused, cx);
        steps
    };
    let before = steps_within(Window::focus_prev);
    let after = steps_within(Window::focus_next);
    Some((before, before + 1 + after))
}

/// Which of the `known` stops read from a source the one at `place` of the `count` drawn may be.
/// Mostly there are as many of both. The toolkit draws more of them for a link that is wrapped in a
/// line with code, one for each line, and fewer for one without text, so then it can be any of
/// several.
///
/// Ceiling: those several can take more room than the window has, and a link of an HTML block is
/// not among the known.
fn candidates(place: usize, count: usize, known: usize) -> RangeInclusive<usize> {
    let more = count.saturating_sub(known);
    let fewer = known.saturating_sub(count);
    place.saturating_sub(more)..=place + fewer
}

#[cfg(test)]
mod tests {
    use super::candidates;

    #[test]
    fn a_stop_is_known_exactly_when_all_are_and_otherwise_within_the_difference() {
        assert_eq!(candidates(3, 5, 5), 3..=3);
        assert_eq!(candidates(3, 5, 4), 2..=3);
        assert_eq!(candidates(0, 5, 3), 0..=0);
        assert_eq!(candidates(1, 3, 5), 1..=3);
    }
}
