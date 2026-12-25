//! The attachment viewer: a read-only dialog that shows exactly what the model received for one
//! attachment. It serves the pending thumbnails of the composer and the chips of stored messages
//! alike. The text sits in the toolkit's read-only code view, which is monospace, selectable and
//! never rendered as markdown, and which lays out only the rows in view, so a 4 MiB attachment
//! scrolls without being laid out whole.
//!
//! Under the text is a room for the file's summary state (see [`super::viewer_summary`]), and the
//! action that asks for a summary stands in the footer beside Copy. Where a summary can come, the
//! room is there whether or not there is anything to say, so that nothing moves as the state
//! arrives. A viewer opened without a connection, or on a draft with no Session, has none.

use std::ops::Range;
use std::sync::Arc;

use adamantine_app::chat::{ChatConnection, ConnectionGuard};
use adamantine_core::files::FileSummary;
use adamantine_core::text::{error_chain, format_size};
use gpui::{
    App, AppContext as _, Context, Div, Entity, FocusHandle, Focusable as _,
    InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Task, Window, div, prelude::FluentBuilder as _,
    px,
};
use gpui_component::button::Button;
use gpui_component::input::{Editor, EditorState};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{ActiveTheme as _, h_flex, v_flex};

use super::ChatView;
use super::attach::{NOT_CONNECTED, read_context};
use super::file_rows::{AttachedFile, sized, token_count};
use super::viewer_summary::{self, Holding, Requested, SummaryState, SummaryTarget};
use crate::copy_feedback::CopyTextButton;
use crate::feedback_line::{Tone, feedback_line, kept_line};
use crate::open_dialogs::open_dialog;
use crate::theme::type_scale::SECONDARY_SIZE;
use crate::tokio_bridge;

/// Names the viewer's content.
pub const ATTACHMENT_VIEWER_SELECTOR: &str = "attachment-viewer";
/// Names the dialog's title, which is the file's name.
pub const ATTACHMENT_VIEWER_NAME_SELECTOR: &str = "attachment-viewer-name";
/// Names the extracted text view.
pub const ATTACHMENT_VIEWER_TEXT_SELECTOR: &str = "attachment-viewer-text";
/// Names the button that copies the extracted text.
pub const ATTACHMENT_VIEWER_COPY_SELECTOR: &str = "attachment-viewer-copy";
/// Names the file summary section.
pub const ATTACHMENT_VIEWER_SUMMARY_SELECTOR: &str = "attachment-viewer-summary";
/// Names the Summarize now or Regenerate button.
pub const ATTACHMENT_VIEWER_SUMMARIZE_SELECTOR: &str = "attachment-viewer-summarize";

/// Keeps the title clear of the dialog's close button, which lies over its right end.
const CLOSE_BUTTON_ROOM: Pixels = px(24.);
const DIALOG_WIDTH: Pixels = px(720.);
/// Less where the window is too low for it, down to [`TEXT_MIN_HEIGHT`].
const TEXT_HEIGHT: Pixels = px(420.);
const TEXT_MIN_HEIGHT: Pixels = px(80.);
const SUMMARY_LINE_HEIGHT: Pixels = px(18.);
/// Three lines, which scroll where the summary or its failure is longer.
const SUMMARY_HEIGHT: Pixels = px(54.);
const DETAILS_GAP: Pixels = px(12.);
const FOOTER_GAP: Pixels = px(8.);
const TOKENS_SELECTOR: &str = "attachment-viewer-tokens";
const TOKENS_TITLE: &str = "Token count";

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
    /// The text the text view holds, the extracted text in full.
    pub text: String,
    /// The rows of the text view laid out last, `None` before its first layout.
    pub shown_rows: Option<Range<usize>>,
    /// The file summary state as it reads, `None` while there is nothing to read.
    pub summary: Option<String>,
    /// The label of the summary action, `None` while there is none.
    pub summary_action: Option<&'static str>,
    /// Why the last Regenerate failed, while the summary it left in place is shown.
    pub summary_failure: Option<String>,
    /// Whether a Regenerate runs while the summary it replaces stays shown.
    pub regenerating: bool,
}

