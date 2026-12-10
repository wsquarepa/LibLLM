//! Finding out whether text that is clamped with an ellipsis was cut short, so that a view offers
//! a way to the rest only when there is one.

use gpui::{App, IntoElement, SharedString, Styled as _, TextLayout, canvas};

/// An empty element that, once `layout` has laid out `text`, runs `record` with whether the text
/// was cut short, if that differs from `was_cut`. Layout is only known while the frame is drawn,
/// which no longer takes changes, so `record` waits for the next frame.
pub(crate) fn watch_cut(
    layout: TextLayout,
    text: SharedString,
    was_cut: bool,
    record: impl FnOnce(bool, &mut App) + 'static,
) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |_, (), window, _| {
            let cut = layout.text() != text.as_ref();
            if cut != was_cut {
                window.on_next_frame(move |_, cx| record(cut, cx));
            }
        },
    )
    .absolute()
}
