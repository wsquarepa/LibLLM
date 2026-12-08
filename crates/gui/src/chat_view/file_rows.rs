//! File snapshots in the message list. A file snapshot has no row of its own: each user message
//! is shown with the file snapshots right above it as chips among its header badges, and a run
//! of file snapshots with no user message after it, which only an import can produce, is shown
//! as a "File" row of chips.

use std::sync::Arc;

use adamantine_app::attachments::Attachment;
use adamantine_core::files::{is_snapshot, snapshot_basename, snapshot_inner_text};
use adamantine_core::session::{NodeId, Role};
use adamantine_core::text::format_size;
use gpui::{
    AnyElement, Context, Div, ElementId, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Pixels, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    div, px,
};
use gpui_component::{ActiveTheme as _, Icon, Sizable as _, StyledExt as _, h_flex};
use gpui_kit_assets::IconName;

use super::composer::thousands_separated;
use super::viewer_summary::Holding;
use super::{ChatMessage, ChatView};
use crate::theme;
use crate::theme::type_scale::SECONDARY_SIZE;

/// What a "File" row is called, in its label line and to a screen reader.
pub(super) const FILE_ROW_LABEL: &str = "File";
/// What separates the parts of a file's description on its thumbnail, its chip and the viewer.
pub(super) const SEPARATOR: &str = "\u{b7}";
const CHIP_HEIGHT: Pixels = px(22.);
const CHIP_PADDING_X: Pixels = px(6.);
const CHIP_GAP: Pixels = px(4.);
const CHIP_ICON_SIZE: Pixels = px(12.);
const CHIP_MAX_WIDTH: Pixels = px(240.);

/// A file of `size` bytes as its thumbnail and the viewer describe it: its size, then `detail`.
pub(super) fn sized(size: usize, detail: &str) -> String {
    format!("{} {SEPARATOR} {detail}", format_size(size as u64))
}

/// A file's count of `tokens`, as its thumbnail and the viewer read it.
pub(crate) fn token_count(tokens: usize) -> String {
    format!("{} tokens", thousands_separated(tokens))
}

/// Names chip `chip` of message row `index`.
pub fn attachment_chip_selector(index: usize, chip: usize) -> String {
    format!("chat-message-{index}-file-{chip}")
}

/// A file attached to a message, as its chip shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttachedFile {
    pub name: String,
    /// The bytes of the text its file snapshot stores.
    pub size: usize,
    /// The text its file snapshot stores, which the attachment viewer shows.
    pub text: Arc<str>,
    /// The tokens of [`Self::text`] when they were counted as the file was attached. A file
    /// read from a stored snapshot has none until the viewer counts it.
    pub tokens: Option<usize>,
    /// The stored file snapshot, or `None` for one that is not stored yet.
    pub node_id: Option<NodeId>,
}

impl AttachedFile {
    pub(super) fn of(attachment: &Attachment) -> Self {
        Self {
            name: attachment.basename().to_owned(),
            size: attachment.byte_size(),
            text: attachment.text().into(),
            tokens: attachment.tokens(),
            node_id: None,
        }
    }

    /// The file `message` is the snapshot of, or `None` when it is no file snapshot.
    fn of_snapshot(message: &ChatMessage) -> Option<Self> {
        let content = &message.stored_text;
        if message.role != Role::System || !is_snapshot(content) {
            return None;
        }
        let text = snapshot_inner_text(content);
        Some(Self {
            name: snapshot_basename(content)?,
            size: text.len(),
            text: text.into(),
            tokens: None,
            node_id: message.node_id,
        })
    }

    /// What its chip reads: the name and the size.
    pub fn label(&self) -> String {
        format!(
            "{} {SEPARATOR} {}",
            self.name,
            format_size(self.size as u64)
        )
    }
}

/// `messages`, a branch with a row per message, with each run of file snapshots taken out of it:
/// a run is the attachments of the user message right after it, or else a "File" row that stands
/// where its last snapshot was.
pub(super) fn fold_file_snapshots(messages: Vec<ChatMessage>) -> Vec<ChatMessage> {
    let mut rows = Vec::with_capacity(messages.len());
    let mut run: Vec<AttachedFile> = Vec::new();
    let mut last_snapshot: Option<ChatMessage> = None;
    for message in messages {
        if let Some(file) = AttachedFile::of_snapshot(&message) {
            run.push(file);
            last_snapshot = Some(message);
            continue;
        }
        if let Some(snapshot) = last_snapshot.take() {
            let files = std::mem::take(&mut run);
            if message.role == Role::User {
                rows.push(ChatMessage {
                    attachments: files,
                    ..message
                });
                continue;
            }
            rows.push(file_row(snapshot, files));
        }
        rows.push(message);
    }
    if let Some(snapshot) = last_snapshot {
        rows.push(file_row(snapshot, run));
    }
    rows
}

