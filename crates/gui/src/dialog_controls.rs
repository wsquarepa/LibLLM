//! The modal frame of the Library, Settings and the new-chat wizard, the 32 px controls in their
//! bars and panels, and what those controls need to know about the dialog surface they sit on.

use gpui::{
    App, ElementId, Entity, FocusHandle, Hsla, Pixels, SharedString, Styled, div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::dialog::{Dialog, DialogEntrance};
use gpui_component::input::{Input, InputState};
use gpui_component::{ActiveTheme as _, Icon, Sizable as _, StyledExt as _, h_flex};
use gpui_kit_assets::IconName;

pub(crate) const CONTROL_SIZE: Pixels = px(32.);
pub(crate) const CONTROL_ICON_SIZE: Pixels = px(14.);
const ICON_BUTTON_ICON_SIZE: Pixels = px(16.);
const CLOSE_ICON_SIZE: Pixels = px(16.);
const BUTTON_PADDING: Pixels = px(12.);
const BUTTON_GAP: Pixels = px(6.);
/// The dialog surface's border, on each side.
pub(crate) const DIALOG_BORDER: Pixels = px(1.);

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

/// Makes `dialog` the frame of a modal view of its own, `content`: `width` wide, unpadded and
/// centred, shown at once, with no close button of its own, never closed by a click outside it,
/// and leaving Enter to the focused control instead of closing.
pub(crate) fn modal_frame<V: Render>(dialog: Dialog, width: Pixels, content: Entity<V>) -> Dialog {
    dialog
        .w(width)
        .p(px(0.))
        .centered()
        .entrance(DialogEntrance::None)
        .overlay_closable(false)
        .close_button(false)
        .on_ok(|_, _, _| false)
        .content(move |body, _, _| body.child(content.clone()))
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

/// The button that closes a dialog, with its icon in `color`.
pub(crate) fn close_button(id: impl Into<ElementId>, color: Hsla) -> Button {
    Button::new(id)
        .ghost()
        .size(CONTROL_SIZE)
        .p_0()
        // The toolkit's icon slot derives its size from the theme font size.
        .child(
            Icon::new(IconName::Close)
                .with_size(CLOSE_ICON_SIZE)
                .text_color(color),
        )
        .accessibility_label("Close")
}

/// A search field with its icon, named `label` for a screen reader. The input's state holds the
/// placeholder.
pub(crate) fn search_field(
    state: &Entity<InputState>,
    label: &'static str,
    cx: &App,
) -> impl IntoElement + use<> {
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
