//! Editing a user message in the composer (ADR-0032). The composer takes the message's stored
//! text and its files, each a thumbnail holding the text its file snapshot stores, so every way of
//! attaching and removing files works on the edit as on a new message. The draft and the files
//! the composer held are set aside meanwhile, and come back when the edit is sent or cancelled.
//! Replies and Summaries are still edited in their rows.

use adamantine_app::chat::ChatConnection;
use adamantine_core::session::NodeId;
use gpui::{
    App, Context, Div, FocusHandle, InteractiveElement as _, ParentElement as _, Pixels,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{ActiveTheme as _, Sizable as _, h_flex};

use super::composer::STATUS_HEIGHT;
use super::pending_attachments::PendingAttachments;
use super::unsent::Unsent;
use super::{COMPOSER_EDIT_CANCEL_SELECTOR, COMPOSER_EDIT_SELECTOR, ChatView};
use crate::theme::type_scale::SECONDARY_SIZE;

const EDITING_LABEL: &str = "Editing message";
const CANCEL_LABEL: &str = "Cancel";
const LINE_PADDING_X: Pixels = px(6.);
const LINE_PADDING_BOTTOM: Pixels = px(4.);
const LINE_GAP: Pixels = px(6.);

/// A user message open in the composer, and the draft it set aside.
pub(super) struct ComposerEdit {
    node_id: NodeId,
    /// The message's stored text, and the thumbnails its stored files were given.
    original: String,
    original_files: Vec<FocusHandle>,
    pub(super) set_aside: Unsent,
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
        let changed = text != edit.original || self.attachments.thumbnails() != edit.original_files;
        changed.then_some(text)
    }

    /// The message the composer is editing, if any.
    pub(super) fn composer_edit_node(&self) -> Option<NodeId> {
        self.composer_edit.as_ref().map(|edit| edit.node_id)
    }

    /// The message being edited, in its row or in the composer.
    pub(super) fn edited_node(&self) -> Option<NodeId> {
        let in_row = self.open.editing.as_ref().map(|editing| editing.node_id);
        in_row.or_else(|| self.composer_edit_node())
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
            edit.original_files = self.attachments.thumbnails();
        }
    }

    /// Sets the draft aside and puts `text` in the composer, with the caret after it, as the
    /// edit of `node_id`. An edit already open gives its draft back first, so the draft set aside
    /// is always the user's own.
    pub(super) fn begin_composer_edit(
        &mut self,
        node_id: NodeId,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.end_composer_edit(window, cx);
        self.end_paste_offer(window, cx);
        let original = self
            .row_of(node_id)
            .map_or_else(String::new, |row| self.messages()[row].stored_text.clone());
        let set_aside = self.compose(text, PendingAttachments::default(), window, cx);
        self.composer_edit = Some(ComposerEdit {
            node_id,
            original,
            original_files: Vec::new(),
            set_aside,
        });
        window.focus(&self.composer_focus(cx), cx);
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
        let Unsent { content, files } = edit.set_aside;
        self.compose(content, files, window, cx);
        true
    }

    /// The line over the composer card while it holds an edit: what it is, and Cancel.
    pub(super) fn composer_edit_line(&self, cx: &mut Context<Self>) -> Option<Div> {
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
                view.end_composer_edit(window, cx);
                window.focus(&view.composer_focus(cx), cx);
            }));
        Some(
            div().child(
                h_flex()
                    .id(COMPOSER_EDIT_SELECTOR)
                    .debug_selector(|| COMPOSER_EDIT_SELECTOR.to_owned())
                    .role(gpui::Role::Status)
                    .aria_label(EDITING_LABEL)
                    .h(STATUS_HEIGHT)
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
                    ),
            ),
        )
    }
}