pub(super) struct AttachmentViewer {
    file: AttachedFile,
    tokens: TokenCount,
    text_view: Entity<EditorState>,
    /// The count of a stored chip's tokens. Dropping the task forgets the count.
    counting: Option<Task<()>>,
    connection: Option<ChatConnection>,
    /// The file as its Session holds it, `None` for a pending attachment of a draft with no
    /// Session.
    target: Option<SummaryTarget>,
    summary: SummaryState,
    /// Why the last summary asked for failed, shown only with a finished one it left in place.
    kept_failure: Option<String>,
    /// Whether a Regenerate runs, while the summary it replaces stays shown.
    regenerating: bool,
    /// Following the summary's state. Dropping the task stops it.
    following: Option<Task<()>>,
    /// The request for a summary that Summarize now or Regenerate made, while it runs.
    requesting: Option<Task<()>>,
}

impl AttachmentViewer {
    fn new(
        file: AttachedFile,
        connection: Option<ChatConnection>,
        target: Option<SummaryTarget>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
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
            connection,
            target,
            summary: SummaryState::Absent,
            kept_failure: None,
            regenerating: false,
            following: None,
            requesting: None,
        }
    }

    /// The reason of the last Regenerate's failure, shown with the summary it kept.
    fn kept_summary_failure(&self) -> Option<String> {
        let reason = self.kept_failure.as_deref()?;
        matches!(self.summary, SummaryState::Done(_)).then(|| viewer_summary::failure_text(reason))
    }

    /// The action offered for the summary: none for a file that is not stored in a Session.
    fn summary_action(&self) -> Option<&'static str> {
        self.target.as_ref().filter(|target| target.is_stored())?;
        if self.regenerating {
            return None;
        }
        self.summary.action()
    }

    /// What a summary of the file is read and asked for with, or `None` where none can come:
    /// without a connection, or for a file that no Session holds.
    fn summary_source(&self) -> Option<(ChatConnection, SummaryTarget)> {
        self.connection.clone().zip(self.target.clone())
    }

    /// Reads the summary's state, and follows it while a summary is being made.
    fn follow_summary(&mut self, cx: &mut Context<Self>) {
        let Some((connection, target)) = self.summary_source() else {
            return;
        };
        let (states, mut received) = tokio::sync::mpsc::unbounded_channel();
        let following = tokio_bridge::spawn(cx, viewer_summary::follow(connection, target, states));
        self.following = Some(cx.spawn(async move |viewer, cx| {
            while let Some(state) = received.recv().await {
                if viewer
                    .update(cx, |viewer, cx| viewer.summary_is(state, cx))
                    .is_err()
                {
                    return;
                }
            }
            if let Err(error) = following.await {
                tracing::warn!(error = %error_chain(&error), "chat_view.viewer_summary_follow");
            }
        }));
    }

    fn summary_is(&mut self, state: SummaryState, cx: &mut Context<Self>) {
        self.summary = state;
        cx.notify();
    }

    /// Asks for a summary of the file: Summarize now, or Regenerate over the one it has.
    fn summarize(&mut self, cx: &mut Context<Self>) {
        let Some((connection, target)) = self.summary_source() else {
            return;
        };
        if self.summary_action().is_none() {
            return;
        }
        self.regenerating = matches!(self.summary, SummaryState::Done(_));
        if !self.regenerating {
            self.summary = SummaryState::Summarizing;
        }
        self.kept_failure = None;
        self.following = None;
        let request = tokio_bridge::spawn(cx, viewer_summary::request(connection, target));
        self.requesting = Some(cx.spawn(async move |viewer, cx| {
            let outcome = request
                .await
                .unwrap_or_else(|error| Err(error_chain(&error)));
            viewer
                .update(cx, |viewer, cx| viewer.summary_requested(outcome, cx))
                .ok();
        }));
        cx.notify();
    }

    fn summary_requested(&mut self, outcome: Result<Requested, String>, cx: &mut Context<Self>) {
        self.regenerating = false;
        match outcome {
            Ok(Requested::Made(summary)) => {
                if let FileSummary::Failed(reason) = summary {
                    self.kept_failure = Some(reason);
                }
                self.follow_summary(cx);
            }
            Ok(Requested::CondensingOff) => self.summary_is(SummaryState::Absent, cx),
            Err(reason) => {
                tracing::warn!(reason = %reason, "chat_view.viewer_summary_request");
                if matches!(self.summary, SummaryState::Done(_)) {
                    self.kept_failure = Some(reason);
                    cx.notify();
                } else {
                    self.summary_is(SummaryState::Failed(reason), cx);
                }
            }
        }
    }

    /// The room for the summary, `None` where none can come.
    fn summary_room(&self, cx: &App) -> Option<Div> {
        if self.connection.is_none() || self.target.is_none() {
            return None;
        }
        let room = div().h(SUMMARY_HEIGHT).flex_shrink_0();
        Some(match self.summary.text() {
            Some(text) => room.child(self.summary_shown(text, cx)),
            None => room,
        })
    }

    /// `text`, the summary's state as it reads. A failure reads in the error colour, whether it
    /// is the file's state or why the last Regenerate kept the summary it had.
    fn summary_shown(&self, text: String, cx: &App) -> impl IntoElement + use<> {
        let danger = cx.theme().danger;
        let failed = matches!(
            self.summary,
            SummaryState::Failed(_) | SummaryState::Unreadable(_)
        );
        v_flex()
            .id("attachment-viewer-summary-text")
            .debug_selector(|| ATTACHMENT_VIEWER_SUMMARY_SELECTOR.to_owned())
            .size_full()
            .text_size(SECONDARY_SIZE)
            .line_height(SUMMARY_LINE_HEIGHT)
            .children(
                self.kept_summary_failure()
                    .map(|failure| div().text_color(danger).child(failure)),
            )
            .children(self.regenerating.then(|| {
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(viewer_summary::REGENERATING)
            }))
            .child(
                div()
                    .when(failed, |text| text.text_color(danger))
                    .child(text),
            )
            .overflow_y_scrollbar()
    }

    fn token_detail(&self) -> String {
        match &self.tokens {
            TokenCount::Counting => "Counting tokens\u{2026}".to_owned(),
            TokenCount::Counted(tokens) => token_count(*tokens),
            TokenCount::Unavailable(reason) => format!("Tokens not counted: {reason}"),
        }
    }

    fn details(&self) -> String {
        sized(self.file.size, &self.token_detail())
    }

    /// The size and, beside it, the token count, on one line that keeps its height whatever the
    /// count comes to.
    fn details_line(&self, cx: &App) -> impl IntoElement {
        let detail = self.token_detail();
        let detail = match self.tokens {
            TokenCount::Unavailable(_) => {
                feedback_line(TOKENS_SELECTOR, TOKENS_TITLE, detail, Tone::Quiet).into_any_element()
            }
            TokenCount::Counting | TokenCount::Counted(_) => div().child(detail).into_any_element(),
        };
        h_flex()
            .gap(DETAILS_GAP)
            .text_size(SECONDARY_SIZE)
            .text_color(cx.theme().muted_foreground)
            .child(
                div()
                    .flex_shrink_0()
                    .child(format_size(self.file.size as u64)),
            )
            .child(div().flex_1().min_w_0().child(kept_line(Some(detail))))
    }

    pub(super) fn shown(&self, cx: &gpui::App) -> ViewedAttachment {
        ViewedAttachment {
            name: self.file.name.clone(),
            details: self.details(),
            text: self.text_view.read(cx).value().to_string(),
            shown_rows: self.text_view.read(cx).visible_row_range(),
            summary: self.summary.text(),
            summary_action: self.summary_action(),
            summary_failure: self.kept_summary_failure(),
            regenerating: self.regenerating,
        }
    }

    fn counted(&mut self, outcome: Result<usize, String>, cx: &mut Context<Self>) {
        self.tokens = match outcome {
            Ok(tokens) => TokenCount::Counted(tokens),
            Err(reason) => TokenCount::Unavailable(reason),
        };
        cx.notify();
    }
}

