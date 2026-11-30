//! The selected sampling preset's details: its name, parameters and actions.

use adamantine_app::sampling_parameters::Parameter;
use adamantine_core::sampling::DEFAULT_SAMPLING_PRESET_ID;
use gpui::{AnyElement, Context, SharedString, div, prelude::*};
use gpui_component::{ActiveTheme as _, h_flex};

use super::Library;
use super::detail::{actions, delete_button, duplicate_button, edit_button, marked};
use super::preset_list::DEFAULT_PRESET_KEPT;
use crate::detail_panel::{self, section_label};
use crate::theme::type_scale::SUPPORTING_SIZE;

pub const PRESET_EDIT_SELECTOR: &str = "library-preset-edit";
pub const PRESET_DUPLICATE_SELECTOR: &str = "library-preset-duplicate";
pub const PRESET_DELETE_SELECTOR: &str = "library-preset-delete";

impl Library {
    /// What the panel holds for the preset at the cursor: its details, and below them its
    /// actions. `None` without a preset there. As a view of its own the details start with Back.
    pub(super) fn preset_detail(
        &self,
        own_view: bool,
        cx: &Context<Self>,
    ) -> Option<[AnyElement; 2]> {
        let preset = self.presets.selected()?;
        let id = preset.id;
        let is_default = id == DEFAULT_SAMPLING_PRESET_ID;
        let mut contents = Vec::new();
        if own_view {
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

        let edit = edit_button(PRESET_EDIT_SELECTOR).on_click(cx.listener(
            move |library, _, window, cx| {
                library.edit_preset(id, window, cx);
            },
        ));
        let duplicate = duplicate_button(PRESET_DUPLICATE_SELECTOR, true, cx)
            .tooltip("Duplicate")
            .on_click(cx.listener(move |library, _, _, cx| {
                library.duplicate_preset(id, cx);
            }));
        let delete = delete_button(PRESET_DELETE_SELECTOR, !is_default, cx)
            .tooltip(if is_default {
                DEFAULT_PRESET_KEPT
            } else {
                "Delete"
            })
            .on_click(cx.listener(move |library, _, _, cx| {
                library.delete_preset(id, cx);
            }));
        let scroll = SharedString::from(format!("library-preset-scroll-{id}"));
        Some([
            detail_panel::scrolled(scroll, contents).into_any_element(),
            actions(
                marked(PRESET_EDIT_SELECTOR, edit),
                marked(PRESET_DUPLICATE_SELECTOR, duplicate),
                marked(PRESET_DELETE_SELECTOR, delete),
            )
            .into_any_element(),
        ])
    }
}
