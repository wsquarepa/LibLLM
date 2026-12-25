//! What rests on the composer card's top edge: the docked banner about the open session, which
//! the drawer covers while it is open, and the layer that floats what is only shown for a moment
//! over the messages instead of in the flow.

use gpui::{
    AnyElement, App, Context, Div, ElementId, FontWeight, Hsla, InteractiveElement as _,
    IntoElement, ParentElement as _, Pixels, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName;

use super::condensing::CONDENSE_FAILED_TITLE;
use super::{
    BANNER_DISMISS_SELECTOR, CHOOSE_CHARACTER_SELECTOR, COMMAND_NOTE_SELECTOR,
    CONDENSE_DETAILS_SELECTOR, CONDENSE_RETRY_SELECTOR, ChatView, ChatViewEvent,
    DOCKED_BANNER_SELECTOR, REVIEW_SESSION_ROLES_SELECTOR,
};
use crate::theme::type_scale::{SECONDARY_SIZE, SUPPORTING_SIZE};

/// How far in from each side of the card what is docked on it sits. It has to be more than the
/// card's corner radius, so that its square bottom corners meet the straight part of that edge.
const SURFACE_INSET: Pixels = px(22.);
const SURFACE_RADIUS: Pixels = px(12.);

pub(super) const BANNER_PADDING_TOP: Pixels = px(10.);
pub(super) const BANNER_PADDING_BOTTOM: Pixels = px(12.);
const BANNER_PADDING_X: Pixels = px(12.);
const NOTE_PADDING_Y: Pixels = px(8.);
const NOTE_BORDER: Pixels = px(1.);
pub(super) const BANNER_GAP: Pixels = px(8.);
const BANNER_FILL_ALPHA: f32 = 0.08;
const BANNER_BORDER_ALPHA: f32 = 0.35;
const TITLE_GAP: Pixels = px(8.);
pub(super) const TITLE_LINE_HEIGHT: Pixels = px(18.);
const WARNING_ICON_SIZE: Pixels = px(16.);
const DISMISS_SIZE: Pixels = px(20.);
const DISMISS_ICON_SIZE: Pixels = px(12.);
pub(super) const BUTTON_HEIGHT: Pixels = px(26.);
const BUTTON_PADDING_X: Pixels = px(10.);
const BUTTON_RADIUS: Pixels = px(8.);
/// The line height of the banner's description and of its button's label.
const TEXT_LINE_HEIGHT: Pixels = px(16.);
/// The lines of a role problem shown at once, which leaves a low window the composer and some of the
/// conversation. A longer problem scrolls, as the half line tells.
const PROBLEM_LINES: f32 = 3.5;

const ROLE_BANNER_TITLE: &str = "Check this session's roles";
const CHARACTER_DELETED: &str = "This session's character was deleted.";
pub(super) const CHOOSE_CHARACTER_LABEL: &str = "Choose a character\u{2026}";
const REVIEW_ROLES_LABEL: &str = "Review roles";
const DISMISS_LABEL: &str = "Dismiss banner";
const RETRY_LABEL: &str = "Retry";
const DETAILS_LABEL: &str = "Details";

/// A column out of the flow, as wide as the `relative` element it is put in and stacked up from
/// that element's top edge, so what it holds takes no room from the messages under it. It keeps
/// the pointer from reaching them.
pub(super) fn floating_layer() -> Div {
    v_flex()
        .absolute()
        .bottom_full()
        .left_0()
        .right_0()
        .gap(BANNER_GAP)
        .occlude()
}

/// What the last command or action told the user, `note`, on a card of its own, since it floats
/// over the messages.
pub(super) fn note_element(note: SharedString, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    div()
        .id(COMMAND_NOTE_SELECTOR)
        .role(gpui::Role::Alert)
        .aria_label(note.clone())
        .debug_selector(|| COMMAND_NOTE_SELECTOR.to_owned())
        .mx(SURFACE_INSET)
        .px(BANNER_PADDING_X)
        .py(NOTE_PADDING_Y)
        .rounded(SURFACE_RADIUS)
        .border(NOTE_BORDER)
        .border_color(theme.border)
        .bg(theme.popover)
        .text_size(SECONDARY_SIZE)
        .line_height(TEXT_LINE_HEIGHT)
        .text_color(theme.warning)
        .child(note)
}

/// The height of a note of one line and the gap under it. A longer note scrolls where there is no
/// more room than that.
pub(super) fn note_room() -> Pixels {
    NOTE_BORDER * 2. + NOTE_PADDING_Y * 2. + TEXT_LINE_HEIGHT + BANNER_GAP
}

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
    /// The banner that rests on the card about state that lasts for the session: the one about a
    /// deleted character first, then the one about a failed condensing, the one about the roles,
    /// and the one about the Server template last. It stays in the flow while the drawer floats
    /// over it.
    pub(super) fn docked_element(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.deleted_character_banner(window, cx)
            .map(IntoElement::into_any_element)
            .or_else(|| self.condense_banner(cx).map(IntoElement::into_any_element))
            .or_else(|| self.role_banner(cx).map(IntoElement::into_any_element))
            .or_else(|| {
                self.template_banner_element(cx)
                    .map(IntoElement::into_any_element)
            })
    }

    /// Why the open session's roles could not be read, unless its banner was closed.
    fn undismissed_role_problem(&self) -> Option<SharedString> {
        self.shown()
            .and_then(|shown| shown.role_problem.clone())
            .filter(|problem| self.open.dismissed_role_problem.as_ref() != Some(problem))
    }

    /// Closes the banner until another session is shown or the problem changes.
    fn dismiss_role_banner(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open.dismissed_role_problem = self.undismissed_role_problem();
        // The button that had the focus goes with the banner.
        window.focus(&self.composer_focus(cx), cx);
        cx.notify();
    }

    fn role_banner(&self, cx: &mut Context<Self>) -> Option<Div> {
        let problem = self.undismissed_role_problem()?;
        let muted = cx.theme().muted_foreground;
        let dismiss = Button::new(BANNER_DISMISS_SELECTOR)
            .debug_selector(|| BANNER_DISMISS_SELECTOR.to_owned())
            .ghost()
            .flex_shrink_0()
            .size(DISMISS_SIZE)
            .p_0()
            .rounded(BUTTON_RADIUS)
            .accessibility_label(DISMISS_LABEL)
            .tooltip(DISMISS_LABEL)
            .child(
                Icon::new(IconName::Close)
                    .with_size(DISMISS_ICON_SIZE)
                    .text_color(muted),
            )
            .on_click(cx.listener(|view, _, window, cx| view.dismiss_role_banner(window, cx)));
        let review = banner_button(REVIEW_SESSION_ROLES_SELECTOR, REVIEW_ROLES_LABEL)
            .primary()
            .on_click(cx.listener(|_, _, _, cx| cx.emit(ChatViewEvent::ReviewRoles)));
        Some(
            banner(ROLE_BANNER_TITLE, Some(dismiss), cx)
                .child(
                    div()
                        .id("role-problem")
                        .max_h(TEXT_LINE_HEIGHT * PROBLEM_LINES)
                        .overflow_y_scroll()
                        .text_size(SECONDARY_SIZE)
                        .line_height(TEXT_LINE_HEIGHT)
                        .text_color(muted)
                        .child(problem),
                )
                .child(h_flex().child(review)),
        )
    }

    /// The banner of a session whose every character was deleted, which cannot send until
    /// another character is chosen. It cannot be dismissed.
    fn deleted_character_banner(&self, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        if !self.character_deleted(cx) {
            return None;
        }
        let choose = banner_button(CHOOSE_CHARACTER_SELECTOR, CHOOSE_CHARACTER_LABEL).primary();
        let choose =
            self.chips
                .read(cx)
                .replacement_button(choose, self.chips.downgrade(), window, cx);
        Some(banner(CHARACTER_DELETED, None, cx).child(h_flex().child(choose)))
    }

    /// The banner about a condensing that failed, with Retry, disabled with the reason while
    /// condensing cannot run, and Details.
    fn condense_banner(&self, cx: &mut Context<Self>) -> Option<Div> {
        self.condense_failure()?;
        let waits = self
            .condense_retry_blocked()
            .map(|blocked| blocked.reason());
        let retry = banner_button(CONDENSE_RETRY_SELECTOR, RETRY_LABEL)
            .primary()
            .disabled(waits.is_some())
            // The toolkit gives a button its tooltip as its accessible description.
            .when_some(waits, |button, reason| button.tooltip(reason))
            .on_click(cx.listener(|view, _, window, cx| view.retry_condensing(window, cx)));
        let details = banner_button(CONDENSE_DETAILS_SELECTOR, DETAILS_LABEL)
            .outline()
            .on_click(cx.listener(|view, _, window, cx| view.show_condense_details(window, cx)));
        Some(
            banner(CONDENSE_FAILED_TITLE, None, cx)
                .child(h_flex().gap(BANNER_GAP).child(retry).child(details)),
        )
    }
}

