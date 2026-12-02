//! Pure file-summary types and lookup traits consumed by `Summarizer::format_prompt`.
//!
//! The stateful summarizer lives in `adamantine_app::file_summarizer` because it depends on
//! both the database and the HTTP client.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

/// Error returned when parsing a [`FileSummaryStatus`] from an unrecognized string.
#[derive(Debug, thiserror::Error)]
#[error("unknown file_summaries.status: {0}")]
pub struct ParseFileSummaryStatusError(pub String);

/// Lifecycle of a cached file summary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FileSummaryStatus {
    Pending,
    Done,
    Failed,
}

impl FileSummaryStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Done => "done",
            Self::Failed => "failed",
        }
    }

    pub fn parse(s: &str) -> Result<Self, ParseFileSummaryStatusError> {
        match s {
            "pending" => Ok(Self::Pending),
            "done" => Ok(Self::Done),
            "failed" => Ok(Self::Failed),
            other => Err(ParseFileSummaryStatusError(other.to_owned())),
        }
    }
}

/// Snapshot of one cached file summary as surfaced to consumers.
#[derive(Debug, Clone)]
pub struct FileSummary {
    pub basename: String,
    pub summary: String,
    pub status: FileSummaryStatus,
}

/// A file snapshot's file as the summarizer takes it: everything needed to dedupe and, if
/// necessary, summarise it.
#[derive(Debug, Clone)]
pub struct FileToSummarize {
    pub basename: String,
    pub content_hash: String,
    pub body: String,
}

impl FileToSummarize {
    /// The file named `basename` whose extracted text is `body`, keyed by the hash of that text.
    pub fn new(basename: String, body: String) -> Self {
        Self {
            content_hash: super::content_hash_hex(body.as_bytes()),
            basename,
            body,
        }
    }
}

/// Look up a cached summary by `content_hash`. Implementations carry their
/// own session scope.
pub trait FileSummaryLookup: Send + Sync {
    fn lookup(&self, content_hash: &str) -> Option<FileSummary>;
}

/// `FileSummaryLookup` impl for contexts that have no cache (e.g. tests,
/// or single-run CLI paths). Always returns `None`.
pub struct NullFileSummaryLookup;

impl FileSummaryLookup for NullFileSummaryLookup {
    fn lookup(&self, _content_hash: &str) -> Option<FileSummary> {
        None
    }
}

/// Summaries already read, keyed by content hash.
impl FileSummaryLookup for HashMap<String, FileSummary> {
    fn lookup(&self, content_hash: &str) -> Option<FileSummary> {
        self.get(content_hash).cloned()
    }
}
