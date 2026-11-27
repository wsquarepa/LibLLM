//! The selected sampling preset's details: its name, parameters and actions.

use adamantine_app::sampling_parameters::Parameter;
use adamantine_core::sampling::DEFAULT_SAMPLING_PRESET_ID;
use gpui::{Context, Div, SharedString, div, prelude::*};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{ActiveTheme as _, Disableable as _, StyledExt as _, h_flex, v_flex};

use super::preset_list::DEFAULT_PRESET_KEPT;
use super::{DETAIL_SELECTOR, Library};

pub const PRESET_EDIT_SELECTOR: &str = "library-preset-edit";
pub const PRESET_DUPLICATE_SELECTOR: &str = "library-preset-duplicate";
pub const PRESET_DELETE_SELECTOR: &str = "library-preset-delete";

fn wrapped(selector: &'static str) -> Div {
    div().debug_selector(move || selector.to_owned())
}

impl Library {
    /// The detail panel, empty without a selection. As a view of its own it starts with Back.
    pub(super) fn preset_detail(&self, own_view: bool, cx: &Context<Self>) -> impl IntoElement {
        let panel = v_flex().size_full().track_focus(&self.detail_focus);
        let Some(preset) = self.presets.selected() else {
            return panel;
        };
        let id = preset.id;
        let is_default = id == DEFAULT_SAMPLING_PRESET_ID;
        let parameters = Parameter::ALL.map(|parameter| {
            h_flex()
                .w_full()
                .justify_between()
                .gap_2()
                .text_sm()
                .child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child(parameter.label()),
                )
                .child(parameter.shown(&preset.params))
        });
        let actions = h_flex()
            .flex_wrap()
            .gap_2()
            .child(
                wrapped(PRESET_EDIT_SELECTOR).child(
                    Button::new(PRESET_EDIT_SELECTOR)
                        .outline()
                        .label("Edit\u{2026}")
                        .on_click(cx.listener(move |library, _, window, cx| {
                            library.edit_preset(id, window, cx);
                        })),
                ),
            )
            .child(
                wrapped(PRESET_DUPLICATE_SELECTOR).child(
                    Button::new(PRESET_DUPLICATE_SELECTOR)
                        .outline()
                        .label("Duplicate")
                        .on_click(cx.listener(move |library, _, _, cx| {
                            library.duplicate_preset(id, cx);
                        })),
                ),
            )
            .child(
                wrapped(PRESET_DELETE_SELECTOR).child(
                    Button::new(PRESET_DELETE_SELECTOR)
                        .danger()
                        .label("Delete")
                        .disabled(is_default)
                        .on_click(cx.listener(move |library, _, _, cx| {
                            library.delete_preset(id, cx);
                        })),
                ),
            );
        panel.child(
            wrapped(DETAIL_SELECTOR)
                .size_full()
                .child(
                    v_flex()
                        .items_start()
                        .gap_2()
                        .when(own_view, |detail| detail.child(self.detail_back(cx)))
                        .child(div().text_lg().font_semibold().child(preset.name.clone()))
                        .children(parameters)
                        .child(actions)
                        .when(is_default, |detail| {
                            detail.child(
                                div()
                                    .text_sm()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(DEFAULT_PRESET_KEPT),
                            )
                        }),
                )
                .overflow_y_scrollbar()
                .id(SharedString::from(format!("library-preset-scroll-{id}"))),
        )
    }
}
