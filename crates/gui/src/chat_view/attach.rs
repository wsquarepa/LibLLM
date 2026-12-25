//! Attaching files to the composer's draft: the Attach button and the native dialog it shares
//! with Ctrl/Cmd+O, the read of each chosen file off the UI thread, and the
//! attachment area that shows a thumbnail per file and, except on the start screen, which shows them
//! above its headline, the refusals (ADR-0012 channel 1).

use std::path::{Path, PathBuf};

use adamantine_app::attachments::{AttachmentLimits, read_attachment, stored_attachment};
use adamantine_app::chat::{ChatConnection, ChatContext, ConnectionGuard};
use adamantine_core::config::FilesConfig;
use adamantine_core::text::error_chain;
use gpui::{
    AnyElement, Context, Div, ElementId, FocusHandle, InteractiveElement as _, IntoElement as _,
    ParentElement as _, PathPromptOptions, Pixels, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName;

use super::file_rows::AttachedFile;
use super::pending_attachments::{PendingEntry, ReadOutcome};
use super::viewer_summary::Holding;
use super::{ATTACH_REFUSAL_SELECTOR, ATTACH_SELECTOR, ATTACHMENTS_SELECTOR, ChatView};
use crate::file_dialog::after_dialog;
use crate::keyboard::{ATTACHMENT_CONTEXT, RemoveChip};
use crate::theme;
use crate::theme::type_scale::SECONDARY_SIZE;
use crate::tokio_bridge;

/// What the chat says when an attach path is used while `[files] enabled` is off.
const ATTACHMENTS_OFF: &str = "Attachments are turned off.";
const DIALOG_PROMPT: &str = "Attach";
/// What a screen reader calls the list of the draft's thumbnails.
const ATTACHMENT_LIST_LABEL: &str = "Attachments";
/// Why a file cannot be counted while the chat has no server to count it with.
pub(super) const NOT_CONNECTED: &str = "the app is not connected to a server";
const AREA_PADDING_X: Pixels = px(12.);
const AREA_GAP: Pixels = px(6.);
const THUMBNAIL_HEIGHT: Pixels = px(28.);
const THUMBNAIL_PADDING_X: Pixels = px(8.);
const THUMBNAIL_GAP: Pixels = px(6.);
const THUMBNAIL_ICON_SIZE: Pixels = px(14.);
const THUMBNAIL_MAX_WIDTH: Pixels = px(280.);
const REMOVE_LABEL: &str = "Remove attachment";
const DISMISS_LABEL: &str = "Dismiss";

/// Names thumbnail `index` of the composer's attachment area.
pub fn thumbnail_selector(index: usize) -> String {
    format!("chat-attachment-{index}")
}

/// The most the files and refusals of the docked card take before they scroll: three rows of
/// thumbnails.
pub(super) fn docked_files_height() -> Pixels {
    THUMBNAIL_HEIGHT * 3. + AREA_GAP * 2.
}

/// Names the token count on thumbnail `index`.
fn thumbnail_count_selector(index: usize) -> String {
    format!("{}-count", thumbnail_selector(index))
}

/// The quiet X that takes a thumbnail or a refusal line out of the attachment area, called
/// `name`.
fn close_button(id: impl Into<ElementId>, name: &'static str) -> Button {
    Button::new(id)
        .ghost()
        .xsmall()
        .flex_shrink_0()
        .icon(IconName::Close)
        .accessibility_label(name)
        .tooltip(name)
}

/// The file's name as its thumbnail shows it before it is read.
pub(super) fn basename(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

/// The settings `connection` reads now, read on the runtime's blocking pool. `reading` is held
/// until the connection to the database is closed, even once nobody waits for the settings.
pub(super) async fn read_context(
    connection: ChatConnection,
    reading: Option<ConnectionGuard>,
) -> Result<ChatContext, String> {
    let read = move || {
        let _reading = reading;
        connection.read_context()
    };
    tokio::task::spawn_blocking(read)
        .await
        .map_err(|error| error_chain(&error))?
        .map_err(|error| error_chain(&error))
}

/// Reads the file at `path` as an attachment under the size and context limits `connection`
/// reads now, with the connection's tokenizer. Runs inside the GUI's tokio runtime.
async fn read_file(
    connection: ChatConnection,
    reading: ConnectionGuard,
    path: PathBuf,
) -> ReadOutcome {
    let context = read_context(connection, Some(reading)).await?;
    let limits = AttachmentLimits {
        per_file_bytes: context.files.per_file_bytes,
        context_tokens: context.context_limit,
    };
    read_attachment(&path, limits, &context.token_counter)
        .await
        .map_err(|error| error_chain(&error))
}

/// The attachment `file` holds, as a file snapshot stored it, with its count when that is known
/// and otherwise counted with the connection's tokenizer, under the context limit it reads now
/// (see [`stored_attachment`]). Runs inside the GUI's tokio runtime.
async fn keep_stored(
    connection: ChatConnection,
    reading: ConnectionGuard,
    file: AttachedFile,
) -> ReadOutcome {
    let context = read_context(connection, Some(reading)).await?;
    stored_attachment(
        file.name,
        file.text.to_string(),
        file.tokens,
        context.context_limit,
        &context.token_counter,
    )
    .await
    .map_err(|error| error_chain(&error))
}

impl ChatView {
    /// Whether `[files] enabled` is on, as the settings were last read.
    pub fn attachments_enabled(&self) -> bool {
        self.files.enabled
    }

    /// Takes up the settings' `[files]`: whether every attach path is on, and the per-message
    /// cap the attached files are held to. Both come from these adopted settings, while each read
    /// takes the per-file limit and the context limit from config.toml as it reads then.
    pub(crate) fn set_files_settings(&mut self, files: FilesConfig, cx: &mut Context<Self>) {
        self.files = files;
        cx.notify();
    }

    /// What each thumbnail of the composer reads, in order.
    pub fn thumbnails(&self) -> Vec<String> {
        self.attachments
            .entries()
            .iter()
            .map(PendingEntry::label)
            .collect()
    }

    /// Whether the read of thumbnail `index`'s file has ended, though its thumbnail may still say
    /// it is being read while it waits for a file attached before it.
    pub fn thumbnail_read(&self, index: usize) -> bool {
        self.attachments
            .entries()
            .get(index)
            .is_some_and(PendingEntry::is_read)
    }

    /// Whether thumbnail `index` has the keyboard focus.
    pub fn thumbnail_focused(&self, index: usize, window: &Window) -> bool {
        self.attachments
            .entries()
            .get(index)
            .is_some_and(|entry| entry.focus.is_focused(window))
    }

    /// Why files were refused, as the attachment area shows it.
    pub fn attach_refusals(&self) -> Vec<String> {
        self.attachments
            .refusals()
            .iter()
            .map(ToString::to_string)
            .collect()
    }

    /// Opens the platform's multi-select dialog and attaches the files chosen in it to the message
    /// of the session open now, whichever is shown by then, or says that attachments are turned
    /// off.
    pub fn attach_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.files.enabled {
            self.show_note(ATTACHMENTS_OFF, cx);
            return;
        }
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(DIALOG_PROMPT.into()),
        });
        let session = self.open_session_id();
        let failed_in = session.clone();
        after_dialog(
            chosen,
            window,
            cx,
            move |view, error, _, cx| {
                tracing::error!(error = %error_chain(error.as_ref()), "chat_view.attach_dialog");
                let files = view.files_of(&failed_in);
                files.clear_refusals();
                files.refuse(format!("Could not open the file dialog: {error:#}"));
                cx.notify();
            },
            move |view, paths, _, cx| view.attach_in(&session, paths, cx),
        );
    }

    /// Attaches the files at `paths` to the message in the composer, as [`Self::attach_in`] does.
    pub(crate) fn attach_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        self.attach_in(&self.open_session_id(), paths, cx);
    }

    /// Attaches the files at `paths` to the message of `session`, after those already attached,
    /// each read off the UI thread into a thumbnail. The refusals of an earlier attach are cleared.
    fn attach_in(&mut self, session: &Option<String>, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if !self.files.enabled {
            self.show_note(ATTACHMENTS_OFF, cx);
            return;
        }
        self.files_of(session).clear_refusals();
        for path in paths {
            self.read_into_thumbnail(session, path, cx);
        }
        cx.notify();
    }

    fn read_into_thumbnail(
        &mut self,
        session: &Option<String>,
        path: PathBuf,
        cx: &mut Context<Self>,
    ) {
        let name = basename(&path);
        let Some(connection) = self.connection.clone() else {
            self.files_of(session)
                .refuse(format!("{name} was not attached: {NOT_CONNECTED}"));
            return;
        };
        self.start_read(
            session,
            name,
            read_file(connection, self.in_flight.guard(), path),
            Self::finish_attached_read,
            cx,
        );
    }

    /// Adds a thumbnail for each of `files`, kept from a stored message with its stored text,
    /// which is never read from disk but counted again with `connection`'s tokenizer. Keeping a
    /// file is not attaching one, so `[files] enabled` does not refuse it.
    pub(super) fn keep_stored_files(
        &mut self,
        files: Vec<AttachedFile>,
        connection: &ChatConnection,
        cx: &mut Context<Self>,
    ) {
        let session = self.open_session_id();
        for file in files {
            let name = file.name.clone();
            self.start_read(
                &session,
                name,
                keep_stored(connection.clone(), self.in_flight.guard(), file),
                Self::finish_read,
                cx,
            );
        }
    }

    /// Adds a thumbnail for the file `name` to the message of `session`, after the others, while
    /// `read` makes its attachment inside the GUI's tokio runtime, and `finish` ends the read.
    fn start_read(
        &mut self,
        session: &Option<String>,
        name: String,
        read: impl Future<Output = ReadOutcome> + Send + 'static,
        finish: fn(&mut Self, &FocusHandle, ReadOutcome, &mut Context<Self>),
        cx: &mut Context<Self>,
    ) {
        let thumbnail = cx.focus_handle().tab_stop(true);
        let read_for = thumbnail.clone();
        let read = tokio_bridge::spawn(cx, read);
        let task = cx.spawn(async move |this, cx| {
            let outcome = read.await.unwrap_or_else(|error| Err(error_chain(&error)));
            this.update(cx, |view, cx| finish(view, &read_for, outcome, cx))
                .ok();
        });
        self.files_of(session).push_reading(name, thumbnail, task);
    }

    /// Ends the read of attached file `thumbnail` under the `[files]` settings as they are now, so a
    /// file read after attachments were turned off is refused.
    fn finish_attached_read(
        &mut self,
        thumbnail: &FocusHandle,
        outcome: ReadOutcome,
        cx: &mut Context<Self>,
    ) {
        let outcome = if self.files.enabled {
            outcome
        } else {
            Err(ATTACHMENTS_OFF.to_owned())
        };
        self.finish_read(thumbnail, outcome, cx);
    }

    /// Ends the read of `thumbnail` with `outcome`.
    fn finish_read(
        &mut self,
        thumbnail: &FocusHandle,
        outcome: ReadOutcome,
        cx: &mut Context<Self>,
    ) {
        let per_message_bytes = self.files.per_message_bytes;
        if let Some(files) = self.files_with(thumbnail) {
            files.finish(thumbnail, outcome, per_message_bytes);
        }
        self.recount_prompt(cx);
        cx.notify();
    }

    /// Removes `thumbnail`, moving the focus it had to the thumbnail now in its place, the
    /// one before it, or the draft text.
    fn remove_attachment(
        &mut self,
        thumbnail: &FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(position) = self
            .attachments
            .remove(thumbnail, self.files.per_message_bytes)
        else {
            return;
        };
        let entries = self.attachments.entries();
        let next = entries
            .get(position)
            .or_else(|| {
                position
                    .checked_sub(1)
                    .and_then(|before| entries.get(before))
            })
            .map(|entry| entry.focus.clone());
        let focus = next.unwrap_or_else(|| self.composer_focus(cx));
        window.focus(&focus, cx);
        self.recount_prompt(cx);
        cx.notify();
    }

    /// Opens the viewer on `thumbnail` once its file is read, and gives the focus back to
    /// the thumbnail. A file still being read has no text to show yet.
    fn open_thumbnail(
        &mut self,
        thumbnail: &FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let file = self
            .attachments
            .position(thumbnail)
            .and_then(|position| self.attachments.entries()[position].viewed());
        if let Some(file) = file {
            self.open_attachment_viewer(file, Holding::Pending, thumbnail, window, cx);
        }
    }

    /// The paperclip at the start of the composer footer, while attachments are turned on.
    pub(super) fn attach_button(&self, cx: &mut Context<Self>) -> Option<Div> {
        self.files.enabled.then(|| {
            div()
                .flex_shrink_0()
                .debug_selector(|| ATTACH_SELECTOR.to_owned())
                .child(
                    Button::new(ATTACH_SELECTOR)
                        .ghost()
                        .small()
                        .icon(IconName::Paperclip)
                        .accessibility_label("Attach files")
                        .tooltip("Attach files")
                        .on_click(cx.listener(|view, _, window, cx| view.attach_files(window, cx))),
                )
        })
    }

    /// The refusals since the last attach, a line each with its Dismiss, or nothing while there
    /// are none.
    pub(super) fn refusal_list(&self, cx: &Context<Self>) -> Option<Div> {
        let refusals = self.attachments.refusals();
        if refusals.is_empty() {
            return None;
        }
        let danger = cx.theme().danger;
        let scroll = if self.on_start_screen() {
            self.rooms.said.clone()
        } else {
            self.rooms.files.clone()
        };
        let focus = self.rooms.refusal_focus.clone();
        let lines = refusals
            .iter()
            .zip(&focus)
            .enumerate()
            .map(|(index, (refusal, focus))| {
                let dismiss = close_button(("chat-attach-refusal-dismiss", index), DISMISS_LABEL)
                    .track_focus(focus)
                    .on_click(cx.listener(move |view, _, window, cx| {
                        view.dismiss_refusal(index, window, cx);
                    }));
                h_flex()
                    .gap(THUMBNAIL_GAP)
                    .items_start()
                    .child(
                        div()
                            .id(("chat-attach-refusal", index))
                            .debug_selector(|| ATTACH_REFUSAL_SELECTOR.to_owned())
                            .role(gpui::Role::Alert)
                            .aria_label(refusal.clone())
                            .flex_1()
                            .min_w_0()
                            .text_size(SECONDARY_SIZE)
                            .text_color(danger)
                            .child(refusal.clone()),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .debug_selector(|| format!("chat-attach-refusal-dismiss-{index}"))
                            .child(dismiss),
                    )
            });
        Some(
            v_flex()
                .on_children_prepainted(self.reveal_focused(focus.clone(), scroll, cx))
                .children(lines),
        )
    }

    /// Takes the refusal at `index` away, with the focus its button had.
    fn dismiss_refusal(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.attachments.dismiss_refusal(index);
        window.focus(&self.composer_focus(cx), cx);
        cx.notify();
    }

    /// The thumbnails of the files attached to the draft with `refusals` under them, or nothing
    /// while there are neither.
    pub(super) fn attachment_area(
        &self,
        refusals: Option<Div>,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let entries = self.attachments.entries();
        if entries.is_empty() && refusals.is_none() {
            return None;
        }
        let thumbnails: Vec<AnyElement> = entries
            .iter()
            .enumerate()
            .map(|(index, entry)| self.thumbnail(index, entry, cx))
            .collect();
        let reveal =
            self.reveal_focused(self.attachments.thumbnails(), self.rooms.files.clone(), cx);
        Some(
            v_flex()
                .debug_selector(|| ATTACHMENTS_SELECTOR.to_owned())
                .px(AREA_PADDING_X)
                .gap(AREA_GAP)
                .when(!thumbnails.is_empty(), |area| {
                    area.child(
                        h_flex()
                            .on_children_prepainted(reveal)
                            .id("chat-attachment-list")
                            .role(gpui::Role::List)
                            .aria_label(ATTACHMENT_LIST_LABEL)
                            .flex_wrap()
                            .gap(AREA_GAP)
                            .children(thumbnails),
                    )
                })
                .children(refusals.map(|list| list.gap(AREA_GAP))),
        )
    }

    fn thumbnail(&self, index: usize, entry: &PendingEntry, cx: &mut Context<Self>) -> AnyElement {
        let crossed_out = entry.focus.clone();
        let opened = entry.focus.clone();
        let deleted = entry.focus.clone();
        let label: SharedString = entry.label().into();
        let name = SharedString::from(entry.name().to_owned());
        let (size, tokens) = entry.details();
        let theme = cx.theme();
        let detail = |text: String| {
            div()
                .flex_shrink_0()
                .text_color(theme.muted_foreground)
                .child(text)
        };
        let remove = close_button(("chat-attachment-remove", index), REMOVE_LABEL)
            // Delete and Backspace remove the focused thumbnail from the keyboard.
            .tab_stop(false)
            .on_click(cx.listener(move |view, _, window, cx| {
                view.remove_attachment(&crossed_out, window, cx);
            }));
        h_flex()
            .id(("chat-attachment", index))
            .debug_selector(|| thumbnail_selector(index))
            .key_context(ATTACHMENT_CONTEXT)
            .track_focus(&entry.focus)
            .role(gpui::Role::Button)
            .aria_label(label.clone())
            .map(|element| theme::focus_ring(element, false, cx))
            .focus_visible(|style| theme::focus_ring(style, true, cx))
            .on_action(cx.listener(move |view, _: &RemoveChip, window, cx| {
                view.remove_attachment(&deleted, window, cx);
            }))
            .cursor_pointer()
            .on_click(cx.listener(move |view, _, window, cx| {
                view.open_thumbnail(&opened, window, cx);
            }))
            .h(THUMBNAIL_HEIGHT)
            .min_w_0()
            .max_w(THUMBNAIL_MAX_WIDTH)
            .px(THUMBNAIL_PADDING_X)
            .gap(THUMBNAIL_GAP)
            .items_center()
            .rounded(theme.radius)
            .bg(theme.muted)
            .text_size(SECONDARY_SIZE)
            .child(
                Icon::new(IconName::FileText)
                    .with_size(THUMBNAIL_ICON_SIZE)
                    .flex_shrink_0()
                    .text_color(theme.muted_foreground),
            )
            .child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis_middle()
                    .child(name),
            )
            .child(detail(size))
            .children(
                tokens.map(|tokens| {
                    detail(tokens).debug_selector(|| thumbnail_count_selector(index))
                }),
            )
            .child(remove)
            .into_any_element()
    }
}
