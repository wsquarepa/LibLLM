//! The Import view as the Library shows it, files dropped on the Library, and the Import…
//! button of the kinds that have one.

use std::path::PathBuf;

use adamantine_app::import::ImportKind;
use gpui::{
    App, Context, Div, DragMoveEvent, Entity, ExternalPaths, Focusable as _, Role, SharedString,
    Stateful, Window, div, prelude::*,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{ActiveTheme as _, Disableable as _, IconName, Sizable as _, h_flex, v_flex};

use super::editing::Leave;
use super::{GAP, Kind, Library, LibraryEvent};
use crate::import_view::{ImportView, drop_overlay};

pub const IMPORT_BACK_SELECTOR: &str = "library-import-back";

/// An import that waits for the unsaved-changes guard to let the editor's draft go.
pub(super) enum HeldImport {
    /// Files dropped on the Library, for a new Import view.
    Files(Vec<PathBuf>),
    /// The Import view of a commit that finished while the Library was closed.
    View {
        view: Entity<ImportView>,
        from_outside: bool,
    },
}

/// The Import view while the Library shows it.
pub(super) struct OpenImport {
    view: Entity<ImportView>,
    /// Whether the view was reached from outside the Library, so that leaving it closes the
    /// Library rather than returning to the list.
    from_outside: bool,
}

impl OpenImport {
    fn finished(&self) -> Leave {
        if self.from_outside {
            Leave::CloseLibrary
        } else {
            Leave::ToList
        }
    }
}

impl Kind {
    /// The kind an Import… button of this kind's view forces, for a kind that has the button.
    pub(super) fn import_kind(self) -> Option<ImportKind> {
        match self {
            Self::Character => Some(ImportKind::CharacterCard),
            Self::Persona => Some(ImportKind::Persona),
            Self::SamplingPreset => None,
        }
    }
}

impl Library {
    /// The Import view, while the Library shows it.
    pub fn import_view(&self) -> Option<&Entity<ImportView>> {
        self.import.as_ref().map(|open| &open.view)
    }

    /// Shows `view` in place of the list. `from_outside` says leaving it closes the Library. An
    /// open sampling preset editor is left first, through the unsaved-changes guard when its
    /// draft changed; cancelling the guard keeps the editor and shows nothing.
    pub(crate) fn show_import(
        &mut self,
        view: Entity<ImportView>,
        from_outside: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.editor.is_some() {
            self.held_import = Some(HeldImport::View { view, from_outside });
            self.request_leave(Leave::Import, window, cx);
            return;
        }
        self.held_import = None;
        window.focus(&view.focus_handle(cx), cx);
        self.import = Some(OpenImport { view, from_outside });
        cx.notify();
    }

    fn import_committing(&self, cx: &App) -> bool {
        self.import
            .as_ref()
            .is_some_and(|open| open.view.read(cx).is_committing())
    }

    /// Answers Escape in the Import view: whether the Library may close now. While the commit
    /// runs it may, and the commit finishes on its own; otherwise the view is left as Back
    /// leaves it.
    pub(super) fn dismiss_import(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(finished) = self.import.as_ref().map(OpenImport::finished) else {
            return true;
        };
        if self.import_committing(cx) {
            return true;
        }
        self.leave_import(finished, window, cx);
        false
    }

    pub(super) fn leave_import(
        &mut self,
        leave: Leave,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.import = None;
        match leave {
            Leave::CloseLibrary => cx.emit(LibraryEvent::Close),
            _ => {
                self.detail_view = false;
                window.focus(&self.filter_focus(cx), cx);
            }
        }
        cx.notify();
    }

    /// Whether a drop on the Library imports now: no data operation runs, and no question or
    /// other dialog is open over the Library, which would hold the focus.
    fn accepts_drop(&self, window: &Window, cx: &App) -> bool {
        self.data_operations.running().is_none() && self.focus.contains_focused(window, cx)
    }

    /// Imports dropped files into a new Import view, once the unsaved-changes guard has let a
    /// changed draft go. Cancelling the guard drops the import.
    pub(super) fn files_dropped(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(paths) = self.file_drag.take() else {
            return;
        };
        cx.notify();
        if !self.accepts_drop(window, cx) {
            tracing::info!(
                files = paths.paths().len(),
                result = "ignored",
                "library.drop"
            );
            return;
        }
        let paths = paths.paths().to_vec();
        if self.editor.is_some() {
            self.held_import = Some(HeldImport::Files(paths));
            self.request_leave(Leave::Import, window, cx);
        } else {
            cx.emit(LibraryEvent::ImportFiles(paths));
        }
    }

    /// Goes on with the import the unsaved-changes guard held back, once the editor is gone.
    pub(super) fn import_held(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.held_import.take() {
            Some(HeldImport::Files(paths)) => cx.emit(LibraryEvent::ImportFiles(paths)),
            Some(HeldImport::View { view, from_outside }) => {
                self.show_import(view, from_outside, window, cx);
            }
            None => {}
        }
    }

    /// Drops the import the unsaved-changes guard held back.
    pub(super) fn forget_held_import(&mut self) {
        self.held_import = None;
    }

    pub(super) fn file_drag_moved(
        &mut self,
        event: &DragMoveEvent<ExternalPaths>,
        cx: &mut Context<Self>,
    ) {
        let over = event
            .bounds
            .contains(&event.event.position)
            .then(|| event.drag(cx).clone());
        if self.file_drag != over {
            self.file_drag = over;
            cx.notify();
        }
    }

    /// The "Drop to import" overlay, while dragged files are over a Library that imports them.
    pub(super) fn drop_overlay(&mut self, window: &Window, cx: &App) -> Option<Stateful<Div>> {
        if !cx.has_active_drag() {
            self.file_drag = None;
        }
        (self.file_drag.is_some() && self.accepts_drop(window, cx)).then(|| drop_overlay(cx))
    }

    /// The Import view with its header, which takes the whole of the modal.
    pub(super) fn import_page(
        &self,
        open: &OpenImport,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let breadcrumb: SharedString = "Library / Import".into();
        let committing = open.view.read(cx).is_committing();
        let finished = open.finished();
        let header = h_flex()
            .gap_2()
            .child(
                div()
                    .debug_selector(|| IMPORT_BACK_SELECTOR.to_owned())
                    .child(
                        Button::new(IMPORT_BACK_SELECTOR)
                            .small()
                            .ghost()
                            .icon(IconName::ArrowLeft)
                            .label("Back")
                            .disabled(committing)
                            .on_click(cx.listener(move |library, _, window, cx| {
                                library.leave_import(finished, window, cx);
                            })),
                    ),
            )
            .child(
                div()
                    .id("library-import-breadcrumb")
                    .role(Role::Label)
                    .aria_label(breadcrumb.clone())
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(breadcrumb),
            )
            .child(self.close_button(cx.theme().foreground, cx));
        v_flex()
            .size_full()
            .gap(GAP)
            .child(header)
            .child(div().flex_1().min_h_0().child(open.view.clone()))
    }
}
