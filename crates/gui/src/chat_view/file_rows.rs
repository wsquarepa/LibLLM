//! File snapshots in the message list. A file snapshot has no row of its own: each user message
//! is shown with the file snapshots right above it as chips among its header badges, and a run
//! of file snapshots with no user message after it, which only an import can produce, is shown
//! as a "File" row of chips.

use adamantine_app::attachments::Attachment;
use adamantine_core::files::{is_snapshot, snapshot_basename, snapshot_inner_text};
use adamantine_core::session::Role;
use adamantine_core::text::format_size;
use gpui::{
    AnyElement, App, Context, Div, InteractiveElement as _, IntoElement as _, ParentElement as _,
    Pixels, Styled as _, div, px,
};
use gpui_component::{ActiveTheme as _, Icon, Sizable as _, StyledExt as _, h_flex};
use gpui_kit_assets::IconName;

use super::{ChatMessage, ChatView};
use crate::theme::type_scale::SECONDARY_SIZE;

/// What a "File" row is called, in its label line and to a screen reader.
pub(super) const FILE_ROW_LABEL: &str = "File";
const SEPARATOR: &str = "\u{b7}";
const CHIP_HEIGHT: Pixels = px(22.);
const CHIP_PADDING_X: Pixels = px(6.);
const CHIP_GAP: Pixels = px(4.);
const CHIP_ICON_SIZE: Pixels = px(12.);
const CHIP_MAX_WIDTH: Pixels = px(240.);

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
}

impl AttachedFile {
    pub(super) fn of(attachment: &Attachment) -> Self {
        Self {
            name: attachment.basename().to_owned(),
            size: attachment.byte_size(),
        }
    }

    /// The file a stored message of `role` and `content` is the snapshot of, or `None` when it
    /// is no file snapshot.
    fn of_snapshot(role: Role, content: &str) -> Option<Self> {
        if role != Role::System || !is_snapshot(content) {
            return None;
        }
        Some(Self {
            name: snapshot_basename(content)?,
            size: snapshot_inner_text(content).len(),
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
        if let Some(file) = AttachedFile::of_snapshot(message.role, &message.stored_text) {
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

/// The chips of `files` on row `index`, each its name and size.
pub(super) fn chips(index: usize, files: &[AttachedFile], cx: &App) -> Div {
    let theme = cx.theme();
    h_flex()
        .flex_wrap()
        .gap(CHIP_GAP)
        .children(files.iter().enumerate().map(|(chip, file)| {
            h_flex()
                .debug_selector(|| attachment_chip_selector(index, chip))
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
                .child(div().min_w_0().truncate().child(file.label()))
        }))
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
    /// The parts of the "File" row at `index`: its label line and the chips of `files`.
    pub(super) fn file_row_parts(
        &self,
        index: usize,
        files: &[AttachedFile],
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        vec![
            div()
                .text_size(cx.theme().font_size)
                .font_semibold()
                .child(FILE_ROW_LABEL)
                .into_any_element(),
            chips(index, files, cx).into_any_element(),
        ]
    }
}
