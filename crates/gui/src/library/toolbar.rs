//! The bar over the cards or rows, with the filter, Import…, New and, for the presets that have
//! built-ins to restore, Restore deleted built-ins, and what a kind that holds
//! nothing shows in their place. In the narrow layout the buttons keep only their icons, so the
//! filter keeps its room beside both.

use gpui::{Context, Div, Pixels, Stateful, div, prelude::*, px};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{ActiveTheme as _, Disableable as _, Icon, h_flex, v_flex};
use gpui_kit_assets::IconName;

use super::grid::Layout;
use super::request::LibraryRequest;
use super::{
    EMPTY_NEW_SELECTOR, EMPTY_SELECTOR, FILTER_SELECTOR, IMPORT_SELECTOR, Library, LibraryEvent,
    NEW_SELECTOR,
};
use crate::dialog_controls::{icon_button, labelled_button, search_field};
use crate::tooltip::tooltipped;

pub const GLOBAL_PRESET_RESTORE_DELETED_SELECTOR: &str = "library-global-preset-restore-deleted";

const GAP: Pixels = px(8.);
const EMPTY_GAP: Pixels = px(12.);

/// A toolbar button marked `selector`: its icon and `label`, or only the icon, named by its
/// tooltip, when `icon_only`. `finish` styles the button and gives it its action.
fn toolbar_button(
    selector: &'static str,
    icon: IconName,
    label: &'static str,
    icon_only: bool,
    finish: impl FnOnce(Button) -> Button,
) -> Stateful<Div> {
    if icon_only {
        let button = finish(icon_button(selector, Icon::new(icon), label));
        tooltipped(selector, Some(label.into()), button)
    } else {
        let button = finish(labelled_button(selector, Some(icon), label, None));
        tooltipped(selector, None, button)
    }
}

impl Library {
    /// New, which every kind the Library shows can create.
    fn new_button(
        &self,
        selector: &'static str,
        icon_only: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        toolbar_button(selector, IconName::Plus, "New", icon_only, |button| {
            button
                .primary()
                .on_click(cx.listener(|library, _, window, cx| library.new_item(window, cx)))
        })
    }

    /// Import…, for a kind that has it, which asks for files and imports them as that kind, or
    /// as the kind each one's keys say for a preset list.
    fn import_button(&self, icon_only: bool, cx: &Context<Self>) -> Option<Stateful<Div>> {
        if !self.browser.kind.has_import() {
            return None;
        }
        let kind = self.browser.kind.import_kind();
        let busy = self.data_operations.running().is_some();
        Some(toolbar_button(
            IMPORT_SELECTOR,
            IconName::Download,
            "Import…",
            icon_only,
            |button| {
                button
                    .disabled(busy)
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(LibraryEvent::ChooseImportFiles(kind));
                    }))
            },
        ))
    }

    /// Restore deleted built-ins, while the list of an instruct, context or reasoning preset kind
    /// lacks one of the kind's built-ins.
    fn restore_deleted_button(&self, icon_only: bool, cx: &Context<Self>) -> Option<Stateful<Div>> {
        self.restorable_kind().map(|kind| {
            toolbar_button(
                GLOBAL_PRESET_RESTORE_DELETED_SELECTOR,
                IconName::RotateCcw,
                "Restore deleted built-ins",
                icon_only,
                |button| {
                    button.on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(LibraryRequest::RestoreDeleted(kind).into());
                    }))
                },
            )
        })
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
            .children(self.restore_deleted_button(icon_only, cx))
            .children(self.import_button(icon_only, cx))
            .child(self.new_button(NEW_SELECTOR, icon_only, cx))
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
            .gap(EMPTY_GAP)
            .child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(self.browser.kind.empty_label()),
            )
            .child(self.new_button(EMPTY_NEW_SELECTOR, false, cx))
    }
}
