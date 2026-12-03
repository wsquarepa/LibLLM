//! The selected Macro's template, validation error and actions.

use gpui::{AnyElement, Context, SharedString, Window, prelude::*};
use gpui_component::button::ButtonVariants as _;
use gpui_component::{ActiveTheme as _, Icon};
use gpui_kit_assets::IconName;

use super::detail::marked;
use super::editing::editor_error;
use super::row_list::Row;
use super::{Layout, Library};
use crate::detail_panel;
use crate::dialog_controls::{icon_button, labelled_button};
use crate::tooltip::tooltipped;

const EDIT: &str = "library-macro-edit";
const DUPLICATE: &str = "library-macro-duplicate";
const EXPORT: &str = "library-macro-export";
const DELETE: &str = "library-macro-delete";

impl Library {
    pub(super) fn macro_detail(
        &self,
        layout: Layout,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<[AnyElement; 2]> {
        let row = self.macros.rows.selected()?;
        let key = row.id();
        let mut contents = Vec::new();
        if layout == Layout::Narrow {
            contents.push(self.detail_back(cx).into_any_element());
        }
        let template = marked(
            "library-macro-template",
            detail_panel::body_text(
                self.macros.markdown.as_ref(),
                "No template",
                &self.code_copy(cx),
                window,
                cx,
            ),
        );
        contents.extend([
            detail_panel::heading(&row.stored.name).into_any_element(),
            detail_panel::section_label("TEMPLATE", cx).into_any_element(),
            template.into_any_element(),
        ]);
        contents.extend(
            editor_error(
                "library-macro-template-error",
                row.error.as_ref().map(|error| error.to_string().into()),
                cx,
            )
            .map(IntoElement::into_any_element),
        );

        let edit_key = key.clone();
        let edit = labelled_button(EDIT, Some(IconName::Pencil), "Edit…", None)
            .secondary()
            .on_click(cx.listener(move |library, _, window, cx| {
                library.edit_macro(edit_key.clone(), window, cx);
            }));
        let duplicate_key = key.clone();
        let duplicate = icon_button(
            DUPLICATE,
            Icon::new(IconName::Copy).text_color(cx.theme().muted_foreground),
            "Duplicate",
        )
        .secondary()
        .on_click(cx.listener(move |library, _, window, cx| {
            library.duplicate_macro(duplicate_key.clone(), window, cx);
        }));
        let export_key = key.clone();
        let export = labelled_button(EXPORT, Some(IconName::Upload), "Export\u{2026}", None)
            .secondary()
            .on_click(cx.listener(move |library, _, window, cx| {
                library.export_macro(export_key.clone(), window, cx);
            }));
        let delete_key = key.clone();
        let delete = icon_button(
            DELETE,
            Icon::new(IconName::Trash).text_color(cx.theme().danger),
            "Delete",
        )
        .ghost()
        .on_click(cx.listener(move |library, _, window, cx| {
            library.delete_macro(delete_key.clone(), window, cx);
        }));
        let actions = detail_panel::footer()
            .child(marked(EDIT, edit))
            .child(tooltipped(DUPLICATE, Some("Duplicate".into()), duplicate))
            .child(marked(EXPORT, export))
            .child(gpui::div().flex_1())
            .child(tooltipped(DELETE, Some("Delete".into()), delete));
        let scroll = SharedString::from(format!("library-macro-scroll-{key}"));
        Some([
            detail_panel::scrolled(scroll, contents).into_any_element(),
            actions.into_any_element(),
        ])
    }
}
