//! The file summary of an attachment as the viewer shows it: the state of the file's row in the
//! `file_summaries` table, read when the viewer opens and followed while a summary is being made,
//! and the request for a new one. Only the row is read and written; the request itself is the
//! app crate's [`FileSummarizer`], which makes the summary the way condensing does.

use std::time::Duration;

use adamantine_app::chat::ChatConnection;
use adamantine_app::file_summarizer::FileSummarizer;
use adamantine_core::files::{FileSummaryStatus, FileToSummarize};
use adamantine_core::text::error_chain;
use adamantine_protocol::error::user_text;
use tokio::sync::mpsc::UnboundedSender;

use super::file_rows::AttachedFile;

pub(super) const NOT_SUMMARIZED: &str = "Not summarized yet";
pub(super) const SUMMARIZING: &str = "Summarizing\u{2026}";
pub(super) const SUMMARIZE_NOW: &str = "Summarize now";
pub(super) const REGENERATE: &str = "Regenerate";
const FAILED_PREFIX: &str = "Summary failed: ";
/// How often a summary being made elsewhere is looked at again.
const POLL_INTERVAL: Duration = Duration::from_millis(250);

/// What the viewer says of the file's summary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum SummaryState {
    /// Condensing is off, or nothing has been read yet: no section.
    Absent,
    NotYet,
    Summarizing,
    Done(String),
    Failed(String),
}

impl SummaryState {
    /// The section's text, or `None` while it is absent.
    pub(super) fn text(&self) -> Option<String> {
        match self {
            Self::Absent => None,
            Self::NotYet => Some(NOT_SUMMARIZED.to_owned()),
            Self::Summarizing => Some(SUMMARIZING.to_owned()),
            Self::Done(summary) => Some(summary.clone()),
            Self::Failed(reason) => Some(format!("{FAILED_PREFIX}{reason}")),
        }
    }

    /// The label of the action that asks for a summary: Summarize now while there is no
    /// summary, Regenerate once there is one, and none while one is being made. The caller
    /// withholds it for a file that is in no Session.
    pub(super) fn action(&self) -> Option<&'static str> {
        match self {
            Self::NotYet | Self::Failed(_) => Some(SUMMARIZE_NOW),
            Self::Done(_) => Some(REGENERATE),
            Self::Absent | Self::Summarizing => None,
        }
    }
}

/// The file of a stored message, whose summary is kept under its Session. A file that is still
/// only a pending attachment has no target: it is in no Session yet, so nothing can be stored
/// for it.
#[derive(Clone)]
pub(super) struct SummaryTarget {
    session_id: String,
    file: FileToSummarize,
}

impl SummaryTarget {
    /// The target of `file` in session `session_id`, or `None` for a file with no text.
    pub(super) fn of(session_id: &str, file: &AttachedFile) -> Option<Self> {
        (!file.text.is_empty()).then(|| Self {
            session_id: session_id.to_owned(),
            file: FileToSummarize::new(file.name.clone(), file.text.to_string()),
        })
    }
}

/// The state of `target` under the settings `connection` reads now. Blocks on the settings and
/// the database, so it runs off the UI thread.
fn read_state(connection: &ChatConnection, target: Option<&SummaryTarget>) -> SummaryState {
    let context = match connection.read_context() {
        Ok(context) => context,
        Err(error) => return SummaryState::Failed(error_chain(&error)),
    };
    if !context.summarization.enabled {
        return SummaryState::Absent;
    }
    let Some(target) = target else {
        return SummaryState::NotYet;
    };
    let stored = FileSummarizer::open(&context)
        .and_then(|summarizer| summarizer.stored(&target.session_id, &target.file.content_hash));
    match stored {
        Ok(None) => SummaryState::NotYet,
        Ok(Some(row)) => match row.status {
            FileSummaryStatus::Pending => SummaryState::Summarizing,
            FileSummaryStatus::Done => SummaryState::Done(row.summary),
            FileSummaryStatus::Failed => SummaryState::Failed(row.summary),
        },
        Err(error) => SummaryState::Failed(user_text(&error)),
    }
}

/// Sends the state of `target` to `states`, and again each time it changes while a summary is
/// being made, until it settles or nobody receives the states any more.
pub(super) async fn follow(
    connection: ChatConnection,
    target: Option<SummaryTarget>,
    states: UnboundedSender<SummaryState>,
) {
    loop {
        let (reading, read) = (connection.clone(), target.clone());
        let state =
            match tokio::task::spawn_blocking(move || read_state(&reading, read.as_ref())).await {
                Ok(state) => state,
                Err(error) => SummaryState::Failed(error_chain(&error)),
            };
        let settled = state != SummaryState::Summarizing;
        if states.send(state).is_err() || settled {
            return;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Makes a new summary of `target`'s file, replacing the one it has, and ends once it is stored.
/// A request that fails is stored as the file's failure, so it is read back like any other.
/// Returns the reason when the summary could not be asked for or stored at all.
pub(super) async fn request(
    connection: ChatConnection,
    target: SummaryTarget,
) -> Result<(), String> {
    let context = connection
        .read_context()
        .map_err(|error| error_chain(&error))?;
    let mut summarizer = FileSummarizer::open(&context).map_err(|error| user_text(&error))?;
    let made = summarizer
        .regenerate(&target.session_id, &target.file)
        .await;
    if let Err(error) = made {
        summarizer
            .discard_started()
            .map_err(|discard| user_text(&discard))?;
        return Err(user_text(&error));
    }
    Ok(())
}
