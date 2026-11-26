//! The slim bar that announces something above the content: a newer release, or what happened
//! to the remembered device. Callers supply the text and the buttons; the look is shared.

use gpui::{
    App, InteractiveElement as _, IntoElement, ParentElement as _, SharedString, Styled as _, div,
};
use gpui_component::button::Button;
use gpui_component::{ActiveTheme as _, h_flex};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Info,
    Warning,
}

/// A full-width bar showing `text` with `actions` at its right. `selector` names it so headless
/// tests can find where it was laid out; a no-op outside GPUI's test support.
pub fn bar(
    selector: &'static str,
    tone: Tone,
    text: impl Into<SharedString>,
    actions: impl IntoIterator<Item = Button>,
    cx: &App,
) -> impl IntoElement {
    let (background, foreground) = match tone {
        Tone::Info => (cx.theme().accent, cx.theme().accent_foreground),
        Tone::Warning => (cx.theme().danger, cx.theme().danger_foreground),
    };
    h_flex()
        .debug_selector(|| selector.to_owned())
        .w_full()
        .gap_3()
        .px_4()
        .py_2()
        .items_center()
        .bg(background)
        .text_color(foreground)
        .child(div().flex_1().child(text.into()))
        .children(actions)
}
