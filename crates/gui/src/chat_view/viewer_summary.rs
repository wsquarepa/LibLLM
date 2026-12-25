//! The file summary of an attachment as the viewer shows it: how it stands when the viewer opens,
//! followed while it is being made, and the request for a new one. The app crate's
//! [`FileSummarizer`] makes it the way condensing does.

use adamantine_app::chat::ChatConnection;
use adamantine_app::file_summarizer::{FileSummarizer, SummaryProgress};
use adamantine_core::files::{FileSummary, FileToSummarize};
use adamantine_protocol::error::user_text;
use tokio::sync::mpsc::UnboundedSender;

use super::attach::read_context;
use super::file_rows::AttachedFile;

pub(super) const REGENERATING: &str = "Regenerating\u{2026}";
pub(super) const SUMMARIZING: &str = "Summarizing\u{2026}";
pub(super) const SUMMARIZE_NOW: &str = "Summarize now";
pub(super) const REGENERATE: &str = "Regenerate";
const FAILED_PREFIX: &str = "Summary failed: ";
const UNREADABLE_PREFIX: &str = "The summary could not be read: ";

/// How a failed summary reads, whether it is the file's state or the last attempt's.
pub(super) fn failure_text(reason: &str) -> String {
    format!("{FAILED_PREFIX}{reason}")
}

/// What the viewer says of the file's summary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum SummaryState {
    /// Condensing is off, or nothing has been read yet: nothing is said of a summary.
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
    /// What is said of the summary, or `None` while there is nothing to say: absent, or not
    /// summarized yet, where the action alone says so.
    pub(super) fn text(&self) -> Option<String> {
        match self {
            Self::Absent | Self::NotYet => None,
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

/// The summarizer of `connection`'s database, or `None` while condensing is off. Errors with the
/// reason when the settings cannot be read or the database cannot be opened.
async fn summarizer(connection: ChatConnection) -> Result<Option<FileSummarizer>, String> {
    let context = read_context(connection).await?;
    if !context.summarization.enabled {
        return Ok(None);
    }
    FileSummarizer::open(context)
        .await
        .map(Some)
        .map_err(|error| user_text(&error))
}

/// Sends the state of `target` to `states`, and again once a summary being made is over. A file
/// of a draft with no Session, which has no `target`, has no summary.
pub(super) async fn follow(
    connection: ChatConnection,
    target: Option<SummaryTarget>,
    states: UnboundedSender<SummaryState>,
) {
    // A send fails only once the viewer is closed, and then nothing is left to show.
    let summarizer = match summarizer(connection).await {
        Ok(Some(summarizer)) => summarizer,
        Ok(None) => {
            states.send(SummaryState::Absent).ok();
            return;
        }
        Err(reason) => {
            states.send(SummaryState::Unreadable(reason)).ok();
            return;
        }
    };
    let Some(SummaryTarget {
        session_id, file, ..
    }) = target
    else {
        states.send(SummaryState::NotYet).ok();
        return;
    };
    loop {
        let state = match summarizer.progress(&session_id, &file.content_hash).await {
            Ok(SummaryProgress::UnderWay(attempt)) => {
                states.send(SummaryState::Summarizing).ok();
                attempt.ended().await;
                continue;
            }
            Ok(SummaryProgress::Absent) => SummaryState::NotYet,
            Ok(SummaryProgress::Ended(FileSummary::Done(summary))) => SummaryState::Done(summary),
            Ok(SummaryProgress::Ended(FileSummary::Failed(reason))) => SummaryState::Failed(reason),
            Err(error) => SummaryState::Unreadable(user_text(&error)),
        };
        states.send(state).ok();
        return;
    }
}

/// What a request for a summary came to.
#[derive(Debug)]
pub(super) enum Requested {
    /// The attempt ended so, and that is stored, unless it failed and a finished summary is.
    Made(FileSummary),
    /// Condensing was turned off since the viewer read the summary, so no summary was asked for.
    CondensingOff,
}

/// Asks for a new summary of `target`'s file, unless condensing is now off. Errors with the
/// reason when the summary could not be asked for or stored at all.
pub(super) async fn request(
    connection: ChatConnection,
    target: SummaryTarget,
) -> Result<Requested, String> {
    let Some(summarizer) = summarizer(connection).await? else {
        return Ok(Requested::CondensingOff);
    };
    summarizer
        .regenerate(&target.session_id, &target.file)
        .await
        .map(Requested::Made)
        .map_err(|error| user_text(&error))
}
