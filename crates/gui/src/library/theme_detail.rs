//! The selected theme's mode and base colours, or its validation error, and its file actions.

use adamantine_core::text::error_chain;
use gpui::{AnyElement, Context, SharedString, div, prelude::*, px};
use gpui_component::button::ButtonVariants as _;
use gpui_component::{ActiveTheme as _, v_flex};
use gpui_kit_assets::IconName;

use super::detail::marked;
use super::editing::Arrival;
use super::row_list::Row;
use super::theme_list::{COLOUR_LABELS, ListedTheme, ThemeRequest, swatch};
use super::{Layout, Library, LibraryEvent};

pub const THEME_EDIT_SELECTOR: &str = "library-theme-edit";
pub const THEME_DUPLICATE_SELECTOR: &str = "library-theme-duplicate";
use crate::detail_panel;
use crate::dialog_controls::labelled_button;
use crate::theme::mode_label;

impl Library {
    pub(super) fn theme_detail(
        &self,
        layout: Layout,
        cx: &Context<Self>,
    ) -> Option<[AnyElement; 2]> {
        let row = self.themes.selected()?;
        let mut contents = Vec::new();
        if layout == Layout::Narrow {
            contents.push(self.detail_back(cx).into_any_element());
        }
        contents.push(detail_panel::heading(row.name()).into_any_element());
        match row {
            ListedTheme::Valid { preview, .. } => {
                contents.push(detail_panel::hint(mode_label(preview.mode), cx).into_any_element());
                contents.extend(COLOUR_LABELS.into_iter().zip(preview.swatches).map(
                    |(label, colour)| {
                        let selector = format!("library-theme-preview-{}", label.to_lowercase());
                        v_flex()
                            .gap_1()
                            .child(detail_panel::hint(label, cx))
                            .child(swatch(selector, label, colour, cx).w_full().h(px(32.)))
                            .into_any_element()
                    },
                ));
            }
            ListedTheme::Invalid { error, .. } => {
                contents.push(
                    div()
                        .text_sm()
                        .text_color(cx.theme().danger)
                        .child(error_chain(error.as_ref()))
                        .into_any_element(),
                );
            }
        }

        let editable = row.editable().map(str::to_owned);
        let valid = row.preview().map(|preview| preview.name.clone());
        let actions = detail_panel::footer()
            .flex_wrap()
            .children(editable.map(|name| {
                marked(
                    THEME_EDIT_SELECTOR,
                    labelled_button(THEME_EDIT_SELECTOR, None, "Edit…", None)
                        .secondary()
                        .on_click(cx.listener(move |library, _, window, cx| {
                            library.edit_theme(&name, Arrival::FromList, window, cx);
                        })),
                )
            }))
            .children(valid.map(|name| {
                marked(
                    THEME_DUPLICATE_SELECTOR,
                    labelled_button(THEME_DUPLICATE_SELECTOR, None, "Duplicate", None)
                        .secondary()
                        .on_click(cx.listener(move |library, _, window, cx| {
                            library.duplicate_theme(&name, Arrival::FromList, window, cx);
                        })),
                )
            }))
            .children(row.requests().into_iter().map(|request| {
                let (selector, icon) = match request {
                    ThemeRequest::Export { .. } => ("library-theme-export", IconName::Upload),
                    ThemeRequest::ShowInFolder(_) => {
                        ("library-theme-show-in-folder", IconName::FolderOpen)
                    }
                    ThemeRequest::Delete { .. } => ("library-theme-delete", IconName::Trash),
                };
                marked(
                    selector,
                    labelled_button(selector, Some(icon), request.label(), None)
                        .secondary()
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(LibraryEvent::Theme(request.clone()))
                        })),
                )
            }));
        let scroll = SharedString::from(format!("library-theme-detail-{}", row.selector()));
        Some([
            detail_panel::scrolled(scroll, contents).into_any_element(),
            actions.into_any_element(),
        ])
    }
}
