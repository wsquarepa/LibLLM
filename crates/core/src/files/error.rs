//! Why a file is refused as an attachment. Each message is shown to the user as it is, so it
//! names the file by its basename.

use crate::text::format_size;

/// A refused attachment. The `Display` of each variant is the user-facing refusal.
#[derive(Debug, thiserror::Error)]
pub enum FileError {
    /// The path names nothing, or a directory.
    #[error("{name} not found")]
    NotFound { name: String },
    #[error("{name} can't be read: {error}")]
    Unreadable { name: String, error: std::io::Error },
    #[error("{name} is {}; the limit per file is {}", format_size(*.size), format_size(*.cap as u64))]
    TooLarge { name: String, size: u64, cap: usize },
    /// The extracted text of a message's attachments together is over the per-message cap.
    #[error("Attachments would total {}; the limit per message is {}", format_size(*.total as u64), format_size(*.cap as u64))]
    MessageTooLarge { total: usize, cap: usize },
    /// Neither UTF-8 text nor a PDF that text can be extracted from, which includes a malformed
    /// PDF.
    #[error("{name} isn't text or a PDF")]
    Unsupported { name: String },
    #[error("{name} is a PDF with no text layer (scanned?)")]
    PdfNoText { name: String },
    /// The text has a line equal to one of its own snapshot delimiters, so it could pose as the
    /// end of its snapshot or as another attachment.
    #[error(
        "{name} contains a line reserved for attachment delimiters and was refused to prevent prompt injection"
    )]
    DelimiterCollision { name: String },
    #[error("{name} is {tokens} tokens; the context limit is {limit}")]
    OverContext {
        name: String,
        tokens: usize,
        limit: usize,
    },
    /// The text could not be counted; `reason` is the counter's error chain.
    #[error("{name} can't be tokenized: {reason}")]
    Tokenize { name: String, reason: String },
}
