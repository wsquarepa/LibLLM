//! Brings a link of rendered text into view when Tab moves the focus to it.
//!
//! The toolkit scrolls to a control of its own that a key reaches, as the Copy button of a code
//! block is, but gpui-base 1.1 does not let the links in a text say where they are. They are found
//! here instead: by counting the Tab stops of the text, in the order of the links in its source,
//! and by asking the text where it drew that part of its source. A toolkit whose links report their
//! place as its controls do would replace this module.
//!
//! Ceiling: nothing tells the places of the links in an HTML block and of those among the
//! footnotes at the end, so Tab does not scroll to them. A link in a line with code, a picture or
//! a footnote's mark has a Tab stop on each line it is wrapped to, or more. When that leaves open
//! which of several links has the focus, they are shown together, or not at all if the view has no
//! room for all of them.

use std::cell::Cell;

use gpui::{
    Action, App, Bounds, Entity, FocusHandle, InteractiveElement, KeystrokeEvent, Modifiers,
    Pixels, Window,
};
use gpui_base::text::CaretAffinity;
use gpui_component::text::TextViewState;

use crate::markdown::{TabStops, tab_stops};

/// Asks what is around the focus to show the link that has it. The text the link is in fills in
/// where that is, then what scrolls it scrolls.
#[derive(Action, Clone, Default, PartialEq)]
#[action(no_json, no_register)]
struct RevealLink(Cell<Option<Drawn>>);

/// Where the link that has the focus was drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Drawn {
    /// It is somewhere in here.
    bounds: Bounds<Pixels>,
    /// Whether it is all of that, not one of several links.
    is_exact: bool,
}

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

/// Has `area`, which shows as much of its contents at once as is `view` high, run `show` with what
/// is to be in view when Tab reaches a link in it.
pub(crate) fn reveals_links<E: InteractiveElement>(
    area: E,
    view: impl Fn() -> Pixels + 'static,
    show: impl Fn(Bounds<Pixels>, &mut Window, &mut App) + 'static,
) -> E {
    area.on_action(move |reveal: &RevealLink, window, cx| {
        // Of several links that do not fit, the one with the focus could end up out of view.
        if let Some(link) = reveal.0.get()
            && (link.is_exact || link.bounds.size.height <= view())
        {
            show(link.bounds, window, cx);
        }
    })
}

/// Where the link of `text` that has the focus was last drawn, in view or not. `None` when that
/// cannot be told.
fn focused_link(text: &Entity<TextViewState>, window: &mut Window, cx: &mut App) -> Option<Drawn> {
    let (place, count) = place_in_text(text.read(cx).focus_handle().clone(), window, cx)?;
    let text = text.read(cx);
    let known = tab_stops(text.rendered_text().source());
    let drawn = candidates(&known, place, count)
        .map(|stops| {
            let source = stops.source.as_ref()?;
            let start = text.bounds_for_source_offset(source.start, CaretAffinity::Downstream)?;
            let end = text.bounds_for_source_offset(source.end, CaretAffinity::Upstream)?;
            Some(start.union(&end))
        })
        .collect::<Option<Vec<_>>>()?;
    Some(Drawn {
        bounds: drawn.iter().copied().reduce(|all, link| all.union(&link))?,
        is_exact: drawn.len() == 1,
    })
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

/// Which of the `known` parts of a text the Tab stop at `place` of the `count` drawn may belong to:
/// those that leave the stops before and after it to the parts before and after. None when the
/// text is not drawn as those parts.
fn candidates(known: &[TabStops], place: usize, count: usize) -> impl Iterator<Item = &TabStops> {
    let after = count - 1 - place;
    known.iter().enumerate().filter_map(move |(index, stops)| {
        let (least_before, most_before) = total(&known[..index]);
        let (least_after, most_after) = total(&known[index + 1..]);
        let least = count.saturating_sub(most_before.min(place) + most_after.min(after));
        let may_be = least_before <= place
            && least_after <= after
            && least <= *stops.count.end()
            && *stops.count.start() <= count - least_before - least_after;
        may_be.then_some(stops)
    })
}

/// How many Tab stops `parts` have together, at least and at most.
fn total(parts: &[TabStops]) -> (usize, usize) {
    parts.iter().fold((0, 0), |(least, most), part| {
        (
            least + part.count.start(),
            most.saturating_add(*part.count.end()),
        )
    })
}

#[cfg(test)]
mod tests {
    use std::ops::RangeInclusive;

    use super::candidates;
    use crate::markdown::TabStops;

    #[test]
    fn a_stop_may_belong_to_what_leaves_the_others_their_own() {
        const MANY: usize = usize::MAX;
        // How many stops each part may have, how many are drawn, and the parts each may be of.
        type Case<'a> = (&'a [RangeInclusive<usize>], &'a [&'a [usize]]);
        let cases: [Case; 6] = [
            (&[1..=1, 1..=1], &[&[0], &[1]]),
            (&[1..=1, 3..=MANY, 1..=1], &[&[0], &[1], &[1], &[1], &[2]]),
            (&[1..=MANY, 1..=MANY], &[&[0], &[0, 1], &[1]]),
            (&[1..=1, 0..=MANY, 1..=1], &[&[0], &[2]]),
            (&[1..=1, 1..=1, 0..=MANY], &[&[0], &[1], &[2]]),
            // Not drawn as the source has it.
            (&[1..=1, 1..=1], &[&[], &[], &[]]),
        ];
        for (counts, expected) in cases {
            let known: Vec<_> = (counts.iter().enumerate())
                .map(|(index, count)| TabStops {
                    source: Some(index..index),
                    count: count.clone(),
                })
                .collect();
            let found: Vec<Vec<usize>> = (0..expected.len())
                .map(|place| {
                    candidates(&known, place, expected.len())
                        .filter_map(|part| Some(part.source.as_ref()?.start))
                        .collect()
                })
                .collect();
            assert_eq!(found, expected, "{counts:?}");
        }
    }
}
