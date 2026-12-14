//! The modal frame of the Library, Settings, the new-chat wizard and Edit group…, the parts each of
//! them is built from, and the 32 px controls in those.
//!
//! What a modal shows is a column: a [`header_bar`] and a [`footer_bar`], which keep their height
//! and their buttons in every window, and between them a [`page`], which takes the room they leave
//! and scrolls.

use std::ops::Range;

use gpui::{
    AnyElement, AnyView, App, Bounds, Div, ElementId, Entity, FocusHandle, Pixels, Role,
    ScrollHandle, SharedString, Size, Styled, StyledText, Window, div, point, prelude::*, px, size,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::dialog::{Cancel, Dialog, DialogEntrance};
use gpui_component::input::{Input, InputState};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::slider::Slider;
use gpui_component::{
    ActiveTheme as _, Icon, Sizable as _, StyledExt as _, h_flex, v_flex, window_paddings,
};
use gpui_kit_assets::IconName;

use crate::app_view::feedback::show_report;
use crate::cut_text::watch_cut;
use crate::theme::type_scale::SUPPORTING_SIZE;

pub(crate) const CONTROL_SIZE: Pixels = px(32.);
pub(crate) const CONTROL_ICON_SIZE: Pixels = px(14.);
const ICON_BUTTON_ICON_SIZE: Pixels = px(16.);
const CLOSE_ICON_SIZE: Pixels = px(16.);
const BUTTON_PADDING: Pixels = px(12.);
const BUTTON_GAP: Pixels = px(6.);
/// Two of these lines fit in the height of a control.
const ERROR_LINE_HEIGHT: Pixels = px(15.);
/// How far the letters of the last line reach below it, where the clamp would cut them.
const ERROR_DESCENT: Pixels = px(1.);
const ERROR_DETAILS_GAP: Pixels = px(8.);
/// The dialog surface's border, on each side.
pub(crate) const DIALOG_BORDER: Pixels = px(1.);
const BAR_PADDING_X: Pixels = px(16.);
/// Centres the controls of a bar in its 56 px.
const BAR_PADDING_Y: Pixels = px(12.);
const BAR_GAP: Pixels = px(8.);
const COLUMN_GAP: Pixels = px(24.);
const COLUMN_MIN_WIDTH: Pixels = px(340.);

/// The radius of a fill that meets a corner of the dialog surface. The dialog does not clip its
/// children to its rounded corners, so such a fill rounds its own corner, inside the border.
pub(crate) fn inner_corner(cx: &App) -> Pixels {
    cx.theme().radius_lg - DIALOG_BORDER
}

/// A focus handle that Tab stops on, for an element such as a dialog's rail that is not itself a
/// control. GPUI reads the Tab order from a tracked handle, not from the element, so the stop is
/// set on the handle.
pub(crate) fn tab_stop_focus(cx: &mut App) -> FocusHandle {
    cx.focus_handle().tab_stop(true)
}

/// The share of the window a modal takes in each dimension.
const DIALOG_VIEWPORT_SHARE: f32 = 0.85;

/// One dimension of a modal's surface: [`DIALOG_VIEWPORT_SHARE`] of `available`, never less than
/// `minimum`, and never more than `available` less `margin`, which wins in a window too small
/// for `minimum`.
fn dialog_extent(minimum: Pixels, available: Pixels, margin: Pixels) -> Pixels {
    (available * DIALOG_VIEWPORT_SHARE)
        .max(minimum)
        .min(available - margin)
}

/// The width and height a modal's surface takes in `window`, given the smallest it should be
/// when the window has room for it. Computed on every render so the modal follows a resize.
pub(crate) fn dialog_size(minimum: Size<Pixels>, window: &Window, cx: &App) -> Size<Pixels> {
    let viewport = window.viewport_size();
    let padding = window_paddings(window);
    let margin = cx.theme().spacing_tokens().lg * 2.;
    size(
        dialog_extent(
            minimum.width,
            viewport.width - padding.left - padding.right,
            margin,
        ),
        dialog_extent(
            minimum.height,
            viewport.height - padding.top - padding.bottom,
            margin,
        ),
    )
}

/// Makes `dialog` the frame of a modal view of its own, `content`, which fills it: the size that
/// [`dialog_size`] gives for `minimum`, unpadded and centred, shown at once, with no close button
/// of its own, never closed by a click outside it, and leaving Enter to the focused control instead
/// of closing.
pub(crate) fn modal_frame(
    dialog: Dialog,
    minimum: Size<Pixels>,
    content: AnyView,
    window: &Window,
    cx: &App,
) -> Dialog {
    let Size { width, height } = dialog_size(minimum, window, cx);
    dialog
        .w(width)
        .h(height)
        .p(px(0.))
        .centered()
        .entrance(DialogEntrance::None)
        .overlay_closable(false)
        .close_button(false)
        .on_ok(|_, _, _| false)
        .content(move |body, _, _| body.min_h_0().child(content.clone()))
}

/// The room between a dialog's bars for one field or pane, which fills it and scrolls within
/// itself.
pub(crate) fn room() -> Div {
    v_flex().flex_1().min_h_0()
}

/// Two columns of a [`page`], one under the other where it is too narrow for both.
pub(crate) fn columns(pair: [Div; 2]) -> Div {
    h_flex()
        .flex_wrap()
        .items_start()
        .gap(COLUMN_GAP)
        .children(pair.map(|column| column.flex_1().min_w(COLUMN_MIN_WIDTH)))
}

fn bar(cx: &App) -> Div {
    h_flex()
        .flex_shrink_0()
        .gap(BAR_GAP)
        .px(BAR_PADDING_X)
        .py(BAR_PADDING_Y)
        .border_color(cx.theme().border)
}

/// The top of a dialog: `title` in the room that `close`, the button at the end, leaves it. A title
/// too long for that is the one to be cut short.
pub(crate) fn header_bar(title: impl IntoElement, close: impl IntoElement, cx: &App) -> Div {
    bar(cx)
        .border_b_1()
        .child(div().flex_1().min_w_0().child(title))
        .child(close)
}

/// The bottom of a dialog: `said`, such as why the dialog's work failed, in the room that
/// `buttons` leave it, so that it moves none of them.
pub(crate) fn footer_bar(
    leading: Option<AnyElement>,
    said: Option<AnyElement>,
    buttons: impl IntoIterator<Item = AnyElement>,
    cx: &App,
) -> Div {
    bar(cx)
        .border_t_1()
        .children(leading)
        .child(h_flex().flex_1().min_w_0().children(said))
        .children(buttons)
}

/// What a dialog shows between its bars: `content`, which scrolls when the room is too low for it,
/// with the position kept by `scroll`.
pub(crate) fn page(
    id: impl Into<ElementId>,
    scroll: &ScrollHandle,
    content: impl IntoElement,
) -> Div {
    div()
        .relative()
        .flex_1()
        .min_h_0()
        .child(
            div()
                .id(id)
                .size_full()
                .overflow_y_scroll()
                .track_scroll(scroll)
                .child(content),
        )
        .vertical_scrollbar(scroll)
}

/// Scrolls as little as shows what is at `within` of the content of `scroll`, from its top.
pub(crate) fn scroll_to(scroll: &ScrollHandle, within: Range<Pixels>) {
    let room = scroll.bounds().size.height;
    let at = scroll.offset().y;
    let at = at.min(room - within.end).max(-within.start);
    scroll.set_offset(point(px(0.), at));
}

/// [`scroll_to`] what was last drawn at `bounds`.
pub(crate) fn scroll_to_drawn(scroll: &ScrollHandle, bounds: Bounds<Pixels>) {
    let top = scroll.bounds().top() + scroll.offset().y;
    scroll_to(scroll, bounds.top() - top..bounds.bottom() - top);
}

/// A square button that holds only `icon`, named `name` for assistive technology. The caller adds
/// the tooltip, which says the name or why the button is disabled.
pub(crate) fn icon_button(
    id: impl Into<ElementId>,
    icon: impl Into<Icon>,
    name: impl Into<SharedString>,
) -> Button {
    Button::new(id)
        .size(CONTROL_SIZE)
        .p_0()
        // A child rather than `icon`, which resizes the icon to the button's own icon slot.
        .child(icon.into().with_size(ICON_BUTTON_ICON_SIZE))
        .accessibility_label(name)
}

/// A button with its label between an optional icon on either side. The icons take the label's
/// colour.
pub(crate) fn labelled_button(
    id: impl Into<ElementId>,
    leading: Option<IconName>,
    label: &'static str,
    trailing: Option<IconName>,
) -> Button {
    let icon = |name: IconName| Icon::new(name).with_size(CONTROL_ICON_SIZE);
    Button::new(id)
        .h(CONTROL_SIZE)
        .px(BUTTON_PADDING)
        .accessibility_label(label)
        .child(
            h_flex()
                .gap(BUTTON_GAP)
                .text_base()
                .font_medium()
                .children(leading.map(icon))
                .child(label)
                .children(trailing.map(icon)),
        )
}

/// The button that closes a dialog as Escape does, unless the caller gives it another click.
pub(crate) fn close_button(selector: &'static str, cx: &App) -> Button {
    Button::new(selector)
        .debug_selector(move || selector.to_owned())
        .flex_shrink_0()
        .on_click(|_, window, cx| window.dispatch_action(Box::new(Cancel), cx))
        .ghost()
        .size(CONTROL_SIZE)
        .p_0()
        // The toolkit's icon slot derives its size from the theme font size.
        .child(
            Icon::new(IconName::Close)
                .with_size(CLOSE_ICON_SIZE)
                .text_color(cx.theme().foreground),
        )
        .accessibility_label("Close")
}

/// A search field with its icon, named `label` for a screen reader. The input's state holds the
/// placeholder.
pub(crate) fn search_field<L: Into<SharedString>>(
    state: &Entity<InputState>,
    label: L,
    cx: &App,
) -> impl IntoElement + use<L> {
    let search = Input::new(state)
        .py_0()
        .text_base()
        .aria_label(label)
        .prefix(
            Icon::new(IconName::Search)
                .with_size(CONTROL_ICON_SIZE)
                .text_color(cx.theme().muted_foreground),
        );
    div().w_full().child(Styled::h(search, CONTROL_SIZE))
}

/// The Details button beside text that does not show all of `report`. It opens the whole of it
/// under the heading `title`.
pub(crate) fn details_button(
    selector: impl Into<SharedString>,
    title: &'static str,
    report: SharedString,
) -> impl IntoElement {
    let selector = selector.into();
    let id = selector.clone();
    div()
        .debug_selector(move || selector.to_string())
        .flex_shrink_0()
        .child(
            Button::new(id)
                .link()
                .xsmall()
                .label("Details")
                .accessibility_label(format!("Details of {title}"))
                .on_click(move |_, window, cx| show_report(title, report.clone(), window, cx)),
        )
}

/// Why something `failed`, or a quiet note, for a room of fixed height such as that beside the
/// buttons of a dialog's footer: at most two lines, no taller than a button, so that showing it
/// takes no height from what is around it. Details opens the whole `report` under the heading
/// `title`, and is there when the report says more than `reason` or the reason is cut short.
#[derive(IntoElement)]
pub(crate) struct CutLine {
    pub(crate) failed: bool,
    pub(crate) selector: &'static str,
    pub(crate) details_selector: &'static str,
    pub(crate) title: &'static str,
    pub(crate) reason: SharedString,
    pub(crate) report: SharedString,
}

impl CutLine {
    /// Why something failed, which `title` names in Details.
    pub(crate) fn failure(
        selector: &'static str,
        details_selector: &'static str,
        title: &'static str,
        reason: SharedString,
    ) -> Self {
        Self {
            failed: true,
            selector,
            details_selector,
            title,
            report: reason.clone(),
            reason,
        }
    }
}

impl RenderOnce for CutLine {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            failed,
            selector,
            details_selector,
            title,
            reason,
            report,
        } = self;
        let cut = window.use_keyed_state(selector, cx, |_, _| false);
        let is_cut = *cut.read(cx);
        let shown = StyledText::new(reason.clone());
        let watch = watch_cut(
            shown.layout().clone(),
            reason.clone(),
            is_cut,
            move |now_cut, cx| {
                cut.update(cx, |cut, cx| {
                    *cut = now_cut;
                    cx.notify();
                });
            },
        );
        h_flex()
            .id(selector)
            .debug_selector(|| selector.to_owned())
            .when(failed, |line| line.role(Role::Alert))
            .aria_label(reason.clone())
            .flex_1()
            .min_w_0()
            .gap(ERROR_DETAILS_GAP)
            .text_size(SUPPORTING_SIZE)
            .text_color(if failed {
                cx.theme().danger
            } else {
                cx.theme().muted_foreground
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .line_clamp(2)
                    .text_ellipsis()
                    .line_height(ERROR_LINE_HEIGHT)
                    .pb(ERROR_DESCENT)
                    .child(shown),
            )
            .child(watch)
            .when(is_cut || report != reason, |line| {
                line.child(details_button(details_selector, title, report))
            })
    }
}

/// `slider`, which a press of the pointer moves without focusing it. The toolkit rings a focused
/// slider's thumb however the focus got there, so a drag would otherwise leave behind the ring
/// that is only for keyboard focus. Tab still reaches the slider.
pub(crate) fn pointer_slider(slider: Slider) -> Div {
    div()
        .w_full()
        // GPUI focuses a pressed element unless the press's default is prevented.
        .capture_any_mouse_down(|_, window, _| window.prevent_default())
        .child(slider)
}

#[cfg(test)]
mod tests {
    use gpui::px;

    use super::dialog_extent;

    const MARGIN: gpui::Pixels = px(32.);

    #[test]
    fn a_dialog_takes_85_percent_of_a_large_window() {
        assert_eq!(dialog_extent(px(780.), px(2000.), MARGIN), px(1700.));
    }

    #[test]
    fn a_dialog_never_shrinks_below_its_minimum_while_the_window_has_room() {
        assert_eq!(dialog_extent(px(780.), px(900.), MARGIN), px(780.));
    }

    #[test]
    fn a_window_smaller_than_the_minimum_leaves_the_margin_around_the_dialog() {
        assert_eq!(dialog_extent(px(780.), px(600.), MARGIN), px(568.));
    }
}
