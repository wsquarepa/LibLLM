//! The files attached to the composer's draft before it is sent: structured state beside the
//! text, never text in it (ADR-0030). Each file is read when it is attached, so an entry is
//! either still being read or holds the text its file snapshot will store; a file that is refused
//! never becomes an entry, and its refusal is kept to be shown instead. The per-message cap is
//! decided in the order the files were attached, whichever is read first.

use adamantine_app::attachments::Attachment;
use adamantine_core::files::check_message_total;
use gpui::{FocusHandle, SharedString, Task};

use super::file_rows::{AttachedFile, SEPARATOR, sized, token_count};

const READING: &str = "Reading\u{2026}";
/// What a thumbnail says in place of the count of a kept file that could not be counted.
const NOT_COUNTED: &str = "tokens not counted";

/// What a read of one file came to: the attachment, or the refusal to show.
pub(super) type ReadOutcome = Result<Attachment, String>;

pub(super) enum EntryState {
    /// The file is being read. Dropping the task forgets the read.
    Reading {
        name: String,
        _read: Task<()>,
    },
    /// The file is read, and waits for a file attached before it to be read, which comes first
    /// under the per-message cap.
    Waiting(Attachment),
    Read(Attachment),
}

/// One thumbnail: a file being read or read, with the focus its thumbnail takes, which also tells
/// it from every other thumbnail, wherever it moves.
pub(super) struct PendingEntry {
    pub(super) focus: FocusHandle,
    pub(super) state: EntryState,
}

impl PendingEntry {
    /// The file the thumbnail stands for as the viewer shows it, or `None` while it is being
    /// read or waits to be decided, with no text to show yet.
    pub(super) fn viewed(&self) -> Option<AttachedFile> {
        match &self.state {
            EntryState::Read(attachment) => Some(AttachedFile::of(attachment)),
            EntryState::Reading { .. } | EntryState::Waiting(_) => None,
        }
    }

    /// Whether the file's read has ended, though it may still wait for a file attached before it.
    pub(super) fn is_read(&self) -> bool {
        !matches!(self.state, EntryState::Reading { .. })
    }

    pub(super) fn name(&self) -> &str {
        match &self.state {
            EntryState::Reading { name, .. } => name,
            EntryState::Waiting(attachment) | EntryState::Read(attachment) => attachment.basename(),
        }
    }

    /// What the thumbnail reads: the file's name, then its extracted size and token count, or
    /// that it is still being read.
    pub(super) fn label(&self) -> String {
        let state = match &self.state {
            EntryState::Reading { .. } | EntryState::Waiting(_) => READING.to_owned(),
            EntryState::Read(attachment) => {
                let tokens = attachment
                    .tokens()
                    .map_or_else(|| NOT_COUNTED.to_owned(), token_count);
                sized(attachment.byte_size(), &tokens)
            }
        };
        format!("{} {SEPARATOR} {state}", self.name())
    }
}

#[derive(Default)]
pub(super) struct PendingAttachments {
    entries: Vec<PendingEntry>,
    /// Why files were refused since the last attach began, shown in the attachment area.
    refusals: Vec<SharedString>,
}

impl PendingAttachments {
    pub(super) fn entries(&self) -> &[PendingEntry] {
        &self.entries
    }

    /// Which thumbnails these are, in order.
    pub(super) fn thumbnails(&self) -> Vec<FocusHandle> {
        self.entries
            .iter()
            .map(|entry| entry.focus.clone())
            .collect()
    }

    pub(super) fn refusals(&self) -> &[SharedString] {
        &self.refusals
    }

    /// Adds a thumbnail for the file `name` being read by `read`, after the others.
    pub(super) fn push_reading(&mut self, name: String, focus: FocusHandle, read: Task<()>) {
        self.entries.push(PendingEntry {
            focus,
            state: EntryState::Reading { name, _read: read },
        });
    }

