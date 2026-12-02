//! The attachment viewer: a read-only dialog that shows exactly what the model received for one
//! attachment. It serves the pending thumbnails of the composer and the chips of stored messages
//! alike. The text sits in the toolkit's read-only code view, which is monospace, selectable and
//! never rendered as markdown, and which lays out only the rows in view, so a 4 MiB attachment
//! scrolls without being laid out whole.
//!
//! The file summary state of a file (ticket 09) goes between the details line and the text, in
//! [`AttachmentViewer::render`].

use std::ops::Range;
use std::sync::Arc;

use adamantine_app::chat::ChatConnection;
use adamantine_core::text::{error_chain, format_size};
use gpui::{
    AppContext as _, ClipboardItem, Context, Entity, FocusHandle, Focusable as _,
    InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Render, SharedString,
    Styled as _, Task, Window, div, px,
};
use gpui_component::button::Button;
use gpui_component::input::{Editor, EditorState};
use gpui_component::{ActiveTheme as _, StyledExt as _, WindowExt as _, h_flex, v_flex};

use super::ChatView;
use super::attach::NOT_CONNECTED;
use super::composer::thousands_separated;
use super::file_rows::AttachedFile;
use crate::theme::type_scale::SECONDARY_SIZE;
use crate::tokio_bridge;

/// Names the viewer's content.
pub const ATTACHMENT_VIEWER_SELECTOR: &str = "attachment-viewer";
/// Names the file name at the top of the viewer.
pub const ATTACHMENT_VIEWER_NAME_SELECTOR: &str = "attachment-viewer-name";
/// Names the extracted text view.
pub const ATTACHMENT_VIEWER_TEXT_SELECTOR: &str = "attachment-viewer-text";
/// Names the button that copies the extracted text.
pub const ATTACHMENT_VIEWER_COPY_SELECTOR: &str = "attachment-viewer-copy";

const DIALOG_TITLE: &str = "Attachment";
const DIALOG_WIDTH: Pixels = px(720.);
const TEXT_HEIGHT: Pixels = px(420.);
const SEPARATOR: &str = "\u{b7}";

/// What the viewer says of the token count while it has none.
#[derive(Clone, Debug, PartialEq, Eq)]
enum TokenCount {
    Counting,
    Counted(usize),
    /// Why the server's tokenizer did not count the text.
    Unavailable(String),
}

/// What the open viewer shows, for tests that read it.
#[derive(Clone, Debug)]
pub struct ViewedAttachment {
    pub name: String,
    /// The extracted size and token count line.
    pub details: String,
    /// The extracted text, in full.
    pub text: String,
    /// The rows of the text view laid out last, `None` before its first layout.
    pub shown_rows: Option<Range<usize>>,
}

pub(super) struct AttachmentViewer {
    file: AttachedFile,
    tokens: TokenCount,
    text_view: Entity<EditorState>,
    /// The count of a stored chip's tokens. Dropping the task forgets the count.
    counting: Option<Task<()>>,
}

impl AttachmentViewer {
    fn new(file: AttachedFile, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let tokens = file
            .tokens
            .map_or(TokenCount::Counting, TokenCount::Counted);
        let text = SharedString::from(file.text.to_string());
        let text_view = cx.new(|cx| {
            let mut state = EditorState::new(window, cx).line_number(false);
            state.set_value(text, window, cx);
            state
        });
        Self {
            file,
            tokens,
            text_view,
            counting: None,
        }
    }

    fn details(&self) -> String {
        let size = format_size(self.file.size as u64);
        match &self.tokens {
            TokenCount::Counting => format!("{size} {SEPARATOR} Counting tokens\u{2026}"),
            TokenCount::Counted(tokens) => {
                format!("{size} {SEPARATOR} {} tokens", thousands_separated(*tokens))
            }
            TokenCount::Unavailable(reason) => {
                format!("{size} {SEPARATOR} Tokens not counted: {reason}")
            }
        }
    }

    pub(super) fn shown(&self, cx: &gpui::App) -> ViewedAttachment {
        ViewedAttachment {
            name: self.file.name.clone(),
            details: self.details(),
            text: self.file.text.to_string(),
            shown_rows: self.text_view.read(cx).visible_row_range(),
        }
    }

