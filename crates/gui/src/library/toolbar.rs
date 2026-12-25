//! The bar over the cards or rows, with the filter, Import… and New, and what a kind that holds
//! nothing shows in their place. In the narrow layout the buttons keep only their icons, so the
//! filter keeps its room beside both.

use gpui::{Context, Div, Pixels, SharedString, Stateful, div, prelude::*, px};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{ActiveTheme as _, Disableable as _, Icon, h_flex, v_flex};
use gpui_kit_assets::IconName;

use super::grid::Layout;
use super::{
    EMPTY_SELECTOR, FILTER_SELECTOR, IMPORT_SELECTOR, Library, LibraryEvent, NEW_SELECTOR, PADDING,
};
use crate::dialog_controls::{icon_button, labelled_button, search_field};
use crate::tooltip::tooltipped;

const GAP: Pixels = px(8.);

/// A toolbar button marked `selector`: its icon and `label`, or only the icon, named by its
/// tooltip, when `icon_only`. A button that is `off` for a reason is disabled and gives it as its
/// tooltip. `finish` styles the button and gives it its action.
fn toolbar_button(
    selector: &'static str,
    icon: IconName,
    label: &'static str,
    icon_only: bool,
    off: Option<SharedString>,
    finish: impl FnOnce(Button) -> Button,
) -> Stateful<Div> {
    let button = if icon_only {
        icon_button(selector, Icon::new(icon), label)
    } else {
        labelled_button(selector, Some(icon), label, None)
    };
    let button = finish(button.disabled(off.is_some()));
    let tooltip = off.or_else(|| icon_only.then(|| label.into()));
    tooltipped(selector, tooltip, button)
}

impl Library {
    /// New, which every kind the Library shows can create.
    fn new_button(&self, icon_only: bool, cx: &Context<Self>) -> Stateful<Div> {
        toolbar_button(
            NEW_SELECTOR,
            IconName::Plus,
            "New",
            icon_only,
            None,
            |button| {
                button
                    .primary()
                    .on_click(cx.listener(|library, _, window, cx| library.new_item(window, cx)))
            },
        )
    }

    /// Import…, for a kind that has it, which asks for files and imports them as that kind, or
    /// as the kind each one's keys say for a preset list.
    fn import_button(&self, icon_only: bool, cx: &Context<Self>) -> Option<Stateful<Div>> {
        if !self.browser.kind.has_import() {
            return None;
        }
        let kind = self.browser.kind.import_kind();
        let wait = self
            .data_operations
            .running()
            .map(|running| running.wait_note().into());
        Some(toolbar_button(
            IMPORT_SELECTOR,
            IconName::Download,
            "Import…",
            icon_only,
            wait,
            |button| {
                button.on_click(cx.listener(move |_, _, _, cx| {
                    cx.emit(LibraryEvent::ChooseImportFiles(kind));
                }))
            },
        ))
    }

    pub(super) fn toolbar(&self, layout: Layout, cx: &Context<Self>) -> impl IntoElement + use<> {
        let icon_only = layout == Layout::Narrow;
        h_flex()
            .flex_shrink_0()
            .gap(GAP)
            .child(
                div()
                    .debug_selector(|| FILTER_SELECTOR.to_owned())
                    .flex_1()
                    .min_w_0()
                    .child(search_field(&self.filter, self.filter_label(), cx)),
            )
            .children(self.import_button(icon_only, cx))
            .child(self.new_button(icon_only, cx))
    }

    /// What stands where the cards or rows would, for a kind with nothing stored.
    pub(super) fn empty_kind(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        v_flex()
            .debug_selector(|| EMPTY_SELECTOR.to_owned())
            .flex_1()
            .w_full()
            .min_h_0()
            .items_center()
            .justify_center()
            .child(
                div()
                    .px(PADDING)
                    .text_center()
                    .text_color(cx.theme().muted_foreground)
                    .child(self.browser.kind.empty_label()),
            )
    }
}