/// A docked banner reading `title` beside a warning sign, with `trailing` at the end of that
/// line. The caller adds what goes under it.
pub(super) fn banner(title: impl IntoElement, trailing: Option<Button>, cx: &App) -> Div {
    banner_with_icon(
        IconName::TriangleAlert,
        cx.theme().warning,
        title,
        trailing,
        cx,
    )
    .debug_selector(|| DOCKED_BANNER_SELECTOR.to_owned())
}

/// A banner reading `title` beside `icon` in `icon_colour`, with `trailing` at the end of
/// that line. The caller adds what goes under it.
pub(super) fn banner_with_icon(
    icon: IconName,
    icon_colour: Hsla,
    title: impl IntoElement,
    trailing: Option<Button>,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    let title = h_flex()
        .gap(TITLE_GAP)
        .items_center()
        .child(
            Icon::new(icon)
                .with_size(WARNING_ICON_SIZE)
                .flex_shrink_0()
                .text_color(icon_colour),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(SUPPORTING_SIZE)
                .line_height(TITLE_LINE_HEIGHT)
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.foreground)
                .child(title),
        )
        .children(trailing);
    docked_surface()
        .bg(theme.foreground.alpha(BANNER_FILL_ALPHA))
        .border_color(theme.foreground.alpha(BANNER_BORDER_ALPHA))
        .pt(BANNER_PADDING_TOP)
        .pb(BANNER_PADDING_BOTTOM)
        .px(BANNER_PADDING_X)
        .gap(BANNER_GAP)
        .child(title)
}

/// `banner` tinted as it looks over the pane, but opaque, so that the messages it floats over do
/// not show through.
pub(super) fn floating_banner(banner: Div, cx: &App) -> Div {
    let theme = cx.theme();
    let tint = |alpha| theme.background.blend(theme.foreground.alpha(alpha));
    banner
        .bg(tint(BANNER_FILL_ALPHA))
        .border_color(tint(BANNER_BORDER_ALPHA))
}

/// An action button of a banner, labelled `label`, which is cut short where the banner is too
/// narrow for it, and found by `selector`.
pub(super) fn banner_button(
    selector: impl Into<SharedString>,
    label: impl Into<SharedString>,
) -> Button {
    let (selector, label) = (selector.into(), label.into());
    Button::new(ElementId::Name(selector.clone()))
        .debug_selector(move || selector.to_string())
        .h(BUTTON_HEIGHT)
        .max_w_full()
        .px(BUTTON_PADDING_X)
        .rounded(BUTTON_RADIUS)
        .accessibility_label(label.clone())
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_size(SECONDARY_SIZE)
                .line_height(TEXT_LINE_HEIGHT)
                .font_weight(FontWeight::MEDIUM)
                .child(label),
        )
}
