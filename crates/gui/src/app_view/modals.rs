//! The one slot that the Library, Settings, the new-chat wizard and Edit group… open in, and the
//! one way they go from it, whatever makes them go.

use std::mem;

use gpui::{
    AnyView, App, Context, Entity, EntityId, FocusHandle, Styled as _, Subscription, Window,
};
use gpui_component::dialog::{Dialog, DialogId};
use gpui_component::{ActiveTheme as _, WindowExt as _};

use super::AppView;
use super::work::Read;
use crate::dialog_controls::modal_frame;
use crate::edit_group::{EditGroupDialog, Next};
use crate::library::{Leave, Library};
use crate::new_chat::NewChatWizard;
use crate::settings_modal::SettingsModal;
use crate::{library, new_chat, settings_modal};

#[derive(Clone)]
pub(super) enum Modal {
    Library(Entity<Library>),
    Settings(Entity<SettingsModal>),
    NewChat(Entity<NewChatWizard>),
    EditGroup(Entity<EditGroupDialog>),
}

impl Modal {
    fn view(&self) -> AnyView {
        match self {
            Self::Library(view) => view.clone().into(),
            Self::Settings(view) => view.clone().into(),
            Self::NewChat(view) => view.clone().into(),
            Self::EditGroup(view) => view.clone().into(),
        }
    }

    fn id(&self) -> EntityId {
        self.view().entity_id()
    }

    /// Answers the dialog's own dismissal, as by Escape: whether the modal may close now. One that
    /// may not asks about its unsaved changes, or leaves what is open inside it instead.
    fn dismissed(&self, window: &mut Window, cx: &mut App) -> bool {
        match self {
            Self::Library(view) => view.update(cx, |view, cx| view.dismissed(window, cx)),
            Self::Settings(view) => !view.read(cx).is_changing_passkey(cx),
            Self::NewChat(_) => true,
            Self::EditGroup(view) => view.update(cx, |view, cx| view.dismissed(window, cx)),
        }
    }

    fn frame(&self, dialog: Dialog, window: &Window, cx: &App) -> Dialog {
        let minimum = match self {
            Self::Library(_) => library::DIALOG_MINIMUM_SIZE,
            Self::Settings(_) => settings_modal::DIALOG_MINIMUM_SIZE,
            Self::NewChat(_) | Self::EditGroup(_) => new_chat::DIALOG_MINIMUM_SIZE,
        };
        let dialog = modal_frame(dialog, minimum, self.view(), window, cx);
        match self {
            Self::Settings(_) => dialog.bg(cx.theme().popover),
            Self::Library(_) | Self::NewChat(_) | Self::EditGroup(_) => dialog,
        }
    }
}

/// Where an open modal is shown.
enum Place {
    /// Nowhere yet, because what it starts on is still being read. Showing it earlier would paint
    /// something else for the time the read takes.
    Awaited {
        /// What gets the focus back when the modal closes.
        returns_focus: FocusHandle,
    },
    Dialog(DialogId),
}

/// A modal that opens whatever else is open. The others open only over the main screen.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Newcomer {
    Library,
    Settings,
}

pub(super) struct OpenModal {
    modal: Modal,
    place: Place,
    _events: Subscription,
}

impl AppView {
    /// The Library, while it is open.
    pub fn library(&self) -> Option<&Entity<Library>> {
        self.modals.iter().find_map(|open| match &open.modal {
            Modal::Library(view) => Some(view),
            _ => None,
        })
    }

    /// Whether the Library has its dialog, which a start that reads first opens only once it has
    /// the editor to show.
    #[doc(hidden)]
    pub fn library_shown(&self) -> bool {
        self.modals.iter().any(|open| {
            matches!(
                (&open.modal, &open.place),
                (Modal::Library(_), Place::Dialog(_))
            )
        })
    }

    /// Settings, while it is open.
    pub fn settings_modal(&self) -> Option<&Entity<SettingsModal>> {
        self.modals.iter().find_map(|open| match &open.modal {
            Modal::Settings(view) => Some(view),
            _ => None,
        })
    }

    /// The new-chat wizard, while it is open.
    pub fn new_chat_wizard(&self) -> Option<&Entity<NewChatWizard>> {
        self.modals.iter().find_map(|open| match &open.modal {
            Modal::NewChat(view) => Some(view),
            _ => None,
        })
    }

    /// The Edit group… dialog, while it is open.
    pub fn edit_group_dialog(&self) -> Option<&Entity<EditGroupDialog>> {
        self.modals.iter().find_map(|open| match &open.modal {
            Modal::EditGroup(view) => Some(view),
            _ => None,
        })
    }

    /// Takes `modal` into the slot, to be shown by [`Self::show_modal`]. It gives the focus to
    /// `returns_focus` once it closes, and `events` ends with it.
    pub(super) fn hold_modal(
        &mut self,
        modal: Modal,
        returns_focus: FocusHandle,
        events: Subscription,
    ) {
        self.modals.push(OpenModal {
            modal,
            place: Place::Awaited { returns_focus },
            _events: events,
        });
    }