impl Render for AttachmentViewer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let label = format!("Extracted text of {}", self.file.name);
        v_flex()
            .id(ATTACHMENT_VIEWER_SELECTOR)
            .debug_selector(|| ATTACHMENT_VIEWER_SELECTOR.to_owned())
            // The toolkit names a dialog only from a plain-text title, which it cannot cut short.
            .role(gpui::Role::Group)
            .aria_label(self.file.name.clone())
            .min_h_0()
            .gap_3()
            .child(self.details_line(cx))
            .child(
                div()
                    .debug_selector(|| ATTACHMENT_VIEWER_TEXT_SELECTOR.to_owned())
                    .h(TEXT_HEIGHT)
                    .min_h(TEXT_MIN_HEIGHT)
                    .child(
                        Editor::new(&self.text_view)
                            .readonly(true)
                            .aria_label(label)
                            .h_full(),
                    ),
            )
            .children(self.summary_room(cx))
    }
}

/// Counts `text` with the tokenizer `connection` reads now. Runs inside the GUI's tokio runtime.
async fn count_tokens(
    connection: ChatConnection,
    reading: ConnectionGuard,
    text: Arc<str>,
) -> Result<usize, String> {
    let context = read_context(connection, Some(reading)).await?;
    context
        .token_counter
        .count_by_server(&text)
        .await
        .map_err(|error| error_chain(&error))
}

