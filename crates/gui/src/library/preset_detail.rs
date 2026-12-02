//! The selected sampling preset's details: its name, parameters and actions.

use adamantine_app::sampling_parameters::Parameter;
use adamantine_core::sampling::DEFAULT_SAMPLING_PRESET_ID;
use gpui::{AnyElement, Context, Div, Hsla, Pixels, SharedString, Stateful, div, prelude::*, px};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::tooltip::Tooltip;
use gpui_component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _, h_flex};
use gpui_kit_assets::IconName;

use super::detail::marked;
use super::preset_list::DEFAULT_PRESET_KEPT;
use super::{Layout, Library};
use crate::detail_panel::{self, section_label};
use crate::dialog_controls::{CONTROL_SIZE, labelled_button};
use crate::theme::type_scale::SUPPORTING_SIZE;

pub const PRESET_EDIT_SELECTOR: &str = "library-preset-edit";
pub const PRESET_DUPLICATE_SELECTOR: &str = "library-preset-duplicate";
pub const PRESET_DELETE_SELECTOR: &str = "library-preset-delete";
const ACTION_ICON_SIZE: Pixels = px(16.);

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
            IconName::Copy,
            Some(cx.theme().muted_foreground),
            "Duplicate",
        )
        .secondary()
        .on_click(cx.listener(move |library, _, _, cx| {
            library.duplicate_preset(id, cx);
        }));
        let delete_color = (!is_default).then(|| cx.theme().danger);
        let delete = icon_button(
            PRESET_DELETE_SELECTOR,
            IconName::Trash,
            delete_color,
            "Delete",
        )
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
                "Duplicate",
                duplicate,
            ))
            .child(div().flex_1())
            .child(tooltipped(
                PRESET_DELETE_SELECTOR,
                if is_default {
                    DEFAULT_PRESET_KEPT
                } else {
                    "Delete"
                },
                delete,
            ));
        let scroll = SharedString::from(format!("library-preset-scroll-{id}"));
        Some([
            detail_panel::scrolled(scroll, contents).into_any_element(),
            actions.into_any_element(),
        ])
    }
}

/// `button` marked with `selector`, showing `tooltip` while the pointer rests on it. The
/// tooltip's text is its selector, because a button's own tooltip would leave tests nothing to
/// find.
pub(super) fn tooltipped(
    selector: &'static str,
    tooltip: &'static str,
    button: Button,
) -> Stateful<Div> {
    marked(selector, button)
        .id(SharedString::from(format!("{selector}-tooltip")))
        .tooltip(move |window, cx| {
            Tooltip::element(move |_, _| {
                div()
                    .debug_selector(move || tooltip.to_owned())
                    .child(tooltip)
            })
            .build(window, cx)
        })
}

/// A square button named `name` that holds only `icon`, drawn in `color`. Without a colour the
/// icon takes the button's, which is how a switched-off button looks switched off.
pub(super) fn icon_button(
    id: &'static str,
    icon: IconName,
    color: Option<Hsla>,
    name: &'static str,
) -> Button {
    Button::new(id)
        .size(CONTROL_SIZE)
        .p_0()
        // A child rather than `icon`, which resizes the icon to the button.
        .child(
            Icon::new(icon)
                .with_size(ACTION_ICON_SIZE)
                .when_some(color, |icon, color| icon.text_color(color)),
        )
        .accessibility_label(name)
}
