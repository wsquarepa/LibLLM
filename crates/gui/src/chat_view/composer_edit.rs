//! Editing a user message in the composer (ADR-0032). The composer takes the message's stored
//! text and its files, each a thumbnail holding the text its file snapshot stores, so every way of
//! attaching and removing files works on the edit as on a new message. The draft and the files
//! the composer held are set aside meanwhile, and come back when the edit is sent or cancelled.
//! Replies and Summaries are still edited in their rows.

use adamantine_app::attachments::Attachment;
use adamantine_app::chat::ChatConnection;
use adamantine_core::session::NodeId;
use gpui::{
    AnyElement, App, Context, InteractiveElement as _, IntoElement as _, ParentElement as _,
    Pixels, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Position;
use gpui_component::{ActiveTheme as _, Sizable as _, h_flex};

use super::pending_attachments::{EntryId, PendingAttachments};
use super::{COMPOSER_EDIT_CANCEL_SELECTOR, COMPOSER_EDIT_SELECTOR, ChatView};
use crate::theme::type_scale::SECONDARY_SIZE;

const EDITING_LABEL: &str = "Editing message";
const CANCEL_LABEL: &str = "Cancel";
/// What the chat says when a command is submitted during an edit, which stores a message and runs
/// nothing.
pub(super) const COMMANDS_WHILE_EDITING: &str = "Commands are unavailable while editing a message.";
const LINE_PADDING_X: Pixels = px(6.);
const LINE_PADDING_BOTTOM: Pixels = px(8.);
const LINE_GAP: Pixels = px(6.);

/// A user message open in the composer, and the draft it set aside.
pub(super) struct ComposerEdit {
    node_id: NodeId,
    /// The stored text the edit started from, and the thumbnails of the message's files.
    original: String,
    original_files: Vec<EntryId>,
    set_aside_text: String,
    set_aside_files: PendingAttachments,
}

impl ComposerEdit {
    /// The files of the draft set aside, which go on being read meanwhile.
    pub(super) fn set_aside_files_mut(&mut self) -> &mut PendingAttachments {
        &mut self.set_aside_files
    }

    /// Takes back a send that was refused while this edit is open: its text becomes the draft
    /// set aside unless that has text of its own, and its files go back ahead of the draft's.
    pub(super) fn take_back_send(
        &mut self,
        text: &str,
        attachments: Vec<Attachment>,
        focus: impl FnMut() -> gpui::FocusHandle,
        per_message_bytes: usize,
    ) {
        if self.set_aside_text.is_empty() {
            text.clone_into(&mut self.set_aside_text);
        }
        self.set_aside_files
            .restore(attachments, focus, per_message_bytes);
    }
}

/// An edit sent from the composer and refused while another was open there, which opens again
/// once that one ends.
pub(super) struct HeldComposerEdit {
    pub(super) node_id: NodeId,
    pub(super) text: String,
    pub(super) attachments: Vec<Attachment>,
}

impl ChatView {
    /// Whether the composer holds a user message being edited.
    pub fn is_editing_in_composer(&self) -> bool {
        self.composer_edit.is_some()
    }

    /// The text of the edit open in the composer, when its text or its files are not those stored.
    pub(super) fn unsaved_composer_edit(&self, cx: &App) -> Option<String> {
        let edit = self.composer_edit.as_ref()?;
        let text = self.composer_text(cx);
        let changed = text != edit.original || self.attachments.ids() != edit.original_files;
        changed.then_some(text)
    }

    /// The message the composer is editing, if any.
    pub(super) fn composer_edit_node(&self) -> Option<NodeId> {
        self.composer_edit.as_ref().map(|edit| edit.node_id)
    }

    /// Opens user message row `index` in the composer with its stored text and its files, whose
    /// stored text is counted again with `connection`'s tokenizer but no file read.
    pub(super) fn open_composer_edit(
        &mut self,
        index: usize,
        connection: &ChatConnection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(message) = self.messages().get(index) else {
            return;
        };
        let Some(node_id) = message.node_id else {
            return;
        };
        let (text, files) = (message.stored_text.clone(), message.attachments.clone());
        self.begin_composer_edit(node_id, text, window, cx);
        self.keep_stored_files(files, connection, cx);
        if let Some(edit) = self.composer_edit.as_mut() {
            edit.original_files = self.attachments.ids();
        }
    }

    /// Opens again an edit that was refused, with the text and the files it was sent with.
    pub(super) fn reopen_composer_edit(
        &mut self,
        held: HeldComposerEdit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.begin_composer_edit(held.node_id, held.text, window, cx);
        self.attachments.restore(
            held.attachments,
            || cx.focus_handle().tab_stop(true),
            self.files.per_message_bytes,
        );
    }

    /// Sets the draft aside and puts `text` in the composer, with the caret after it, as the
    /// edit of `node_id`. An edit already open gives its draft back first, so the draft set aside
    /// is always the user's own.
    fn begin_composer_edit(
        &mut self,
        node_id: NodeId,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.end_composer_edit(window, cx);
        self.end_paste_offer(window, cx);
        let set_aside_text = self.composer.read(cx).value().to_string();
        let set_aside_files = self.attachments.set_aside();
        self.composer_edit = Some(ComposerEdit {
            node_id,
            original: text.clone(),
            original_files: Vec::new(),
            set_aside_text,
            set_aside_files,
        });
        let last_line = u32::try_from(text.matches('\n').count()).unwrap_or(u32::MAX);
        self.composer.update(cx, |composer, cx| {
            composer.set_value(text, window, cx);
            // The column is clamped to the line's end, which puts the caret after the text.
            composer.set_cursor_position(Position::new(last_line, u32::MAX), window, cx);
        });
        self.forget_command_listing();
        self.note = None;
        window.focus(&self.composer_focus(cx), cx);
        self.recount_prompt(cx);
        cx.notify();
    }

    /// Ends the edit open in the composer, if any, and brings back the draft it set aside. An
    /// edit refused meanwhile then opens in its place.
    pub(super) fn cancel_composer_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.end_composer_edit(window, cx) {
            self.reopen_held_composer_edit(window, cx);
        }
    }

    /// Ends the edit open in the composer, if any, and brings back the draft it set aside,
    /// dropping an edit refused meanwhile, as leaving the chat does.
    pub fn abandon_composer_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.held_composer_edit = None;
        self.end_composer_edit(window, cx);
    }

    /// Opens the edit held while another was open in the composer, now that that one ended,
    /// unless its message is no longer shown.
    pub(super) fn reopen_held_composer_edit(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let held = self.held_composer_edit.take().filter(|held| {
            self.messages()
                .iter()
                .any(|message| message.node_id == Some(held.node_id))
        });
        if let Some(held) = held {
            self.reopen_composer_edit(held, window, cx);
        }
    }

    /// Puts the draft the open edit set aside back in the composer, dropping what the edit
    /// held. Returns whether an edit was open.
    pub(super) fn end_composer_edit(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(edit) = self.composer_edit.take() else {
            return false;
        };
        self.end_paste_offer(window, cx);
        // Setting the value is no change the draft reports.
        self.composer.update(cx, |composer, cx| {
            composer.set_value(edit.set_aside_text, window, cx);
        });
        self.attachments.put_back(edit.set_aside_files);
        self.forget_command_listing();
        self.note = None;
        self.recount_prompt(cx);
        cx.notify();
        true
    }

    /// The line over the composer card while it holds an edit: what it is, and Cancel.
    pub(super) fn composer_edit_line(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.composer_edit.as_ref()?;
        let theme = cx.theme();
        let cancel = Button::new(COMPOSER_EDIT_CANCEL_SELECTOR)
            .ghost()
            .xsmall()
            // Escape in the composer already cancels from the keyboard, and a Cancel here would
            // come before the field in the Tab order.
            .tab_stop(false)
            .label(CANCEL_LABEL)
            .on_click(cx.listener(|view, _, window, cx| {
                view.cancel_composer_edit(window, cx);
                window.focus(&view.composer_focus(cx), cx);
            }));
        Some(
            h_flex()
                .id(COMPOSER_EDIT_SELECTOR)
                .debug_selector(|| COMPOSER_EDIT_SELECTOR.to_owned())
                .role(gpui::Role::Status)
                .aria_label(EDITING_LABEL)
                .px(LINE_PADDING_X)
                .pb(LINE_PADDING_BOTTOM)
                .gap(LINE_GAP)
                .items_center()
                .text_size(SECONDARY_SIZE)
                .text_color(theme.muted_foreground)
                .child(div().min_w_0().truncate().child(EDITING_LABEL))
                .child(
                    div()
                        .flex_shrink_0()
                        .debug_selector(|| COMPOSER_EDIT_CANCEL_SELECTOR.to_owned())
                        .child(cancel),
                )
                .into_any_element(),
        )
    }
}