    fn counted(&mut self, outcome: Result<usize, String>, cx: &mut Context<Self>) {
        self.tokens = match outcome {
            Ok(tokens) => TokenCount::Counted(tokens),
            Err(reason) => TokenCount::Unavailable(reason),
        };
        cx.notify();
    }

    fn copy(&self, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(self.file.text.to_string()));
    }
}

impl Render for AttachmentViewer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let label = format!("Extracted text of {}", self.file.name);
        v_flex()
            .debug_selector(|| ATTACHMENT_VIEWER_SELECTOR.to_owned())
            .gap_3()
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .debug_selector(|| ATTACHMENT_VIEWER_NAME_SELECTOR.to_owned())
                            .font_semibold()
                            .truncate()
                            .child(self.file.name.clone()),
                    )
                    .child(
                        div()
                            .text_size(SECONDARY_SIZE)
                            .text_color(cx.theme().muted_foreground)
                            .child(self.details()),
                    ),
            )
            .child(
                div()
                    .debug_selector(|| ATTACHMENT_VIEWER_TEXT_SELECTOR.to_owned())
                    .h(TEXT_HEIGHT)
                    .child(
                        Editor::new(&self.text_view)
                            .readonly(true)
                            .aria_label(label)
                            .h_full(),
                    ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(
                        div()
                            .debug_selector(|| ATTACHMENT_VIEWER_COPY_SELECTOR.to_owned())
                            .child(
                                Button::new("attachment-viewer-copy")
                                    .label("Copy")
                                    .on_click(cx.listener(|viewer, _, _, cx| viewer.copy(cx))),
                            ),
                    )
                    .child(
                        Button::new("attachment-viewer-close")
                            .label("Close")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    ),
            )
    }
}

/// Counts `text` with the tokenizer `connection` reads now. Blocks on the settings and the
/// count, so it runs off the UI thread, inside the GUI's tokio runtime.
fn count_tokens(connection: &ChatConnection, text: &str) -> Result<usize, String> {
    let context = connection
        .read_context()
        .map_err(|error| error_chain(&error))?;
    tokio::runtime::Handle::current()
        .block_on(context.token_counter.count_by_server(text))
        .map_err(|error| error_chain(&error))
}

impl ChatView {
    /// What the open viewer shows, or `None` while none is open.
    pub fn viewed_attachment(&self, cx: &gpui::App) -> Option<ViewedAttachment> {
        let viewer = self.viewer.as_ref()?.upgrade()?;
        Some(viewer.read(cx).shown(cx))
    }

    /// Opens the viewer on `file`. Closing it gives the focus to `return_focus`. A file whose
    /// tokens were not counted yet is counted with the connection's tokenizer, not read from
    /// disk again.
    pub(super) fn open_attachment_viewer(
        &mut self,
        file: AttachedFile,
        return_focus: &FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let count_needed = file.tokens.is_none();
        let text = file.text.clone();
        let viewer = cx.new(|cx| AttachmentViewer::new(file, window, cx));
        if count_needed {
            let counting = self.count_viewed_tokens(&viewer, text, cx);
            viewer.update(cx, |viewer, _| viewer.counting = Some(counting));
        }
        self.viewer = Some(viewer.downgrade());
        window.focus(return_focus, cx);
        let text_focus = viewer.read(cx).text_view.focus_handle(cx);
        let shown = viewer.clone();
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title(DIALOG_TITLE)
                .w(DIALOG_WIDTH)
                .child(shown.clone())
        });
        window.focus(&text_focus, cx);
    }

    fn count_viewed_tokens(
        &self,
        viewer: &Entity<AttachmentViewer>,
        text: Arc<str>,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        let viewer = viewer.downgrade();
        let Some(connection) = self.connection.clone() else {
            return cx.spawn(async move |_, cx| {
                viewer
                    .update(cx, |viewer, cx| {
                        viewer.counted(Err(NOT_CONNECTED.to_owned()), cx);
                    })
                    .ok();
            });
        };
        let counted = tokio_bridge::spawn_blocking(cx, move || count_tokens(&connection, &text));
        cx.spawn(async move |_, cx| {
            let outcome = counted
                .await
                .unwrap_or_else(|error| Err(error_chain(&error)));
            if let Err(reason) = &outcome {
                tracing::warn!(reason = %reason, "chat_view.viewer_token_count");
            }
            viewer
                .update(cx, |viewer, cx| viewer.counted(outcome, cx))
                .ok();
        })
    }
}
