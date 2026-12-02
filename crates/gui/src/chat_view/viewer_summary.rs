//! The file summary of an attachment as the viewer shows it: the state of the file's row in the
//! `file_summaries` table, read when the viewer opens and followed while a summary is being made,
//! and the request for a new one. Only the row is read and written; the request itself is the
//! app crate's [`FileSummarizer`], which makes the summary the way condensing does.

use std::time::Duration;

use adamantine_app::chat::ChatConnection;
use adamantine_app::file_summarizer::{FileSummarizer, Regeneration, SummaryProgress};
use adamantine_core::files::FileToSummarize;
use adamantine_core::text::error_chain;
use adamantine_protocol::error::user_text;
use tokio::sync::mpsc::UnboundedSender;

use super::file_rows::AttachedFile;

pub(super) const NOT_SUMMARIZED: &str = "Not summarized yet";
pub(super) const REGENERATING: &str = "Regenerating\u{2026}";
pub(super) const SUMMARIZING: &str = "Summarizing\u{2026}";
pub(super) const SUMMARIZE_NOW: &str = "Summarize now";
pub(super) const REGENERATE: &str = "Regenerate";
const FAILED_PREFIX: &str = "Summary failed: ";
const UNREADABLE_PREFIX: &str = "Couldn't read the summary: ";
/// How often a summary being made elsewhere is looked at again.
const POLL_INTERVAL: Duration = Duration::from_millis(250);

/// How a failed summary reads, whether it is the file's state or the last attempt's.
pub(super) fn failure_text(reason: &str) -> String {
    format!("{FAILED_PREFIX}{reason}")
}

/// What the viewer says of the file's summary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum SummaryState {
    /// Condensing is off, or nothing has been read yet: no section.
    Absent,
    NotYet,
    Summarizing,
    Done(String),
    Failed(String),
    /// The settings or the stored row could not be read, for the reason given: nothing is known
    /// of the summary.
    Unreadable(String),
}

impl SummaryState {
    /// The section's text, or `None` while it is absent.
    pub(super) fn text(&self) -> Option<String> {
        match self {
            Self::Absent => None,
            Self::NotYet => Some(NOT_SUMMARIZED.to_owned()),
            Self::Summarizing => Some(SUMMARIZING.to_owned()),
            Self::Done(summary) => Some(summary.clone()),
            Self::Failed(reason) => Some(failure_text(reason)),
            Self::Unreadable(reason) => Some(format!("{UNREADABLE_PREFIX}{reason}")),
        }
    }

    /// The label of the action that asks for a summary: Summarize now while there is no
    /// summary, Regenerate once there is one, and none while one is being made or the state is
    /// unknown. The caller withholds it for a file that is in no Session.
    pub(super) fn action(&self) -> Option<&'static str> {
        match self {
            Self::NotYet | Self::Failed(_) => Some(SUMMARIZE_NOW),
            Self::Done(_) => Some(REGENERATE),
            Self::Absent | Self::Summarizing | Self::Unreadable(_) => None,
        }
    }
}

/// Where a viewed file is held in its Session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Holding {
    /// A stored message's file, whose summary can be asked for.
    Stored,
    /// A pending attachment of the Session's draft. Its summary is read, because a file with the
    /// same text may already be summarized in the Session, but never asked for: nothing is
    /// stored for a file that is not sent.
    Pending,
}

/// A file as its Session's summaries are kept: under the Session, by the hash of its text.
#[derive(Clone)]
pub(super) struct SummaryTarget {
    session_id: String,
    file: FileToSummarize,
    holding: Holding,
}

impl SummaryTarget {
    /// The target of `file`, held as `holding` in session `session_id`, or `None` for a file
    /// with no text.
    pub(super) fn of(session_id: &str, file: &AttachedFile, holding: Holding) -> Option<Self> {
        (!file.text.is_empty()).then(|| Self {
            session_id: session_id.to_owned(),
            file: FileToSummarize::new(file.name.clone(), file.text.to_string()),
            holding,
        })
    }

