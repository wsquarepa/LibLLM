//! Tooltips for buttons whose text is observable in headless window tests.

use gpui::{
    Div, InteractiveElement as _, ParentElement as _, SharedString, Stateful,
    StatefulInteractiveElement as _, div,
};
use gpui_component::button::Button;
use gpui_component::tooltip::Tooltip;

/// Wraps a button with a hover tooltip. The tooltip text is its debug selector so tests can
/// check the label shown in the window.
pub(crate) fn tooltipped(
    selector: impl Into<SharedString>,
    tooltip: impl Into<SharedString>,
    button: Button,
) -> Stateful<Div> {
    let selector = selector.into();
    let tooltip = tooltip.into();
    div()
        .id(SharedString::from(format!("{selector}-tooltip")))
        .debug_selector(|| selector.to_string())
        .tooltip(move |window, cx| {
            let tooltip = tooltip.clone();
            Tooltip::element(move |_, _| {
                div()
                    .debug_selector(|| tooltip.to_string())
                    .child(tooltip.clone())
            })
            .build(window, cx)
        })
        .child(button)
}
