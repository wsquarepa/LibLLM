//! The bar over the cards or rows, with the filter and New, and what a kind that holds nothing
//! shows in their place.

use gpui::{Context, Div, Pixels, div, prelude::*, px};
use gpui_component::button::ButtonVariants as _;
use gpui_component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit_assets::IconName;

use super::detail::marked;
use super::{EMPTY_NEW_SELECTOR, EMPTY_SELECTOR, Kind, Library, NEW_SELECTOR};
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
            Kind::Character | Kind::Persona => None,
        }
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
