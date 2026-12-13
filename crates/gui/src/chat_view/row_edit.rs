//! Editing a reply or a Summary in its row. The editor stays open until what it holds is stored
//! and shown: the owner stores it as the [`RowEdit`] it is handed, which needs no connection, and
//! the row goes on being edited when that fails. User messages are edited in the composer
//! (ADR-0032).

use adamantine_app::{branches, condensing};
use adamantine_core::session::{NodeId, Role};
use adamantine_storage::db::Database;
use gpui::{App, AppContext as _, Context, Entity, Focusable as _, Subscription, Window};
use gpui_component::input::{InputEvent, Position, TextareaState};

use super::{ChatView, ChatViewEvent};

/// Why an edit is not saved yet: a reply or condensing that stores messages runs, and the edit
/// would end it.
pub const EDIT_SAVE_WAITS: &str =
    "The edit can be saved once the reply or condensing under way has ended.";

/// A message open in its row's editor.
pub(super) struct Editing {
    pub(super) node_id: NodeId,
    role: Role,
    original: String,
    pub(super) state: Entity<TextareaState>,
    progress: Progress,
    _subscription: Subscription,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Progress {
    Typing,
    Saving,
    /// The text is stored, and the row shows it once the owner has read the session again.
    Stored,
}

impl Editing {
    /// Whether the text is on its way to the database or to the screen. The editor takes no
    /// input then.
    pub(super) fn is_saving(&self) -> bool {
        self.progress != Progress::Typing
    }

    /// The text it holds, when that is neither stored nor what the edit started from.
    pub(super) fn unsaved_text(&self, cx: &App) -> Option<String> {
        let text = self.state.read(cx).value().to_string();
        (self.progress != Progress::Stored && text != self.original).then_some(text)
    }
}

/// A new text for a stored reply or Summary, as its row's editor held it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowEdit {
    pub(crate) session_id: String,
    node_id: NodeId,
    role: Role,
    /// The stored text the edit started from.
    original: String,
    text: String,
}

impl RowEdit {
    /// Replaces a Summary's text in place, and stores that of a reply as another version of it.
    pub(crate) fn store(&self, db: &mut Database) -> anyhow::Result<()> {
        let (session_id, text) = (&self.session_id, &self.text);
        if self.role == Role::Summary {
            condensing::edit_summary(db, session_id, self.node_id, &self.original, text)?;
        } else {
            branches::edit_reply(db, session_id, self.node_id, text)?;
        }
        Ok(())
    }
}

impl ChatView {
    /// Opens the editor of the reply or Summary in row `index` on its stored text, with the
    /// caret after it.
    pub(super) fn open_row_editor(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(message) = self.messages().get(index) else {
            return;
        };
        let Some(node_id) = message.node_id else {
            return;
        };
        let (role, original) = (message.role, message.stored_text.clone());
        let state = cx.new(|cx| {
            // The row grows with its text and the transcript scrolls, so there is no row cap.
            TextareaState::new(window, cx)
                .auto_grow(1, usize::MAX)
                .submit_on_enter(true)
        });
        let last_line = u32::try_from(original.matches('\n').count()).unwrap_or(u32::MAX);
        state.update(cx, |state, cx| {
            state.set_value(original.clone(), window, cx);
            // The column is clamped to the line's end, which puts the caret after the text.
            state.set_cursor_position(Position::new(last_line, u32::MAX), window, cx);
        });
        let subscription =
            cx.subscribe_in(&state, window, |view, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { shift: false, .. }) {
                    view.commit_edit(window, cx);
                }
            });
        window.focus(&state.read(cx).focus_handle(cx), cx);
        self.editing = Some(Editing {
            node_id,
            role,
            original,
            state,
            progress: Progress::Typing,
            _subscription: subscription,
        });
        cx.notify();
    }

    /// Closes the editor without storing what it holds, unless that is being stored.
    pub(super) fn cancel_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .editing
            .take_if(|editing| !editing.is_saving())
            .is_some()
        {
            window.focus(&self.composer_focus(cx), cx);
            cx.notify();
        }
    }

    /// Why an edit cannot be saved now, or `None` when it can.
    pub(super) fn edit_waits(&self) -> Option<&'static str> {
        self.saving_reason()
            .or_else(|| (!self.can_condense()).then_some(EDIT_SAVE_WAITS))
    }

    /// Asks the owner to store the edited text. Text that is blank stays in the editor, and text
    /// that did not change closes it without storing anything. While the edit would end what runs,
    /// the editor keeps it and a note says why.
    pub(super) fn commit_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(editing), Some(shown)) = (&self.editing, &self.shown) else {
            return;
        };
        let text = editing.state.read(cx).value().to_string();
        if editing.is_saving() || text.trim().is_empty() {
            return;
        }
        if text == editing.original {
            self.cancel_edit(window, cx);
            return;
        }
        let edit = RowEdit {
            session_id: shown.id.clone(),
            node_id: editing.node_id,
            role: editing.role,
            original: editing.original.clone(),
            text,
        };
        if let Some(reason) = self.edit_waits() {
            self.show_note(reason, cx);
            return;
        }
        if let Some(editing) = self.editing.as_mut() {
            editing.progress = Progress::Saving;
        }
        self.note = None;
        // The reason a reply is unsaved stays with that reply.
        if self.unsaved_reply.is_none() {
            self.failure = None;
        }
        cx.emit(ChatViewEvent::SaveEdit(edit));
        cx.notify();
    }

    /// Keeps the editor that asked for `edit` open until the session is shown with it.
    pub(crate) fn edit_stored(&mut self, edit: &RowEdit) {
        if let Some(editing) = self.editor_saving(edit) {
            editing.progress = Progress::Stored;
            // The user's own text stands in place of the one whose regeneration failed.
            self.summary_failures.remove(&edit.node_id);
        }
    }

    /// Gives `edit` back to the editor that asked for it and says why it was not stored.
    pub(crate) fn edit_refused(&mut self, edit: &RowEdit, reason: &str, cx: &mut Context<Self>) {
        if let Some(editing) = self.editor_saving(edit) {
            editing.progress = Progress::Typing;
            self.show_error(format!("The edit could not be saved: {reason}"), cx);
        }
    }

    fn editor_saving(&mut self, edit: &RowEdit) -> Option<&mut Editing> {
        let shown = self.shown.as_ref()?;
        self.editing.as_mut().filter(|editing| {
            shown.id == edit.session_id
                && editing.node_id == edit.node_id
                && editing.progress == Progress::Saving
        })
    }

    /// Closes the editor whose text is stored, now that the owner has read the session again. The
    /// composer takes the focus the editor had.
    pub(super) fn close_stored_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let stored = self
            .editing
            .take_if(|editing| editing.progress == Progress::Stored);
        if stored.is_some_and(|editing| editing.state.read(cx).focus_handle(cx).is_focused(window))
        {
            window.focus(&self.composer_focus(cx), cx);
        }
    }
}
