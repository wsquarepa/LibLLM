//! The bar over the cards or rows, with the filter, Import… and New, and what a kind that holds
//! nothing shows in their place.

use gpui::{Context, Div, Pixels, div, prelude::*, px};
use gpui_component::button::ButtonVariants as _;
use gpui_component::{ActiveTheme as _, Disableable as _, h_flex, v_flex};
use gpui_kit_assets::IconName;

use super::detail::marked;
use super::{
    EMPTY_NEW_SELECTOR, EMPTY_SELECTOR, FILTER_SELECTOR, IMPORT_SELECTOR, Kind, Library,
    LibraryEvent, NEW_SELECTOR,
};
use crate::dialog_controls::{labelled_button, search_field};

const GAP: Pixels = px(8.);
const EMPTY_GAP: Pixels = px(12.);

impl Library {
    /// New, for a kind the Library can create. Characters and Personas have no editor here, so
    /// they have none until the Library gains one.
    fn new_button(&self, selector: &'static str, cx: &Context<Self>) -> Option<Div> {
        match self.kind {
            Kind::SamplingPreset => Some(marked(
                selector,
                labelled_button(selector, Some(IconName::Plus), "New", None)
                    .primary()
                    .on_click(cx.listener(|library, _, window, cx| library.new_preset(window, cx))),
            )),
            Kind::RegexRule => Some(marked(
                selector,
                labelled_button(selector, Some(IconName::Plus), "New", None)
                    .primary()
                    .on_click(
                        cx.listener(|library, _, window, cx| library.new_regex_rule(window, cx)),
                    ),
            )),
            Kind::Character | Kind::Persona => None,
        }
    }

    /// Import…, for a kind that has it, which asks for files and imports them as that kind.
    fn import_button(&self, cx: &Context<Self>) -> Option<Div> {
        let kind = self.kind.import_kind()?;
        Some(marked(
            IMPORT_SELECTOR,
            labelled_button(IMPORT_SELECTOR, Some(IconName::Download), "Import…", None)
                .disabled(self.data_operations.running().is_some())
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.emit(LibraryEvent::ChooseImportFiles(kind));
                })),
        ))
    }

    pub(super) fn toolbar(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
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
            .children(self.import_button(cx))
            .children(self.new_button(NEW_SELECTOR, cx))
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
                    .child(self.kind.empty_label()),
            )
            .children(self.new_button(EMPTY_NEW_SELECTOR, cx))
    }
}
