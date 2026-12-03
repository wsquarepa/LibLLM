//! The selected instruct, context or reasoning preset's details: its name, badges and actions.
//! Edit… is absent for a locked preset, and Delete for the kind's default and a locked preset.

use gpui::{AnyElement, Context, SharedString, div, prelude::*};
use gpui_component::button::ButtonVariants as _;
use gpui_component::{ActiveTheme as _, Icon};
use gpui_kit_assets::IconName;

use super::detail::marked;
use super::global_preset_list::{LibraryPreset, badges, kept_reason};
use super::{Layout, Library};
use crate::detail_panel;
use crate::dialog_controls::{icon_button, labelled_button};
use crate::theme::type_scale::SUPPORTING_SIZE;
use crate::tooltip::tooltipped;

pub const GLOBAL_PRESET_EDIT_SELECTOR: &str = "library-global-preset-edit";
pub const GLOBAL_PRESET_DUPLICATE_SELECTOR: &str = "library-global-preset-duplicate";
pub const GLOBAL_PRESET_DELETE_SELECTOR: &str = "library-global-preset-delete";
pub const GLOBAL_PRESET_BADGES_SELECTOR: &str = "library-global-preset-badges";

impl Library {
    /// What the panel holds for the preset of kind `T` at the cursor: its details, and below
    /// them its actions. `None` without a preset there. In the narrow layout, a view of its own,
    /// the details start with Back.
    pub(super) fn global_preset_detail<T: LibraryPreset>(
        &self,
        layout: Layout,
        cx: &Context<Self>,
    ) -> Option<[AnyElement; 2]> {
        let entry = T::shelf(self).rows.selected()?;
        let id = entry.id;
        let kept = kept_reason(entry);
        let mut contents = Vec::new();
        if layout == Layout::Narrow {
            contents.push(self.detail_back(cx).into_any_element());
        }
        contents.push(detail_panel::heading(entry.preset.name()).into_any_element());
        let badges = badges(entry);
        if !badges.is_empty() {
            contents.push(
                div()
                    .debug_selector(|| GLOBAL_PRESET_BADGES_SELECTOR.to_owned())
                    .text_size(SUPPORTING_SIZE)
                    .text_color(cx.theme().muted_foreground)
                    .child(badges.join(", "))
                    .into_any_element(),
            );
        }
        if let Some(reason) = kept {
            contents.push(detail_panel::hint(reason, cx).into_any_element());
        }

        let edit = (!entry.locked).then(|| {
            marked(
                GLOBAL_PRESET_EDIT_SELECTOR,
                labelled_button(
                    GLOBAL_PRESET_EDIT_SELECTOR,
                    Some(IconName::Pencil),
                    "Edit\u{2026}",
                    None,
                )
                .secondary()
                .on_click(cx.listener(move |library, _, window, cx| {
                    library.edit_global_preset::<T>(id, window, cx);
                })),
            )
        });
        let duplicate = icon_button(
            GLOBAL_PRESET_DUPLICATE_SELECTOR,
            Icon::new(IconName::Copy).text_color(cx.theme().muted_foreground),
            "Duplicate",
        )
        .secondary()
        .on_click(cx.listener(move |library, _, _, cx| {
            library.duplicate_global_preset::<T>(id, cx);
        }));
        let delete = kept.is_none().then(|| {
            tooltipped(
                GLOBAL_PRESET_DELETE_SELECTOR,
                Some("Delete".into()),
                icon_button(
                    GLOBAL_PRESET_DELETE_SELECTOR,
                    Icon::new(IconName::Trash).text_color(cx.theme().danger),
                    "Delete",
                )
                .ghost()
                .on_click(cx.listener(move |library, _, _, cx| {
                    library.delete_global_preset::<T>(id, cx);
                })),
            )
        });
        // Delete is held apart from the other actions.
        let actions = detail_panel::footer()
            .children(edit)
            .child(tooltipped(
                GLOBAL_PRESET_DUPLICATE_SELECTOR,
                Some("Duplicate".into()),
                duplicate,
            ))
            .child(div().flex_1())
            .children(delete);
        let scroll = SharedString::from(format!("library-global-preset-scroll-{id}"));
        Some([
            detail_panel::scrolled(scroll, contents).into_any_element(),
            actions.into_any_element(),
        ])
    }
}