    /// Whether a summary of the file can be asked for.
    pub(super) fn is_stored(&self) -> bool {
        self.holding == Holding::Stored
    }
}

/// The summarizer a viewer reads with, opened once for as long as it follows a summary, or
/// `None` while condensing is off. Blocks on the settings and the database, so it runs off the
/// UI thread.
fn open_reader(connection: &ChatConnection) -> Result<Option<FileSummarizer>, String> {
    let context = connection
        .read_context()
        .map_err(|error| error_chain(&error))?;
    if !context.summarization.enabled {
        return Ok(None);
    }
    FileSummarizer::open(&context)
        .map(Some)
        .map_err(|error| user_text(&error))
}

/// The state of `target`. A file of a draft with no Session has none.
fn read_state(reader: &FileSummarizer, target: Option<&SummaryTarget>) -> SummaryState {
    let Some(target) = target else {
        return SummaryState::NotYet;
    };
    match reader.progress(&target.session_id, &target.file.content_hash) {
        Ok(SummaryProgress::Absent) => SummaryState::NotYet,
        Ok(SummaryProgress::InProgress) => SummaryState::Summarizing,
        Ok(SummaryProgress::Done(summary)) => SummaryState::Done(summary),
        Ok(SummaryProgress::Failed(reason)) => SummaryState::Failed(reason),
        Err(error) => SummaryState::Unreadable(user_text(&error)),
    }
}

/// Sends the state of `target` to `states`, and again each time it changes while a summary is
/// being made, until it settles or nobody receives the states any more. The settings and the
/// database are opened once.
pub(super) async fn follow(
    connection: ChatConnection,
    target: Option<SummaryTarget>,
    states: UnboundedSender<SummaryState>,
) {
    let opened = tokio::task::spawn_blocking(move || open_reader(&connection)).await;
    let mut reader = match opened {
        Ok(Ok(Some(reader))) => reader,
        Ok(Ok(None)) => {
            states.send(SummaryState::Absent).ok();
            return;
        }
        Ok(Err(reason)) => {
            states.send(SummaryState::Unreadable(reason)).ok();
            return;
        }
        Err(error) => {
            states
                .send(SummaryState::Unreadable(error_chain(&error)))
                .ok();
            return;
        }
    };
    loop {
        let (reading, read_target) = (reader, target.clone());
        let read = tokio::task::spawn_blocking(move || {
            let state = read_state(&reading, read_target.as_ref());
            (reading, state)
        })
        .await;
        let (returned, state) = match read {
            Ok(read) => read,
            Err(error) => {
                states
                    .send(SummaryState::Unreadable(error_chain(&error)))
                    .ok();
                return;
            }
        };
        reader = returned;
        let settled = state != SummaryState::Summarizing;
        if states.send(state).is_err() || settled {
            return;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// What a request for a summary came to.
#[derive(Debug)]
pub(super) enum Requested {
    Made(Regeneration),
    /// Condensing was turned off since the viewer read the summary, so no summary was asked for.
    CondensingOff,
}

/// Asks for a new summary of `target`'s file, unless condensing is now off, and ends once the
/// outcome is stored, or, for a summary that was kept, once the failure is known. Returns the
/// reason when the summary could not be asked for or stored at all.
pub(super) async fn request(
    connection: ChatConnection,
    target: SummaryTarget,
) -> Result<Requested, String> {
    let opened = tokio::task::spawn_blocking(move || {
        let context = connection
            .read_context()
            .map_err(|error| error_chain(&error))?;
        if !context.summarization.enabled {
            return Ok(None);
        }
        FileSummarizer::open(&context)
            .map(Some)
            .map_err(|error| user_text(&error))
    })
    .await
    .map_err(|error| error_chain(&error))??;
    let Some(mut summarizer) = opened else {
        return Ok(Requested::CondensingOff);
    };
    let made = summarizer
        .regenerate(&target.session_id, &target.file)
        .await;
    if made.is_err() {
        summarizer
            .discard_started()
            .await
            .map_err(|discard| user_text(&discard))?;
    }
    made.map(Requested::Made).map_err(|error| user_text(&error))
}
