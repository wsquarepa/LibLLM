//! Tooltips for buttons whose text is observable in headless window tests.

use gpui::{
    AnyView, App, AppContext as _, Div, Empty, InteractiveElement as _, IntoElement,
    ParentElement as _, SharedString, Stateful, StatefulInteractiveElement as _, Window, div,
    prelude::FluentBuilder as _,
};
use gpui_component::tooltip::Tooltip;

/// The key context of the toolkit's menus.
const MENU_CONTEXT: &str = "PopupMenu";

/// Builds a tooltip of `content`, or an empty one while a menu is open: a tooltip is drawn above
/// everything, so it would cover the menu of the control it belongs to.
pub(crate) fn tooltip_beside_no_menu<E: IntoElement>(
    content: impl Fn() -> E + Clone + 'static,
) -> impl Fn(&mut Window, &mut App) -> AnyView {
    move |window, cx| {
        let menu_is_open = window
            .context_stack()
            .iter()
            .any(|context| context.contains(MENU_CONTEXT));
        if menu_is_open {
            return cx.new(|_| Empty).into();
        }
        let content = content.clone();
        Tooltip::element(move |_, _| content()).build(window, cx)
    }
}

/// `control` marked with `selector`, showing `tooltip`, if any, while the pointer rests on it.
///
/// The tooltip's text is its selector, because a button's own tooltip would leave tests nothing
/// to find. The wrapper's element id is the same with or without a tooltip: the button keys its
/// focus by that path, so a tooltip that comes and goes with the layout keeps the focus.
pub(crate) fn tooltipped(
    selector: impl Into<SharedString>,
    tooltip: Option<SharedString>,
    control: impl IntoElement,
) -> Stateful<Div> {
    let selector = selector.into();
    div()
        .id(SharedString::from(format!("{selector}-tooltip")))
        .debug_selector(|| selector.to_string())
        .when_some(tooltip, |wrapper, tooltip| {
            wrapper.tooltip(tooltip_beside_no_menu(move || {
                div()
                    .debug_selector(|| tooltip.to_string())
                    .child(tooltip.clone())
            }))
        })
        .child(control)
}