    /// Shows the modal whose view is `id` in a dialog, and returns whether it was still waiting
    /// for one.
    pub(super) fn show_modal(
        &mut self,
        id: EntityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(open) = self.modals.iter_mut().find(|open| open.modal.id() == id) else {
            return false;
        };
        let Place::Awaited { returns_focus } = &open.place else {
            return false;
        };
        // The dialog hands the focus back to whatever holds it as it opens.
        window.focus(returns_focus, cx);
        let modal = open.modal.clone();
        let this = cx.weak_entity();
        let dialog = window.open_dialog(cx, move |dialog, window, cx| {
            let leaving = modal.clone();
            let closed = this.clone();
            modal
                .frame(dialog, window, cx)
                .on_cancel(move |_, window, cx| leaving.dismissed(window, cx))
                .on_close(move |_, window, cx| {
                    closed
                        .update(cx, |view, cx| view.close_modal(id, window, cx))
                        .ok();
                })
        });
        open.place = Place::Dialog(dialog);
        true
    }

    /// Closes the modal whose view is `id`, and not a dialog opened over it since, which the
    /// answer of background work may find there. Returns whether it was still open.
    pub(super) fn close_modal(
        &mut self,
        id: EntityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(position) = self.modals.iter().position(|open| open.modal.id() == id) else {
            return false;
        };
        let open = self.modals.remove(position);
        if let Place::Dialog(dialog) = open.place {
            window.close_dialog_by_id(dialog, cx);
        }
        self.modal_closed(&open.modal, window, cx);
        true
    }

    /// Closes every modal, and with it every question and report over it. A question about a
    /// rebuilt backup index is answered with Cancel, so that the operation it holds ends.
    pub(super) fn close_every_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Closing none would still forget that a field outside the dialogs has the focus.
        if window.has_active_dialog(cx) {
            window.close_all_dialogs(cx);
        }
        for open in mem::take(&mut self.modals) {
            self.modal_closed(&open.modal, window, cx);
        }
        self.work.forget_read(&Read::NewChat);
        self.work.forget_read(&Read::EditGroup);
        self.keep_old_index(window, cx);
        self.pending_discard = None;
    }

    /// Whether what is on screen must not be dismissed: the cover over a database that is lent, or
    /// a passkey change asked for.
    pub(super) fn holds_screen(&self, cx: &App) -> bool {
        self.input_blocked()
            || self
                .settings_modal()
                .is_some_and(|settings| settings.read(cx).is_changing_passkey(cx))
    }

    /// Whether the unsaved-changes guard asks first about what `leave` would drop, a changed
    /// Library draft or a change in Edit group…, and goes on to `leave` itself, which is what
    /// `next` does.
    pub(super) fn asks_before(
        &self,
        leave: Leave,
        next: Next,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let draft = self
            .library()
            .filter(|library| !self.holds_screen(cx) && library.read(cx).has_unsaved_draft(cx));
        match draft {
            Some(library) => {
                library.update(cx, |library, cx| library.request_leave(leave, window, cx));
                true
            }
            None => self.group_asks_before(next, window, cx),
        }
    }

    /// Closes what is open for `newcomer` to take its place, except the wizard that the Library
    /// opens over, and returns what gets the focus back when that one closes. `None`, with nothing
    /// closed, while [`Self::holds_screen`].
    pub(super) fn make_way(
        &mut self,
        newcomer: Newcomer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<FocusHandle> {
        if self.holds_screen(cx) {
            return None;
        }
        let follows_dialog = window.has_active_dialog(cx);
        let over_wizard = newcomer == Newcomer::Library && self.new_chat_wizard().is_some();
        if !over_wizard {
            self.close_every_dialog(window, cx);
        }
        Some(if follows_dialog {
            self.focus_or_composer(window, cx)
        } else {
            self.focus_after_modal(window, cx)
        })
    }

    /// Ends what `modal`, which is no longer on screen, had under way, and shows what it may have
    /// changed.
    fn modal_closed(&mut self, modal: &Modal, window: &mut Window, cx: &mut Context<Self>) {
        match modal {
            Modal::Library(library) => {
                self.work.forget_read(&Read::OpensNext);
                library.update(cx, |library, cx| library.put_away(cx));
                self.publish_prompt_chip(cx);
                self.chat.update(cx, |chat, cx| chat.relist_macros(cx));
                self.end_theme_preview(window, cx);
                // The wizard it covered starts its step anew, as what had the focus there may be
                // gone.
                if let Some(wizard) = self.new_chat_wizard() {
                    window.focus(&wizard.read(cx).step_focus(cx), cx);
                }
            }
            Modal::Settings(settings) => self.save_typed_settings(settings, window, cx),
            Modal::NewChat(_) | Modal::EditGroup(_) => {}
        }
        cx.notify();
    }
}
