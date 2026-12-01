//! Taking files dropped from the platform, and the "Drop to import" overlay shown while they are
//! over a place that imports them.

use std::rc::Rc;

use gpui::{
    App, Canvas, DispatchPhase, Div, Hitbox, HitboxBehavior, MouseUpEvent, Role, Stateful, Window,
    canvas, div, prelude::*,
};
use gpui_component::{ActiveTheme as _, StyledExt as _};

use crate::theme::type_scale::HEADING_SIZE;

pub const IMPORT_DROP_OVERLAY_SELECTOR: &str = "import-drop-overlay";

/// A layer over its positioned parent, under the parent's other children, that calls `dropped`
/// when a drag ends over it with nothing in front of it, within its own dialog, blocking the
/// pointer. GPUI's hit test does not see a dialog stacked over the dialog the layer is in, so a
/// caller inside a dialog decides itself whether such a drop counts.
///
/// GPUI's own `on_drop` fires only on a hovered element, and a file drop leaves the input
/// modality as it was, so after a key press no element counts as hovered and the drop would be
/// lost. This layer tests the drop position itself, which does not depend on the modality. The
/// dragged files are not part of the event: the caller keeps them from its `on_drag_move` of
/// `ExternalPaths`, which also tells a file drag from any other drag.
pub(crate) fn file_drop_layer(dropped: impl Fn(&mut Window, &mut App) + 'static) -> Canvas<Hitbox> {
    let dropped = Rc::new(dropped);
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |_, hitbox, window, _| {
            let dropped = dropped.clone();
            window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                if phase == DispatchPhase::Bubble
                    && cx.has_active_drag()
                    && hitbox.is_hovered_at(event.position, window)
                {
                    dropped(window, cx);
                }
            });
        },
    )
    .absolute()
    .inset_0()
}

/// Covers its positioned parent. It has no hitbox, so the drop still reaches what lies under it.
pub(crate) fn drop_overlay(cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    div()
        .id(IMPORT_DROP_OVERLAY_SELECTOR)
        .debug_selector(|| IMPORT_DROP_OVERLAY_SELECTOR.to_owned())
        .role(Role::Status)
        .aria_label("Drop to import")
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .bg(theme.overlay)
        .border_2()
        .border_color(theme.ring)
        .child(
            div()
                .px_4()
                .py_2()
                .rounded(theme.radius_lg)
                .bg(theme.background)
                .text_size(HEADING_SIZE)
                .font_semibold()
                .child("Drop to import"),
        )
}
