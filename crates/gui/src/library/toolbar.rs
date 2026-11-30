//! The bar over the cards or rows, with the filter, Import and New, and what a kind that holds
//! nothing shows in their place.

use gpui::{Context, Div, Pixels, div, prelude::*, px};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{ActiveTheme as _, Disableable as _, h_flex, v_flex};
use gpui_kit_assets::IconName;

use super::detail::marked;
use super::{
    EMPTY_IMPORT_SELECTOR, EMPTY_NEW_SELECTOR, EMPTY_SELECTOR, IMPORT_SELECTOR, Kind, Library,
    NEW_SELECTOR,
};
use crate::dialog_controls::{labelled_button, search_field};

const GAP: Pixels = px(8.);
const EMPTY_GAP: Pixels = px(12.);

// The Library cannot import anything, and creates only sampling presets, so the other controls
// are drawn switched off. Give them behaviour here once there is an import flow and an editor
// for Characters and Personas.
fn import_unavailable(kind: Kind) -> &'static str {
    match kind {
        // The command needs the data directory to itself.
        Kind::Character | Kind::Persona => {
            "Importing here is not available yet. Quit Adamantine, then use admc import"
        }
        Kind::SamplingPreset => "Importing here is not available yet",
    }
}

const NEW_UNAVAILABLE: &str = "Creating one here is not available yet";

impl Library {
    fn import_button(&self, selector: &'static str) -> Div {
        marked(
            selector,
            labelled_button(selector, Some(IconName::Upload), "Import\u{2026}", None)
                .secondary()
                .disabled(true)
                .tooltip(import_unavailable(self.kind)),
        )
    }

    fn new_button(&self, selector: &'static str, cx: &Context<Self>) -> Div {
        let button: Button = labelled_button(selector, Some(IconName::Plus), "New", None).primary();
        let button = match self.kind {
            Kind::SamplingPreset => button
                .on_click(cx.listener(|library, _, window, cx| library.new_preset(window, cx))),
            Kind::Character | Kind::Persona => button.disabled(true).tooltip(NEW_UNAVAILABLE),
        };
        marked(selector, button)
    }

    pub(super) fn toolbar(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        h_flex()
            .flex_shrink_0()
            .gap(GAP)
            .child(div().flex_1().min_w_0().child(search_field(
                &self.filter,
                self.filter_label(),
                cx,
            )))
            .child(self.import_button(IMPORT_SELECTOR))
            .child(self.new_button(NEW_SELECTOR, cx))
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
            .child(
                h_flex()
                    .gap(GAP)
                    .child(self.import_button(EMPTY_IMPORT_SELECTOR))
                    .child(self.new_button(EMPTY_NEW_SELECTOR, cx)),
            )
    }
}