impl ChatView {
    /// What the open viewer shows, or `None` while none is open.
    pub fn viewed_attachment(&self, cx: &gpui::App) -> Option<ViewedAttachment> {
        let viewer = self.viewer.as_ref()?.upgrade()?;
        Some(viewer.read(cx).shown(cx))
    }

    /// Opens the viewer on `file`, held as `holding` in the shown Session. Closing it gives the
    /// focus to `return_focus`. A file whose tokens were not counted yet is counted with the
    /// connection's tokenizer, not read from disk again.
    pub(super) fn open_attachment_viewer(
        &mut self,
        file: AttachedFile,
        holding: Holding,
        return_focus: &FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let count_needed = file.tokens.is_none();
        let text = file.text.clone();
        let copied = SharedString::from(text.to_string());
        let target = self
            .shown()
            .and_then(|shown| SummaryTarget::of(&shown.id, &file, holding));
        let connection = self.connection.clone();
        let viewer = cx.new(|cx| AttachmentViewer::new(file, connection, target, window, cx));
        viewer.update(cx, |viewer, cx| viewer.follow_summary(cx));
        if count_needed {
            match self.connection.clone() {
                Some(connection) => {
                    let reading = self.in_flight.guard();
                    let counting = count_viewed_tokens(&viewer, connection, reading, text, cx);
                    viewer.update(cx, |viewer, _| viewer.counting = Some(counting));
                }
                None => viewer.update(cx, |viewer, cx| {
                    viewer.counted(Err(NOT_CONNECTED.to_owned()), cx);
                }),
            }
        }
        self.viewer = Some(viewer.downgrade());
        window.focus(return_focus, cx);
        let text_focus = viewer.read(cx).text_view.focus_handle(cx);
        let shown = viewer.clone();
        let name = SharedString::from(viewer.read(cx).file.name.clone());
        let copy = cx.new(|_| CopyTextButton::new(ATTACHMENT_VIEWER_COPY_SELECTOR, copied));
        open_dialog(window, cx, move |dialog, _, cx| {
            let shown = shown.clone();
            let action = shown.read(cx).summary_action().map(|label| {
                let viewer = shown.clone();
                div()
                    .debug_selector(|| ATTACHMENT_VIEWER_SUMMARIZE_SELECTOR.to_owned())
                    .child(
                        Button::new(ATTACHMENT_VIEWER_SUMMARIZE_SELECTOR)
                            .label(label)
                            .on_click(move |_, _, cx| viewer.update(cx, |v, cx| v.summarize(cx))),
                    )
            });
            dialog
                .title(
                    div().pr(CLOSE_BUTTON_ROOM).child(
                        div()
                            .debug_selector(|| ATTACHMENT_VIEWER_NAME_SELECTOR.to_owned())
                            .truncate()
                            .child(name.clone()),
                    ),
                )
                .w(DIALOG_WIDTH)
                .content(move |body, _, _| body.min_h_0().child(shown.clone()))
                // Copy stays at the far end, where the action beside it comes and goes.
                .footer(
                    h_flex()
                        .justify_end()
                        .gap(FOOTER_GAP)
                        .children(action)
                        .child(copy.clone()),
                )
        });
        window.focus(&text_focus, cx);
    }
}

/// Counts `text` for `viewer` with the tokenizer `connection` reads now, off the UI thread.
fn count_viewed_tokens(
    viewer: &Entity<AttachmentViewer>,
    connection: ChatConnection,
    reading: ConnectionGuard,
    text: Arc<str>,
    cx: &mut Context<ChatView>,
) -> Task<()> {
    let viewer = viewer.downgrade();
    let counted = tokio_bridge::spawn(cx, count_tokens(connection, reading, text));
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
