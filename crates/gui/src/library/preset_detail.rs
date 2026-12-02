//! The selected sampling preset's details: its name, parameters and actions.

use adamantine_app::sampling_parameters::Parameter;
use adamantine_core::sampling::DEFAULT_SAMPLING_PRESET_ID;
use gpui::{AnyElement, Context, SharedString, div, prelude::*};
use gpui_component::button::ButtonVariants as _;
use gpui_component::{ActiveTheme as _, Disableable as _, Icon, h_flex};
use gpui_kit_assets::IconName;

use super::detail::marked;
use super::preset_list::DEFAULT_PRESET_KEPT;
use super::{Layout, Library};
use crate::detail_panel::{self, section_label};
use crate::dialog_controls::{icon_button, labelled_button};
use crate::theme::type_scale::SUPPORTING_SIZE;
use crate::tooltip::tooltipped;

pub const PRESET_EDIT_SELECTOR: &str = "library-preset-edit";
pub const PRESET_DUPLICATE_SELECTOR: &str = "library-preset-duplicate";
pub const PRESET_DELETE_SELECTOR: &str = "library-preset-delete";

impl Library {
    /// What the panel holds for the preset at the cursor: its details, and below them its
    /// actions. `None` without a preset there. In the narrow layout, a view of its own, the
    /// details start with Back.
    pub(super) fn preset_detail(
        &self,
        layout: Layout,
        cx: &Context<Self>,
    ) -> Option<[AnyElement; 2]> {
        let preset = self.presets.rows.selected()?;
        let id = preset.id;
        let is_default = id == DEFAULT_SAMPLING_PRESET_ID;
        let mut contents = Vec::new();
        if layout == Layout::Narrow {
            contents.push(self.detail_back(cx).into_any_element());
        }
        contents.push(detail_panel::heading(&preset.name).into_any_element());
        contents.push(section_label("PARAMETERS", cx).into_any_element());
        contents.extend(Parameter::ALL.map(|parameter| {
            h_flex()
                .w_full()
                .justify_between()
                .gap_2()
                .text_size(SUPPORTING_SIZE)
                .child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child(parameter.label()),
                )
                .child(parameter.shown(&preset.params))
                .into_any_element()
        }));
        if is_default {
            contents.push(detail_panel::hint(DEFAULT_PRESET_KEPT, cx).into_any_element());
        }

        let edit = labelled_button(
            PRESET_EDIT_SELECTOR,
            Some(IconName::Pencil),
            "Edit\u{2026}",
            None,
        )
        .secondary()
        .on_click(cx.listener(move |library, _, window, cx| {
            library.edit_preset(id, window, cx);
        }));
        let duplicate = icon_button(
            PRESET_DUPLICATE_SELECTOR,
            Icon::new(IconName::Copy).text_color(cx.theme().muted_foreground),
            "Duplicate",
        )
        .secondary()
        .on_click(cx.listener(move |library, _, _, cx| {
            library.duplicate_preset(id, cx);
        }));
        // A disabled Delete keeps the button's colour, which is how it looks switched off.
        let delete_icon =
            Icon::new(IconName::Trash).when(!is_default, |icon| icon.text_color(cx.theme().danger));
        let delete = icon_button(PRESET_DELETE_SELECTOR, delete_icon, "Delete")
            .ghost()
            .disabled(is_default)
            .on_click(cx.listener(move |library, _, _, cx| {
                library.delete_preset(id, cx);
            }));
        // Delete is held apart from the other actions.
        let actions = detail_panel::footer()
            .child(marked(PRESET_EDIT_SELECTOR, edit))
            .child(tooltipped(
                PRESET_DUPLICATE_SELECTOR,
                Some("Duplicate".into()),
                duplicate,
            ))
            .child(div().flex_1())
            .child(tooltipped(
                PRESET_DELETE_SELECTOR,
                Some(
                    if is_default {
                        DEFAULT_PRESET_KEPT
                    } else {
                        "Delete"
                    }
                    .into(),
                ),
                delete,
            ));
        let scroll = SharedString::from(format!("library-preset-scroll-{id}"));
        Some([
            detail_panel::scrolled(scroll, contents).into_any_element(),
            actions.into_any_element(),
        ])
    }
}
