//! The modal frame of the Library, Settings and the new-chat wizard, the parts each of
//! them is built from, and the 32 px controls in those.
//!
//! What a modal shows is a column: a [`header_bar`] and a [`footer_bar`], which keep their height
//! and their buttons in every window, and between them a [`page`], which takes the room they leave
//! and scrolls.

use std::ops::Range;

use gpui::{
    AnyView, App, Bounds, Div, ElementId, Entity, FocusHandle, Focusable as _, Pixels, Role,
    ScrollHandle, SharedString, Size, Stateful, Styled, Window, div, point, prelude::*, px, size,
};
use gpui_base::A11yDisabledExt as _;
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::dialog::{Cancel, Dialog, DialogEntrance};
use gpui_component::input::{Escape, Input, InputState, Textarea, TextareaState};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::slider::Slider;
use gpui_component::{
    ActiveTheme as _, Icon, Sizable as _, StyledExt as _, h_flex, v_flex, window_paddings,
};
use gpui_kit_assets::IconName;

use crate::open_dialogs;
use crate::theme::{self, type_scale::HEADING_SIZE};

pub(crate) const CONTROL_SIZE: Pixels = px(32.);
pub(crate) const CONTROL_ICON_SIZE: Pixels = px(14.);
const ICON_BUTTON_ICON_SIZE: Pixels = px(16.);
const CLOSE_ICON_SIZE: Pixels = px(16.);
const BUTTON_PADDING: Pixels = px(12.);
const BUTTON_GAP: Pixels = px(6.);
/// The dialog surface's border, on each side.
pub(crate) const DIALOG_BORDER: Pixels = px(1.);
const BAR_PADDING_X: Pixels = px(16.);
/// Centres the controls of a bar in its 56 px.
const BAR_PADDING_Y: Pixels = px(12.);
const BAR_GAP: Pixels = px(8.);
const BAR_BORDER: Pixels = px(1.);
const CRUMB_GAP: Pixels = px(4.);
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

/// What dims a modal below another dialog. The toolkit has one dim for the window, which it draws
/// under every dialog's surface.
fn dim(cx: &App) -> Div {
    div()
        .absolute()
        .inset(-DIALOG_BORDER)
        .rounded(cx.theme().radius_lg)
        .bg(cx.theme().overlay)
}