/// The "File" row of `files`, a run whose last snapshot is `last`.
fn file_row(last: ChatMessage, files: Vec<AttachedFile>) -> ChatMessage {
    ChatMessage {
        text: String::new(),
        reasoning: None,
        attachments: files,
        ..last
    }
}

impl ChatMessage {
    /// Whether this is the "File" row of a run of file snapshots with no user message after it.
    pub fn is_file_row(&self) -> bool {
        self.role == Role::System && !self.attachments.is_empty()
    }

    /// How many stored messages this row stands for: its file snapshots, and the message itself
    /// unless it is a "File" row, which is only its snapshots.
    pub(super) fn stored_count(&self) -> usize {
        let message = usize::from(!self.is_file_row());
        self.attachments.len() + message
    }
}

impl ChatView {
    /// The label of the "File" row, which names it in the place of an author.
    pub(super) fn file_row_heading(cx: &Context<Self>) -> Div {
        div()
            .text_size(cx.theme().font_size)
            .font_semibold()
            .child(FILE_ROW_LABEL)
    }

    /// The parts of the "File" row at `index` under its label: the chips of `files`.
    pub(super) fn file_row_parts(
        &self,
        index: usize,
        files: &[AttachedFile],
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        vec![self.file_chips(index, files, cx).into_any_element()]
    }

    /// The chips of `files` on row `index`, each its name and size, and each a tab stop that
    /// opens the attachment viewer on Enter, Space or a click.
    pub(super) fn file_chips(
        &self,
        index: usize,
        files: &[AttachedFile],
        cx: &Context<Self>,
    ) -> Div {
        let theme = cx.theme();
        h_flex()
            .flex_wrap()
            .gap(CHIP_GAP)
            .children(files.iter().enumerate().map(|(chip, file)| {
                let label = SharedString::from(file.label());
                let mut element = h_flex()
                    .id(ElementId::from(SharedString::from(
                        attachment_chip_selector(index, chip),
                    )))
                    .debug_selector(|| attachment_chip_selector(index, chip))
                    .role(gpui::Role::Button)
                    .aria_label(label.clone())
                    .cursor_pointer();
                if let Some(focus) = self.chip_focus.get(index).and_then(|row| row.get(chip)) {
                    element = element.track_focus(focus);
                }
                theme::focus_ring(element, false, cx)
                    .focus_visible(|style| theme::focus_ring(style, true, cx))
                    .on_click(cx.listener(move |view, _, window, cx| {
                        view.open_chip(index, chip, window, cx);
                    }))
                    .h(CHIP_HEIGHT)
                    .max_w(CHIP_MAX_WIDTH)
                    .px(CHIP_PADDING_X)
                    .gap(CHIP_GAP)
                    .items_center()
                    .rounded(theme.radius)
                    .bg(theme.muted)
                    .text_size(SECONDARY_SIZE)
                    .text_color(theme.muted_foreground)
                    .child(Icon::new(IconName::FileText).with_size(CHIP_ICON_SIZE))
                    .child(div().min_w_0().truncate().child(label))
            }))
    }

    /// Gives every chip of every row its own focus handle, which a chip keeps while its row
    /// keeps its place in the list.
    pub(super) fn sync_chip_focus(&mut self, cx: &mut Context<Self>) {
        let counts: Vec<usize> = self
            .messages()
            .iter()
            .map(|message| message.attachments.len())
            .collect();
        self.chip_focus.resize_with(counts.len(), Vec::new);
        for (handles, count) in self.chip_focus.iter_mut().zip(counts) {
            handles.resize_with(count, || cx.focus_handle().tab_stop(true));
        }
    }

    /// Whether chip `chip` of row `index` has the keyboard focus.
    pub fn chip_focused(&self, index: usize, chip: usize, window: &Window) -> bool {
        self.chip_focus
            .get(index)
            .and_then(|row| row.get(chip))
            .is_some_and(|focus| focus.is_focused(window))
    }

    /// Opens the viewer on chip `chip` of row `index`, and gives the focus back to the chip.
    fn open_chip(
        &mut self,
        index: usize,
        chip: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(file) = self
            .messages()
            .get(index)
            .and_then(|message| message.attachments.get(chip))
            .cloned()
        else {
            return;
        };
        let Some(focus) = self
            .chip_focus
            .get(index)
            .and_then(|row| row.get(chip))
            .cloned()
        else {
            return;
        };
        self.open_attachment_viewer(file, Holding::Stored, &focus, window, cx);
    }

    /// Opens the viewer on file `chip` of row `index` from the row's context menu, and gives
    /// the focus back to the row.
    pub(super) fn open_menu_attachment(
        &mut self,
        index: usize,
        chip: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(file) = self
            .messages()
            .get(index)
            .and_then(|message| message.attachments.get(chip))
            .cloned()
        else {
            return;
        };
        let Some(focus) = self.message_focus.get(index).cloned() else {
            return;
        };
        self.open_attachment_viewer(file, Holding::Stored, &focus, window, cx);
    }
}
