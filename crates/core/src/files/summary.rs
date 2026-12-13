//! A file summary, and the file it is made of.
//!
//! The summarizer lives in `adamantine_app::file_summarizer` because it depends on both the
//! database and the HTTP client.

/// How the last attempt at summarizing a file ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileSummary {
    /// With this summary.
    Done(String),
    /// With none, for this reason, as the user reads it.
    Failed(String),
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
