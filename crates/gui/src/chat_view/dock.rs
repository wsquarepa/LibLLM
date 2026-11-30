//! What rests on the composer card's top edge: the command drawer, or while that is closed the
//! docked banner about the open session.

use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    Pixels, SharedString, Styled as _, Window, div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName;

use super::{
    BANNER_DISMISS_SELECTOR, ChatView, DOCKED_BANNER_SELECTOR, REVIEW_SESSION_ROLES_SELECTOR,
};
use crate::composer_chips::ChipKind;
use crate::theme::type_scale::{SECONDARY_SIZE, SUPPORTING_SIZE};

/// How far in from each side of the card what is docked on it sits. It has to be more than the
/// card's corner radius, so that its square bottom corners meet the straight part of that edge.
const SURFACE_INSET: Pixels = px(22.);
const SURFACE_RADIUS: Pixels = px(12.);

const BANNER_PADDING_TOP: Pixels = px(10.);
const BANNER_PADDING_BOTTOM: Pixels = px(12.);
const BANNER_PADDING_X: Pixels = px(12.);
const BANNER_GAP: Pixels = px(8.);
const BANNER_FILL_ALPHA: f32 = 0.08;
const BANNER_BORDER_ALPHA: f32 = 0.35;
const TITLE_GAP: Pixels = px(8.);
const TITLE_LINE_HEIGHT: Pixels = px(18.);
const WARNING_ICON_SIZE: Pixels = px(16.);
const DISMISS_SIZE: Pixels = px(20.);
const DISMISS_ICON_SIZE: Pixels = px(12.);
const BUTTON_HEIGHT: Pixels = px(26.);
const BUTTON_PADDING_X: Pixels = px(10.);
const BUTTON_RADIUS: Pixels = px(8.);
/// The line height of the banner's description and of its button's label.
const TEXT_LINE_HEIGHT: Pixels = px(16.);

const ROLE_BANNER_TITLE: &str = "Check this chat's roles";
const REVIEW_ROLES_LABEL: &str = "Review roles";
const DISMISS_LABEL: &str = "Dismiss";

/// The shape of what is docked on the card, which the caller colours. It has no bottom border,
/// because the card's top border closes it.
pub(super) fn docked_surface() -> Div {
    v_flex()
        .mx(SURFACE_INSET)
        .rounded_t(SURFACE_RADIUS)
        .border_t_1()
        .border_l_1()
        .border_r_1()
}

impl ChatView {
    /// What rests on the card: the open command drawer, or else the banner.
    pub(super) fn docked_element(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.drawer_element(window, cx)
            .map(IntoElement::into_any_element)
            .or_else(|| self.role_banner(cx).map(IntoElement::into_any_element))
    }

    /// Why the open session's roles could not be read, unless its banner was closed.
    fn undismissed_role_problem(&self) -> Option<SharedString> {
        self.shown
            .as_ref()
            .and_then(|shown| shown.role_problem.clone())
            .filter(|problem| self.dismissed_role_problem.as_ref() != Some(problem))
    }

    /// Closes the banner until another session is shown or the problem changes.
    fn dismiss_role_banner(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dismissed_role_problem = self.undismissed_role_problem();
        // The button that had the focus goes with the banner.
        window.focus(&self.composer_focus(cx), cx);
        cx.notify();
    }

    fn role_banner(&self, cx: &mut Context<Self>) -> Option<Div> {
        let problem = self.undismissed_role_problem()?;
        let theme = cx.theme();
        let dismiss = Button::new(BANNER_DISMISS_SELECTOR)
            .debug_selector(|| BANNER_DISMISS_SELECTOR.to_owned())
            .ghost()
            .flex_shrink_0()
            .size(DISMISS_SIZE)
            .p_0()
            .rounded(BUTTON_RADIUS)
            .accessibility_label(DISMISS_LABEL)
            .child(
                Icon::new(IconName::Close)
                    .with_size(DISMISS_ICON_SIZE)
                    .text_color(theme.muted_foreground),
            )
            .on_click(cx.listener(|view, _, window, cx| view.dismiss_role_banner(window, cx)));
        let title = h_flex()
            .gap(TITLE_GAP)
            .items_center()
            .child(
                Icon::new(IconName::TriangleAlert)
                    .with_size(WARNING_ICON_SIZE)
                    .flex_shrink_0()
                    .text_color(theme.warning),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(SUPPORTING_SIZE)
                    .line_height(TITLE_LINE_HEIGHT)
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.foreground)
                    .child(ROLE_BANNER_TITLE),
            )
            .child(dismiss);
        let review = Button::new(REVIEW_SESSION_ROLES_SELECTOR)
            .debug_selector(|| REVIEW_SESSION_ROLES_SELECTOR.to_owned())
            .primary()
            .h(BUTTON_HEIGHT)
            .px(BUTTON_PADDING_X)
            .rounded(BUTTON_RADIUS)
            .accessibility_label(REVIEW_ROLES_LABEL)
            .child(
                div()
                    .text_size(SECONDARY_SIZE)
                    .line_height(TEXT_LINE_HEIGHT)
                    .font_weight(FontWeight::MEDIUM)
                    .child(REVIEW_ROLES_LABEL),
            )
            .on_click(cx.listener(|view, _, window, cx| {
                view.open_chip_menu(ChipKind::Character, window, cx);
            }));
        Some(
            docked_surface()
                .debug_selector(|| DOCKED_BANNER_SELECTOR.to_owned())
                .bg(theme.foreground.alpha(BANNER_FILL_ALPHA))
                .border_color(theme.foreground.alpha(BANNER_BORDER_ALPHA))
                .pt(BANNER_PADDING_TOP)
                .pb(BANNER_PADDING_BOTTOM)
                .px(BANNER_PADDING_X)
                .gap(BANNER_GAP)
                .child(title)
                .child(
                    div()
                        .text_size(SECONDARY_SIZE)
                        .line_height(TEXT_LINE_HEIGHT)
                        .text_color(theme.muted_foreground)
                        .child(problem),
                )
                .child(h_flex().child(review)),
        )
    }
}
