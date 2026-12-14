//! Why a file is refused as an attachment. Each message is shown to the user as it is, so it
//! names the file by its basename.

use crate::text::format_size;

/// A refused attachment. The `Display` of each variant is the user-facing refusal.
#[derive(Debug, thiserror::Error)]
pub enum FileError {
    /// The path names nothing, or a directory.
    #[error("{name} not found")]
    NotFound { name: String },
    #[error("{name} cannot be read: {error}")]
    Unreadable { name: String, error: std::io::Error },
    #[error("{name} is {}; the limit per file is {}", size_beside(*.size, *.cap as u64), size_beside(*.cap as u64, *.size))]
    TooLarge { name: String, size: u64, cap: usize },
    /// The extracted text of a message's attachments together is over the per-message cap.
    #[error("Attachments would total {}; the limit per message is {}", size_beside(*.total as u64, *.cap as u64), size_beside(*.cap as u64, *.total as u64))]
    MessageTooLarge { total: usize, cap: usize },
    /// Neither UTF-8 text nor a PDF that text can be extracted from, which includes a malformed
    /// PDF.
    #[error("{name} is not text or a PDF")]
    Unsupported { name: String },
    #[error("{name} is a PDF with no text layer (scanned?)")]
    PdfNoText { name: String },
    /// The text has a line equal to one of its own snapshot delimiters, so it could pose as the
    /// end of its snapshot or as another attachment.
    #[error(
        "{name} has a line that this app uses to mark where an attachment starts or \
         ends; remove that line to attach it"
    )]
    DelimiterCollision { name: String },
    #[error("{name} is {tokens} tokens; the context limit is {limit}")]
    OverContext {
        name: String,
        tokens: usize,
        limit: usize,
    },
    /// The text could not be counted; `reason` is the counter's error chain.
    #[error("The tokens of {name} cannot be counted: {reason}")]
    Tokenize { name: String, reason: String },
}

/// `bytes` as [`format_size`] writes it, or in exact bytes when `other` would read the same, so
/// a size never reads as equal to the limit it is over.
fn size_beside(bytes: u64, other: u64) -> String {
    let shown = format_size(bytes);
    if bytes != other && shown == format_size(other) {
        format!("{bytes} B")
    } else {
        shown
    }
}

#[cfg(test)]
mod tests {
    use super::FileError;

    #[test]
    fn a_size_just_over_its_limit_reads_in_exact_bytes() {
        let refused = FileError::TooLarge {
            name: "big.md".to_owned(),
            size: 512 * 1024 + 1,
            cap: 512 * 1024,
        };
        assert_eq!(
            refused.to_string(),
            "big.md is 524289 B; the limit per file is 524288 B"
        );
        let total = FileError::MessageTooLarge {
            total: 4 * 1024 * 1024 + 7,
            cap: 4 * 1024 * 1024,
        };
        assert_eq!(
            total.to_string(),
            "Attachments would total 4194311 B; the limit per message is 4194304 B"
        );
    }

    #[test]
    fn sizes_that_read_apart_keep_their_rounded_form() {
        let refused = FileError::TooLarge {
            name: "big.md".to_owned(),
            size: 600 * 1024,
            cap: 512 * 1024,
        };
        assert_eq!(
            refused.to_string(),
            "big.md is 600.0 KB; the limit per file is 512.0 KB"
        );
    }
}
