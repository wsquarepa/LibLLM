//! The selected instruct, context or reasoning preset's details: its name, badges and actions.
//! Edit… is absent for a locked preset, Delete for the kind's default and a locked preset, and
//! Restore built-in unless the preset is a built-in that differs from the bundled copy. Export…
//! is on every preset, a locked one included.

use adamantine_app::preset_store::Origin;
use adamantine_app::turn_prompt_preview::PresetDraft;
use gpui::{AnyElement, Context, Entity, SharedString, div, prelude::*};
use gpui_component::button::ButtonVariants as _;
use gpui_component::{ActiveTheme as _, Icon};
use gpui_kit_assets::IconName;

use super::detail::marked;
use super::global_preset_list::{LibraryPreset, badges, kept_reason};
use super::turn_prompt_preview::TurnPromptPreviewPane;
use super::{Kind, Layout, Library};
use crate::detail_panel;
use crate::dialog_controls::{icon_button, labelled_button};
use crate::theme::type_scale::SUPPORTING_SIZE;
use crate::tooltip::tooltipped;

pub const GLOBAL_PRESET_EDIT_SELECTOR: &str = "library-global-preset-edit";
pub const GLOBAL_PRESET_DUPLICATE_SELECTOR: &str = "library-global-preset-duplicate";
pub const GLOBAL_PRESET_EXPORT_SELECTOR: &str = "library-global-preset-export";
pub const GLOBAL_PRESET_RESTORE_SELECTOR: &str = "library-global-preset-restore";
pub const GLOBAL_PRESET_DELETE_SELECTOR: &str = "library-global-preset-delete";
pub const GLOBAL_PRESET_BADGES_SELECTOR: &str = "library-global-preset-badges";

impl Library {
    /// The preview under the details: the instruct, context or reasoning preset at the cursor,
    /// rendered for the sample conversation. Left as it is while an editor or an import is open.
    pub(super) fn preview_selected_preset(&mut self, cx: &mut Context<Self>) {
        if self.editor.is_some() || self.import.is_some() {
            return;
        }
        let selected = match self.kind {
            Kind::InstructPreset => self
                .instruct
                .rows
                .selected()
                .map(|entry| (entry.id, PresetDraft::from(entry.preset.clone()))),
            Kind::ContextPreset => self
                .context
                .rows
                .selected()
                .map(|entry| (entry.id, PresetDraft::from(entry.preset.clone()))),
            Kind::ReasoningPreset => self
                .reasoning
                .rows
                .selected()
                .map(|entry| (entry.id, PresetDraft::from(entry.preset.clone()))),
            Kind::Character
            | Kind::Persona
            | Kind::WorldBook
            | Kind::SamplingPreset
            | Kind::SystemPrompt
            | Kind::RegexRule
            | Kind::Macro
            | Kind::Theme => None,
        };
        let Some((id, draft)) = selected else {
            return;
        };
        let moved = self.previewed_preset.replace(id) != Some(id);
        self.detail_preview.update(cx, |preview, cx| {
            if moved {
                preview.select_draft(draft, cx);
            } else {
                preview.set_draft(draft, cx);
            }
        });
    }

    /// The preview the details of an instruct, context or reasoning preset show.
    pub fn detail_preview(&self) -> &Entity<TurnPromptPreviewPane> {
        &self.detail_preview
    }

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
        let badges = badges(entry, self.settings_default::<T>(cx));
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
        if let Some(reason) = kept.clone() {
            contents.push(detail_panel::hint(reason, cx).into_any_element());
        }
        contents.push(self.detail_preview.clone().into_any_element());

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
        let export = icon_button(
            GLOBAL_PRESET_EXPORT_SELECTOR,
            Icon::new(IconName::Download).text_color(cx.theme().muted_foreground),
            "Export\u{2026}",
        )
        .secondary()
        .on_click(cx.listener(move |library, _, _, cx| {
            library.export_global_preset::<T>(id, cx);
        }));
        let restore = (entry.origin == Origin::EditedBuiltIn).then(|| {
            marked(
                GLOBAL_PRESET_RESTORE_SELECTOR,
                labelled_button(
                    GLOBAL_PRESET_RESTORE_SELECTOR,
                    Some(IconName::RotateCcw),
                    "Restore built-in",
                    None,
                )
                .secondary()
                .on_click(cx.listener(move |library, _, _, cx| {
                    library.restore_global_preset::<T>(id, cx);
                })),
            )
        });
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
            .child(tooltipped(
                GLOBAL_PRESET_EXPORT_SELECTOR,
                Some("Export\u{2026}".into()),
                export,
            ))
            .children(restore)
            .child(div().flex_1())
            .children(delete);
        let scroll = SharedString::from(format!("library-global-preset-scroll-{id}"));
        Some([
            detail_panel::scrolled(scroll, contents).into_any_element(),
            actions.into_any_element(),
        ])
    }
}
