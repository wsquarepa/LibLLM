//! Attaching files to the composer's draft: the Attach button and the native dialog it shares
//! with Ctrl/Cmd+O and `/attach`, the read of each chosen file off the UI thread, and the
//! attachment area that shows a thumbnail per file and the refusals (ADR-0012 channel 1).

use std::path::{Path, PathBuf};

use adamantine_app::attachments::{AttachmentLimits, read_attachment, stored_attachment};
use adamantine_app::chat::ChatConnection;
use adamantine_core::config::FilesConfig;
use adamantine_core::text::error_chain;
use gpui::{
    AnyElement, Context, Div, InteractiveElement as _, IntoElement as _, ParentElement as _,
    PathPromptOptions, Pixels, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName;

use super::file_rows::AttachedFile;
use super::pending_attachments::{EntryId, PendingEntry, ReadOutcome};
use super::{ATTACH_REFUSAL_SELECTOR, ATTACH_SELECTOR, ATTACHMENTS_SELECTOR, ChatView};
use crate::keyboard::{ATTACHMENT_CONTEXT, RemoveAttachment};
use crate::theme;
use crate::theme::type_scale::SECONDARY_SIZE;
use crate::tokio_bridge;

/// What the chat says when an attach path is used while `[files] enabled` is off.
const ATTACHMENTS_OFF: &str = "Attachments are turned off.";
const DIALOG_PROMPT: &str = "Attach";
/// Why a file cannot be counted while the chat has no server to count it with.
pub(super) const NOT_CONNECTED: &str = "the app is not connected to a server";
const AREA_PADDING_X: Pixels = px(12.);
const AREA_GAP: Pixels = px(6.);
const THUMBNAIL_HEIGHT: Pixels = px(28.);
const THUMBNAIL_PADDING_X: Pixels = px(8.);
const THUMBNAIL_GAP: Pixels = px(6.);
const THUMBNAIL_ICON_SIZE: Pixels = px(14.);
const THUMBNAIL_MAX_WIDTH: Pixels = px(280.);

/// Names thumbnail `index` of the composer's attachment area.
pub fn thumbnail_selector(index: usize) -> String {
    format!("chat-attachment-{index}")
}

/// The file's name as its thumbnail shows it before it is read.
pub(super) fn basename(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

/// Reads the file at `path` as an attachment under the size and context limits `connection`
/// reads now, with the connection's tokenizer. Blocks on the settings, the file and the count,
/// so it runs off the UI thread, inside the GUI's tokio runtime.
fn read_file(connection: &ChatConnection, path: &Path) -> ReadOutcome {
    let context = connection
        .read_context()
        .map_err(|error| error_chain(&error))?;
    let limits = AttachmentLimits {
        per_file_bytes: context.files.per_file_bytes,
        context_tokens: context.context_limit,
    };
    tokio::runtime::Handle::current()
        .block_on(read_attachment(path, limits, &context.token_counter))
        .map_err(|error| error.to_string())
}

/// The attachment `name` holding `text`, as a file snapshot stored it, with `tokens` as its
/// count when that is known and otherwise counted with the connection's tokenizer, under the
/// context limit it reads now (see [`stored_attachment`]). Blocks on the settings and the count,
/// so it runs off the UI thread, inside the GUI's tokio runtime.
fn keep_stored(
    connection: &ChatConnection,
    name: String,
    text: String,
    tokens: Option<usize>,
) -> ReadOutcome {
    let context = connection
        .read_context()
        .map_err(|error| error_chain(&error))?;
    tokio::runtime::Handle::current()
        .block_on(stored_attachment(
            name,
            text,
            tokens,
            context.context_limit,
            &context.token_counter,
        ))
        .map_err(|error| error.to_string())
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

    /// Opens the platform's multi-select dialog and attaches the files chosen in it, or says
    /// that attachments are turned off.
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
        cx.spawn_in(window, async move |this, cx| {
            let paths = match chosen.await {
                Ok(Ok(Some(paths))) => Ok(paths),
                Ok(Ok(None)) => return,
                Ok(Err(error)) => Err(error),
                Err(error) => Err(anyhow::Error::new(error)),
            };
            this.update(cx, |view, cx| match paths {
                Ok(paths) => view.attach_paths(paths, cx),
                Err(error) => {
                    tracing::error!(error = %error_chain(error.as_ref()), "chat_view.attach_dialog");
                    view.attachments.clear_refusals();
                    view.attachments
                        .refuse(format!("Could not open the file dialog: {error:#}"));
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Attaches the files at `paths` after those already attached, each read off the UI thread
    /// into a thumbnail. The refusals of an earlier attach are cleared.
    pub(crate) fn attach_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if !self.files.enabled {
            self.show_note(ATTACHMENTS_OFF, cx);
            return;
        }
        self.attachments.clear_refusals();
        for path in paths {
            self.read_into_thumbnail(path, cx);
        }
        cx.notify();
    }

    fn read_into_thumbnail(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.start_read(
            basename(&path),
            move |connection| read_file(connection, &path),
            cx,
        );
    }

    /// Adds a thumbnail for the file kept from a stored message, holding `file`'s stored text,
    /// which is counted again but never read from disk.
    pub(super) fn keep_stored_file(&mut self, file: &AttachedFile, cx: &mut Context<Self>) {
        let (name, text, tokens) = (file.name.clone(), file.text.to_string(), file.tokens);
        self.start_read(
            file.name.clone(),
            move |connection| keep_stored(connection, name, text, tokens),
            cx,
        );
    }

    /// Adds a thumbnail for the file `name` after the others, while `read` makes its attachment
    /// off the UI thread, inside the GUI's tokio runtime.
    fn start_read(
        &mut self,
        name: String,
        read: impl FnOnce(&ChatConnection) -> ReadOutcome + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some(connection) = self.connection.clone() else {
            self.attachments
                .refuse(format!("{name} can't be tokenized: {NOT_CONNECTED}"));
            return;
        };
        let id = self.attachments.new_id();
        let read = tokio_bridge::spawn_blocking(cx, move || read(&connection));
        let task = cx.spawn(async move |this, cx| {
            let outcome = read.await.unwrap_or_else(|error| Err(error_chain(&error)));
            this.update(cx, |view, cx| view.finish_read(id, outcome, cx))
                .ok();
        });
        self.attachments
            .push_reading(id, name, cx.focus_handle().tab_stop(true), task);
    }

    /// Ends the read of thumbnail `id` under the `[files]` settings as they are now, so a file
    /// read after attachments were turned off is refused.
    fn finish_read(&mut self, id: EntryId, outcome: ReadOutcome, cx: &mut Context<Self>) {
        let outcome = if self.files.enabled {
            outcome
        } else {
            Err(ATTACHMENTS_OFF.to_owned())
        };
        let per_message_bytes = self.files.per_message_bytes;
        // A draft set aside by an edit keeps reading its files meanwhile.
        match self.composer_edit.as_mut() {
            Some(edit) if !self.attachments.holds(id) => {
                edit.set_aside_files_mut()
                    .finish(id, outcome, per_message_bytes);
            }
            _ => self.attachments.finish(id, outcome, per_message_bytes),
        }
        cx.notify();
    }

    /// Removes thumbnail `id`, moving the focus it had to the thumbnail now in its place, the
    /// one before it, or the draft text.
    fn remove_attachment(&mut self, id: EntryId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(position) = self.attachments.remove(id, self.files.per_message_bytes) else {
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
        cx.notify();
    }

    /// Opens the viewer on thumbnail `id` once its file is read, and gives the focus back to
    /// the thumbnail. A file still being read has no text to show yet.
    fn open_thumbnail(&mut self, id: EntryId, window: &mut Window, cx: &mut Context<Self>) {
        let Some((file, focus)) = self
            .attachments
            .entries()
            .iter()
            .find(|entry| entry.id == id)
            .and_then(|entry| Some((entry.viewed()?, entry.focus.clone())))
        else {
            return;
        };
        self.open_attachment_viewer(file, None, &focus, window, cx);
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

    /// The thumbnails of the files attached to the draft and the refusals since the last
    /// attach, or nothing while there are neither.
    pub(super) fn attachment_area(&self, cx: &mut Context<Self>) -> Option<Div> {
        let entries = self.attachments.entries();
        let refusals = self.attachments.refusals();
        if entries.is_empty() && refusals.is_empty() {
            return None;
        }
        let thumbnails: Vec<AnyElement> = entries
            .iter()
            .enumerate()
            .map(|(index, entry)| self.thumbnail(index, entry, cx))
            .collect();
        let danger = cx.theme().danger;
        let refusal_lines = refusals.iter().enumerate().map(|(index, refusal)| {
            div()
                .id(("chat-attach-refusal", index))
                .debug_selector(|| ATTACH_REFUSAL_SELECTOR.to_owned())
                .role(gpui::Role::Alert)
                .aria_label(refusal.clone())
                .text_size(SECONDARY_SIZE)
                .text_color(danger)
                .child(refusal.clone())
        });
        Some(
            v_flex()
                .debug_selector(|| ATTACHMENTS_SELECTOR.to_owned())
                .px(AREA_PADDING_X)
                .gap(AREA_GAP)
                .when(!thumbnails.is_empty(), |area| {
                    area.child(h_flex().flex_wrap().gap(AREA_GAP).children(thumbnails))
                })
                .children(refusal_lines),
        )
    }

    fn thumbnail(&self, index: usize, entry: &PendingEntry, cx: &mut Context<Self>) -> AnyElement {
        let id = entry.id;
        let label: SharedString = entry.label().into();
        let theme = cx.theme();
        let remove = Button::new(("chat-attachment-remove", index))
            .ghost()
            .xsmall()
            .icon(IconName::Close)
            // Delete and Backspace remove the focused thumbnail from the keyboard.
            .tab_stop(false)
            .accessibility_label("Remove attachment")
            .on_click(cx.listener(move |view, _, window, cx| {
                view.remove_attachment(id, window, cx);
            }));
        h_flex()
            .id(("chat-attachment", index))
            .debug_selector(|| thumbnail_selector(index))
            .key_context(ATTACHMENT_CONTEXT)
            .track_focus(&entry.focus)
            .role(gpui::Role::ListItem)
            .aria_label(label.clone())
            .map(|element| theme::focus_ring(element, false, cx))
            .focus(|style| theme::focus_ring(style, true, cx))
            .on_action(cx.listener(move |view, _: &RemoveAttachment, window, cx| {
                view.remove_attachment(id, window, cx);
            }))
            .cursor_pointer()
            .on_click(cx.listener(move |view, _, window, cx| {
                view.open_thumbnail(id, window, cx);
            }))
            .h(THUMBNAIL_HEIGHT)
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
                    .text_color(theme.muted_foreground),
            )
            .child(div().min_w_0().truncate().child(label))
            .child(remove)
            .into_any_element()
    }
}
