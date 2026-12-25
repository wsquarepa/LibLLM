//! Taking files dropped from the platform, and the overlay shown while they are over a place that
//! takes them, which says what dropping them does.

use std::path::PathBuf;

use adamantine_app::import::{ImportSurface, kinds_reading_file};
use gpui::{
    App, Canvas, DispatchPhase, Div, Hitbox, HitboxBehavior, MouseUpEvent, Role, Stateful, Window,
    canvas, div, prelude::*,
};
use gpui_component::{ActiveTheme as _, StyledExt as _};

use crate::theme::type_scale::HEADING_SIZE;

pub const IMPORT_DROP_OVERLAY_SELECTOR: &str = "import-drop-overlay";
pub const ATTACH_DROP_OVERLAY_SELECTOR: &str = "attach-drop-overlay";

/// What dropping files does. All the files of one drop go the same way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DropAction {
    Import,
    Attach,
}

impl DropAction {
    /// What dropping `paths` beside a chat does: they import when any of them has an extension an
    /// import reads, and the Import view lists the others with the reason they cannot. Otherwise
    /// they attach to the message.
    pub(crate) fn beside_chat(paths: &[PathBuf]) -> Self {
        let importable =
            |path: &PathBuf| !kinds_reading_file(path, ImportSurface::DesktopApp).is_empty();
        if paths.iter().any(importable) {
            Self::Import
        } else {
            Self::Attach
        }
    }
}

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
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |_, hitbox, window, _| {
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
pub(crate) fn drop_overlay(action: DropAction, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    let (selector, label_selector, label) = match action {
        DropAction::Import => (
            IMPORT_DROP_OVERLAY_SELECTOR,
            "import-drop-label",
            "Drop to import",
        ),
        DropAction::Attach => (
            ATTACH_DROP_OVERLAY_SELECTOR,
            "attach-drop-label",
            "Drop to attach",
        ),
    };
    div()
        .id(selector)
        .debug_selector(|| selector.to_owned())
        .role(Role::Status)
        .aria_label(label)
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
                .debug_selector(|| label_selector.to_owned())
                .px_4()
                .py_2()
                .rounded(theme.radius_lg)
                .bg(theme.background)
                // The dimmed page behind can have the box's own colour.
                .border_1()
                .border_color(theme.ring)
                .text_size(HEADING_SIZE)
                .font_semibold()
                .child(label),
        )
}
