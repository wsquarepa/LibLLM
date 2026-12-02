//! The files attached to the composer's draft before it is sent: structured state beside the
//! text, never text in it (ADR-0030). Each file is read when it is attached, so an entry is
//! either still being read or holds the text its file snapshot will store; a file that is refused
//! never becomes an entry, and its refusal is kept to be shown instead.

use adamantine_app::attachments::Attachment;
use adamantine_core::files::check_message_total;
use adamantine_core::text::format_size;
use gpui::{FocusHandle, SharedString, Task};

use super::composer::thousands_separated;

const SEPARATOR: &str = "\u{b7}";
const READING: &str = "Reading\u{2026}";

/// Names one pending entry for as long as it exists, wherever it moves in the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct EntryId(u64);

/// What a read of one file came to: the attachment and the per-message cap it was read under,
/// or the refusal to show.
pub(super) type ReadOutcome = Result<(Attachment, usize), String>;

pub(super) enum EntryState {
    /// The file is being read. Dropping the task forgets the read.
    Reading {
        name: String,
        _read: Task<()>,
    },
    Read(Attachment),
}

/// One thumbnail: a file being read or read, with the focus its thumbnail takes.
pub(super) struct PendingEntry {
    pub(super) id: EntryId,
    pub(super) focus: FocusHandle,
    pub(super) state: EntryState,
}

impl PendingEntry {
    /// What the thumbnail reads: the file's name, then its extracted size and token count, or
    /// that it is still being read.
    pub(super) fn label(&self) -> String {
        match &self.state {
            EntryState::Reading { name, .. } => format!("{name} {SEPARATOR} {READING}"),
            EntryState::Read(attachment) => format!(
                "{} {SEPARATOR} {} {SEPARATOR} {} tokens",
                attachment.basename(),
                format_size(attachment.byte_size() as u64),
                thousands_separated(attachment.tokens()),
            ),
        }
    }
}

#[derive(Default)]
pub(super) struct PendingAttachments {
    entries: Vec<PendingEntry>,
    /// Why files were refused since the last attach began, shown in the attachment area.
    refusals: Vec<SharedString>,
    next_id: u64,
}

impl PendingAttachments {
    pub(super) fn entries(&self) -> &[PendingEntry] {
        &self.entries
    }

    pub(super) fn refusals(&self) -> &[SharedString] {
        &self.refusals
    }

    /// An id no entry has had.
    pub(super) fn new_id(&mut self) -> EntryId {
        self.next_id += 1;
        EntryId(self.next_id)
    }

    /// Adds a thumbnail for the file `name` being read by `read`, after the others.
    pub(super) fn push_reading(
        &mut self,
        id: EntryId,
        name: String,
        focus: FocusHandle,
        read: Task<()>,
    ) {
        self.entries.push(PendingEntry {
            id,
            focus,
            state: EntryState::Reading { name, _read: read },
        });
    }

    /// Adds already read `attachments` after the others, each with the focus `focus` makes.
    pub(super) fn push_read(
        &mut self,
        attachments: Vec<Attachment>,
        mut focus: impl FnMut() -> FocusHandle,
    ) {
        for attachment in attachments {
            let id = self.new_id();
            self.entries.push(PendingEntry {
                id,
                focus: focus(),
                state: EntryState::Read(attachment),
            });
        }
    }

    /// Ends the read of entry `id`. A file read whole is kept unless it takes the attachments'
    /// extracted text over the per-message cap it was read under; a refused file loses its
    /// thumbnail and its refusal is kept. A read whose thumbnail was removed meanwhile is
    /// forgotten.
    pub(super) fn finish(&mut self, id: EntryId, outcome: ReadOutcome) {
        let Some(position) = self.entries.iter().position(|entry| entry.id == id) else {
            return;
        };
        let refusal = match outcome {
            Ok((attachment, per_message_bytes)) => {
                match check_message_total(
                    self.read_bytes() + attachment.byte_size(),
                    per_message_bytes,
                ) {
                    Ok(()) => {
                        self.entries[position].state = EntryState::Read(attachment);
                        return;
                    }
                    Err(error) => error.to_string(),
                }
            }
            Err(refusal) => refusal,
        };
        self.entries.remove(position);
        self.refusals.push(refusal.into());
    }

    /// Shows `refusal` with the others.
    pub(super) fn refuse(&mut self, refusal: String) {
        self.refusals.push(refusal.into());
    }

    pub(super) fn clear_refusals(&mut self) {
        self.refusals.clear();
    }

    /// Removes entry `id`, returning where it was.
    pub(super) fn remove(&mut self, id: EntryId) -> Option<usize> {
        let position = self.entries.iter().position(|entry| entry.id == id)?;
        self.entries.remove(position);
        Some(position)
    }

    /// Whether any file is still being read, which holds back a send.
    pub(super) fn is_reading(&self) -> bool {
        self.entries
            .iter()
            .any(|entry| matches!(entry.state, EntryState::Reading { .. }))
    }

    /// The tokens of the files read so far, which the composer's estimate adds.
    pub(super) fn tokens(&self) -> usize {
        self.read().map(Attachment::tokens).sum()
    }

    /// Takes every entry and the refusals away, returning the attachments read, in order.
    pub(super) fn take(&mut self) -> Vec<Attachment> {
        self.refusals.clear();
        std::mem::take(&mut self.entries)
            .into_iter()
            .filter_map(|entry| match entry.state {
                EntryState::Read(attachment) => Some(attachment),
                EntryState::Reading { .. } => None,
            })
            .collect()
    }

    fn read(&self) -> impl Iterator<Item = &Attachment> {
        self.entries.iter().filter_map(|entry| match &entry.state {
            EntryState::Read(attachment) => Some(attachment),
            EntryState::Reading { .. } => None,
        })
    }

    fn read_bytes(&self) -> usize {
        self.read().map(Attachment::byte_size).sum()
    }
}
