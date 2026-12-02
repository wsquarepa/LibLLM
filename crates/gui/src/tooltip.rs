//! Tooltips for buttons whose text is observable in headless window tests.

use gpui::{
    Div, InteractiveElement as _, ParentElement as _, SharedString, Stateful,
    StatefulInteractiveElement as _, div, prelude::FluentBuilder as _,
};
use gpui_component::button::Button;
use gpui_component::tooltip::Tooltip;

/// `button` marked with `selector`, showing `tooltip`, if any, while the pointer rests on it.
///
/// The tooltip's text is its selector, because a button's own tooltip would leave tests nothing
/// to find. The wrapper's element id is the same with or without a tooltip: the button keys its
/// focus by that path, so a tooltip that comes and goes with the layout keeps the focus.
pub(crate) fn tooltipped(
    selector: impl Into<SharedString>,
    tooltip: Option<SharedString>,
    button: Button,
) -> Stateful<Div> {
    let selector = selector.into();
    div()
        .id(SharedString::from(format!("{selector}-tooltip")))
        .debug_selector(|| selector.to_string())
        .when_some(tooltip, |wrapper, tooltip| {
            wrapper.tooltip(move |window, cx| {
                let tooltip = tooltip.clone();
                Tooltip::element(move |_, _| {
                    div()
                        .debug_selector(|| tooltip.to_string())
                        .child(tooltip.clone())
                })
                .build(window, cx)
            })
        })
        .child(button)
}