    /// Puts back `attachments`, read already, ahead of the others, as they were attached before
    /// them, each with the focus `focus` makes; then decides every file again under
    /// `per_message_bytes`, as [`Self::finish`] does.
    pub(super) fn restore(
        &mut self,
        attachments: Vec<Attachment>,
        mut focus: impl FnMut() -> FocusHandle,
        per_message_bytes: usize,
    ) {
        let restored: Vec<PendingEntry> = attachments
            .into_iter()
            .map(|attachment| PendingEntry {
                focus: focus(),
                state: EntryState::Waiting(attachment),
            })
            .collect();
        let others = std::mem::take(&mut self.entries);
        self.entries = restored
            .into_iter()
            .chain(others.into_iter().map(|entry| PendingEntry {
                state: match entry.state {
                    EntryState::Read(attachment) => EntryState::Waiting(attachment),
                    state => state,
                },
                ..entry
            }))
            .collect();
        self.decide(per_message_bytes);
    }

    /// Ends the read of `thumbnail`. A refused file loses its thumbnail and its refusal is kept.
    /// A file read whole is decided once every file attached before it is: it is kept unless it
    /// takes the extracted text of the files kept before it over `per_message_bytes`. A read
    /// whose thumbnail was removed meanwhile is forgotten.
    pub(super) fn finish(
        &mut self,
        thumbnail: &FocusHandle,
        outcome: ReadOutcome,
        per_message_bytes: usize,
    ) {
        let Some(position) = self.position(thumbnail) else {
            return;
        };
        match outcome {
            Ok(attachment) => self.entries[position].state = EntryState::Waiting(attachment),
            Err(refusal) => {
                self.entries.remove(position);
                self.refusals.push(refusal.into());
            }
        }
        self.decide(per_message_bytes);
    }

    /// Decides, in attach order, each waiting file that no file still being read is attached
    /// before: kept while the kept files' extracted text stays within `per_message_bytes`,
    /// refused otherwise.
    fn decide(&mut self, per_message_bytes: usize) {
        let mut kept_bytes = 0;
        let mut blocked = false;
        for entry in std::mem::take(&mut self.entries) {
            let state = match entry.state {
                EntryState::Waiting(attachment) if !blocked => {
                    let total = kept_bytes + attachment.byte_size();
                    if let Err(error) = check_message_total(total, per_message_bytes) {
                        self.refusals.push(error.to_string().into());
                        continue;
                    }
                    EntryState::Read(attachment)
                }
                state => state,
            };
            match &state {
                EntryState::Read(attachment) => kept_bytes += attachment.byte_size(),
                EntryState::Reading { .. } | EntryState::Waiting(_) => blocked = true,
            }
            self.entries.push(PendingEntry { state, ..entry });
        }
    }

    /// Where `thumbnail` is, if it is one of these.
    pub(super) fn position(&self, thumbnail: &FocusHandle) -> Option<usize> {
        self.entries
            .iter()
            .position(|entry| entry.focus == *thumbnail)
    }

    /// Shows `refusal` with the others.
    pub(super) fn refuse(&mut self, refusal: String) {
        self.refusals.push(refusal.into());
    }

    pub(super) fn clear_refusals(&mut self) {
        self.refusals.clear();
    }

    /// Removes `thumbnail`, returning where it was, then decides the files that waited behind
    /// it under `per_message_bytes`, as [`Self::finish`] does.
    pub(super) fn remove(
        &mut self,
        thumbnail: &FocusHandle,
        per_message_bytes: usize,
    ) -> Option<usize> {
        let position = self.position(thumbnail)?;
        self.entries.remove(position);
        self.decide(per_message_bytes);
        Some(position)
    }

    /// Whether any file is still being read or waits to be decided, which holds back a send.
    pub(super) fn is_reading(&self) -> bool {
        self.entries
            .iter()
            .any(|entry| !matches!(entry.state, EntryState::Read(_)))
    }

    /// The files read so far, in order, whose snapshots a send of the draft stores.
    pub(super) fn attachments(&self) -> Vec<Attachment> {
        self.entries
            .iter()
            .filter_map(|entry| match &entry.state {
                EntryState::Read(attachment) => Some(attachment.clone()),
                EntryState::Reading { .. } | EntryState::Waiting(_) => None,
            })
            .collect()
    }

    /// Drops every entry and the refusals, once they are sent.
    pub(super) fn clear(&mut self) {
        self.entries.clear();
        self.refusals.clear();
    }
}