/// Makes `dialog`, which [`open_dialogs::open_dialog`] is building, the frame of a modal view of
/// its own, `content`, which fills it: the size that [`dialog_size`] gives for `minimum`,
/// unpadded and centred, shown at once, with no close button of its own, never closed by a click
/// outside it, leaving Enter to the focused control instead of closing, and dimmed while another
/// dialog is over it.
pub(crate) fn modal_frame(
    dialog: Dialog,
    minimum: Size<Pixels>,
    content: AnyView,
    window: &Window,
    cx: &App,
) -> Dialog {
    let Size { width, height } = dialog_size(minimum, window, cx);
    let modal = content.entity_id();
    open_dialogs::modal_built(modal, cx);
    dialog
        .w(width)
        .h(height)
        .p(px(0.))
        .centered()
        .entrance(DialogEntrance::None)
        .overlay_closable(false)
        .close_button(false)
        .on_ok(|_, _, _| false)
        .content(move |body, _, cx| {
            let covered = open_dialogs::is_covered(modal, cx);
            body.relative()
                .min_h_0()
                .child(content.clone())
                .when(covered, |body| body.child(dim(cx)))
        })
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

/// The way back a dialog's view offers, the same in its header as in its footer.
pub(crate) fn back_button(selector: &'static str) -> Button {
    labelled_button(selector, Some(IconName::ArrowLeft), "Back", None).ghost()
}

/// Between the parts of the trail a [`breadcrumb`] shows.
pub(crate) const TRAIL_SEPARATOR: &str = " / ";

/// A header's title for a view inside a dialog's section: what leads to it, muted and the first
/// to be cut short, then its own name. Named `selector` for headless tests and read out as one
/// label.
pub(crate) fn breadcrumb(
    selector: &'static str,
    leading: &[&str],
    name: SharedString,
    cx: &App,
) -> Stateful<Div> {
    h_flex()
        .id(selector)
        .debug_selector(|| selector.to_owned())
        .role(Role::Label)
        .aria_label(format!("{}, {name}", leading.join(", ")))
        .min_w_0()
        .gap(CRUMB_GAP)
        .text_size(HEADING_SIZE)
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_color(cx.theme().muted_foreground)
                .child(format!("{} /", leading.join(TRAIL_SEPARATOR))),
        )
        .child(
            div()
                .flex_shrink_0()
                .max_w_full()
                .truncate()
                .font_semibold()
                .child(name),
        )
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
    leading: Option<Button>,
    said: Option<impl IntoElement>,
    buttons: impl IntoIterator<Item = Button>,
    cx: &App,
) -> Div {
    bar(cx)
        .border_t_1()
        // As tall with no button as with one.
        .min_h(CONTROL_SIZE + BAR_PADDING_Y * 2. + BAR_BORDER)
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

/// Has `element`, a tab stop of the app's own, scrolled into view by the [`page`] or the message
/// list it is on when a key moves the focus to it, as the toolkit's controls are. The toolkit
/// offers no other way to say where a control is than the wrapper that also marks a disabled one.
pub(crate) fn revealed_on_focus(element: Stateful<Div>) -> impl IntoElement {
    element.a11y_disabled(false)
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

/// `element`, scrolled into view in `scroll` as it is drawn. `done` then has to have it drawn again
/// at the new position, and without this.
pub(crate) fn scrolled_into_view(
    element: impl IntoElement,
    scroll: &ScrollHandle,
    done: impl Fn(&mut App) + Clone + 'static,
) -> Div {
    let scroll = scroll.clone();
    v_flex()
        .on_children_prepainted(move |drawn, window, cx| {
            if let Some(place) = drawn.first() {
                scroll_to_drawn(&scroll, *place);
            }
            let done = done.clone();
            window.defer(cx, move |_, cx| done(cx));
        })
        .child(element)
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

/// A button named `selector` with its label between an optional icon on either side. The icons take
/// the label's colour.
pub(crate) fn labelled_button(
    selector: impl Into<SharedString>,
    leading: Option<IconName>,
    label: &'static str,
    trailing: Option<IconName>,
) -> Button {
    let selector = selector.into();
    let icon = |name: IconName| Icon::new(name).with_size(CONTROL_ICON_SIZE);
    Button::new(selector.clone())
        .debug_selector(move || selector.to_string())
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

/// The button that adds a row to a list of a draft. Its place decides its width, so the caller
/// puts it in a row, where it is as wide as `label`.
pub(crate) fn add_button(selector: &'static str, label: &'static str) -> Button {
    labelled_button(selector, Some(IconName::Plus), label, None)
}

/// The button that takes a row out of a list of a draft, which only a save stores, so it is not the
/// red of deleting something stored. `name` says which row to assistive technology.
pub(crate) fn remove_button(id: impl Into<ElementId>, name: impl Into<SharedString>) -> Button {
    icon_button(id, IconName::Close, name)
        .ghost()
        .tooltip("Remove")
}

/// What a form worked out from its other fields, as text that takes the focus, to be selected and
/// scrolled by keyboard, and takes no typing. It is drawn without an input's frame on the fill of
/// read-only text, so it does not look editable, with the focus ring around it while it has the
/// focus. `text` styles the field holding `result`, which is as tall as that leaves it.
pub(crate) fn result_box(
    result: &Entity<TextareaState>,
    label: impl Into<SharedString>,
    text: impl FnOnce(Textarea) -> Textarea,
    window: &Window,
    cx: &App,
) -> Div {
    let focused = result.read(cx).focus_handle(cx).is_focused(window);
    let field = Textarea::new(result)
        .aria_label(label)
        .appearance(false)
        .readonly(true);
    theme::focus_ring(div(), focused, cx)
        .rounded(cx.theme().radius)
        .bg(cx.theme().muted)
        .child(text(field))
}

/// The label over or beside a field of a form. Every field's label is drawn with it, so fields of
/// equal rank look alike.
pub(crate) fn field_label(text: impl Into<SharedString>) -> Div {
    div().text_sm().child(text.into())
}

/// A search field with its icon and a button that clears it, named `label` for a screen reader. The
/// input's state holds the placeholder. Esc in a field that holds text clears it too; an empty
/// field leaves the key to what is outside it.
pub(crate) fn search_field<L: Into<SharedString>>(
    state: &Entity<InputState>,
    label: L,
    cx: &App,
) -> impl IntoElement + use<L> {
    let search = Input::new(state)
        .py_0()
        .text_base()
        .aria_label(label)
        .cleanable(true)
        .prefix(
            Icon::new(IconName::Search)
                .with_size(CONTROL_ICON_SIZE)
                .text_color(cx.theme().muted_foreground),
        );
    let cleared = state.clone();
    div()
        .w_full()
        .capture_action(move |_: &Escape, window, cx| {
            if cleared.read(cx).value().is_empty() {
                return;
            }
            cleared.update(cx, |state, cx| state.clean(window, cx));
            cx.stop_propagation();
        })
        .child(Styled::h(search, CONTROL_SIZE))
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
