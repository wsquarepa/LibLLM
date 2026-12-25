//! Editing a reply or a Summary in its row. The editor stays open until what it holds is stored
//! and shown: the owner stores it as the [`RowEdit`] it is handed, which needs no connection, and
//! the row goes on being edited when that fails. User messages are edited in the composer
//! (ADR-0032).

use adamantine_app::{branches, condensing};
use adamantine_core::session::{NodeId, Role};
use adamantine_storage::db::Database;
use gpui::{
    App, AppContext as _, Context, Entity, Focusable as _, SharedString, Subscription, Window,
};
use gpui_component::input::{InputEvent, Position, TextareaState};

use super::{ChatView, ChatViewEvent, Progress, Save};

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
    /// Where the caret was in the last frame, or `None` once the text has changed since.
    pub(super) caret: Option<usize>,
    progress: Progress,
    _subscription: Subscription,
}

impl Editing {
    /// Whether the text is on its way to the database or to the screen. The editor takes no
    /// input then.
    pub(super) fn is_saving(&self) -> bool {
        self.progress != Progress::NotSaving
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
    session_id: String,
    node_id: NodeId,
    role: Role,
    /// The stored text the edit started from.
    original: String,
    text: String,
}

impl RowEdit {
    /// Replaces a Summary's text in place, and stores that of a reply as another version of it.
    pub(super) fn store(&self, db: &mut Database) -> anyhow::Result<()> {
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
    /// caret after it. A row out of view is brought into it, since the editor has to be drawn to
    /// take what is typed.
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
        let subscription = cx.subscribe_in(
            &state,
            window,
            |view, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { shift: false, .. } => view.commit_edit(window, cx),
                InputEvent::Change => {
                    if let Some(editing) = view.open.editing.as_mut() {
                        editing.caret = None;
                    }
                }
                _ => {}
            },
        );
        let caret = Some(state.read(cx).cursor());
        window.focus(&state.read(cx).focus_handle(cx), cx);
        self.open.editing = Some(Editing {
            node_id,
            role,
            original,
            state,
            caret,
            progress: Progress::NotSaving,
            _subscription: subscription,
        });
        if !self.row_in_view(index) {
            self.show_and_hold_row(index);
        }
        cx.notify();
    }

    /// Closes the editor without storing what it holds, unless that is being stored.
    pub(super) fn cancel_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let closed = self.open.editing.take_if(|editing| !editing.is_saving());
        if let Some(editing) = closed {
            self.hold_edited(editing.node_id);
            window.focus(&self.composer_focus(cx), cx);
            cx.notify();
        }
    }

    /// Holds the row of `node_id`, whose text takes the place of its editor.
    fn hold_edited(&mut self, node_id: NodeId) {
        if let Some(row) = self.row_of(node_id) {
            self.hold_row(row);
        }
    }

    /// Why an edit cannot be saved now, or `None` when it can.
    pub(super) fn edit_waits(&self) -> Option<SharedString> {
        self.saving()
            .map(|blocked| blocked.reason())
            .or_else(|| (!self.can_condense()).then_some(EDIT_SAVE_WAITS.into()))
    }

    /// Asks the owner to store the edited text. Text that is blank stays in the editor, and text
    /// that did not change closes it without storing anything. While the edit would end what runs,
    /// the editor keeps it and a note says why.
    pub(super) fn commit_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(editing), Some(shown)) = (&self.open.editing, &self.open.session) else {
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
        self.hold_edited(edit.node_id);
        if let Some(editing) = self.open.editing.as_mut() {
            editing.progress = Progress::Saving;
        }
        self.open.note = None;
        // The reason a reply is unsaved stays with that reply.
        if !self.is_draft_unsaved() {
            self.open.failure = None;
        }
        cx.emit(ChatViewEvent::Save(Save::Edit(edit)));
        cx.notify();
    }

    /// Keeps the editor that asked for `edit` open: once it is stored until the session is shown
    /// with it, and otherwise to go on in, with the reason said.
    pub(super) fn edit_save_ended(
        &mut self,
        edit: &RowEdit,
        saved: Result<(), String>,
        cx: &mut Context<Self>,
    ) {
        let shown = self.open.session.as_ref().map(|shown| &shown.id);
        let Some(editing) = self.open.editing.as_mut().filter(|editing| {
            shown == Some(&edit.session_id)
                && editing.node_id == edit.node_id
                && editing.progress == Progress::Saving
        }) else {
            return;
        };
        match saved {
            Ok(()) => {
                editing.progress = Progress::Stored;
                // The user's own text stands in place of the one whose regeneration failed.
                self.look_mut(edit.node_id).summary_failure = None;
            }
            Err(reason) => {
                editing.progress = Progress::NotSaving;
                self.show_error(format!("The edit could not be saved: {reason}"), cx);
            }
        }
    }

    /// Closes the editor whose text is stored, now that the owner has read the session again. The
    /// composer takes the focus the editor had.
    pub(super) fn close_stored_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let stored = self
            .open
            .editing
            .take_if(|editing| editing.progress == Progress::Stored);
        if stored.is_some_and(|editing| editing.state.read(cx).focus_handle(cx).is_focused(window))
        {
            window.focus(&self.composer_focus(cx), cx);
        }
    }
}
