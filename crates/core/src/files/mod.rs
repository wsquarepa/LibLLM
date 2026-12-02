//! File attachments: reading one file as an attachment or refusing it, the snapshot
//! `Role::System` messages that store attachments above their user message (ADR-0030), and the
//! `@<path>` tokens that name files in an `admc` message.

use xxhash_rust::xxh3::xxh3_128;

mod attach;
mod classify;
mod error;
mod parse;
mod rewrite;
mod snapshot;
mod summary;

pub use attach::{ExtractedFile, STDIN_NAME, check_message_total, extract_file, extract_stdin};
pub use error::FileError;
pub use parse::{FileReference, expand_path, file_reference_ranges};
pub use rewrite::rewrite_user_message;
pub use snapshot::{build_snapshot_body, is_snapshot, snapshot_basename, snapshot_inner_text};
pub use summary::{
    FileSummary, FileSummaryLookup, FileSummaryStatus, FileToSummarize, NullFileSummaryLookup,
    ParseFileSummaryStatusError,
};

/// Content-addressed hash of `bytes`, rendered as lowercase hex.
///
/// Backed by xxh3-128; not a cryptographic primitive. Used as a dedup key
/// for session-scoped SQLite rows in the `file_summaries` table.
pub fn content_hash_hex(bytes: &[u8]) -> String {
    format!("{:032x}", xxh3_128(bytes))
}

/// Extract `FileToSummarize` inputs from the file snapshots in `messages`, as [`is_snapshot`]
/// recognises them, in order. Other messages, and file snapshots with no text, are skipped.
pub fn files_to_summarize_from_messages(
    messages: &[crate::session::Message],
) -> Vec<summary::FileToSummarize> {
    messages
        .iter()
        .filter(|m| m.role == crate::session::Role::System && snapshot::is_snapshot(&m.content))
        .filter_map(|m| {
            let basename = snapshot::snapshot_basename(&m.content)?;
            let inner = snapshot::snapshot_inner_text(&m.content).to_owned();
            if inner.is_empty() {
                return None;
            }
            let content_hash = content_hash_hex(inner.as_bytes());
            Some(summary::FileToSummarize {
                basename,
                content_hash,
                body: inner,
            })
        })
        .collect()
}

#[cfg(test)]
mod files_to_summarize_tests {
    use super::*;
    use crate::session::{Message, Role};

    #[test]
    fn extracts_one_per_snapshot_message() {
        let body_a = snapshot::build_snapshot_body("a.md", "alpha");
        let body_b = snapshot::build_snapshot_body("b.md", "beta");
        let msgs = [
            Message::new(Role::User, "hi".to_owned()),
            Message::new(Role::System, body_a.clone()),
            Message::new(Role::System, body_b.clone()),
        ];
        let out = files_to_summarize_from_messages(&msgs);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].basename, "a.md");
        assert_eq!(out[0].body, "alpha");
        assert_eq!(out[1].basename, "b.md");
        assert_eq!(out[1].body, "beta");
    }

    #[test]
    fn skips_freeform_system_messages() {
        let msgs = [Message::new(Role::System, "You are helpful.".to_owned())];
        assert!(files_to_summarize_from_messages(&msgs).is_empty());
    }

    #[test]
    fn skips_empty_snapshot_body() {
        let body = snapshot::build_snapshot_body("empty.md", "");
        let msgs = [Message::new(Role::System, body)];
        assert!(files_to_summarize_from_messages(&msgs).is_empty());
    }
}

#[cfg(test)]
mod mod_tests {
    use super::*;

    #[test]
    fn content_hash_hex_pins_persisted_digest() {
        assert_eq!(
            content_hash_hex(b"hello world"),
            "df8d09e93f874900a99b8775cc15b6c7"
        );
        assert_eq!(content_hash_hex(b""), "99aa06d3014798d86001c324468d497f");
    }

    #[test]
    fn content_hash_hex_differs_for_different_bytes() {
        let h1 = content_hash_hex(b"hello world");
        let h2 = content_hash_hex(b"hello worlD");
        assert_ne!(h1, h2);
    }

    #[test]
    fn content_hash_hex_is_lowercase_hex_32_chars() {
        let h = content_hash_hex(b"anything");
        assert_eq!(h.len(), 32);
        assert!(h.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')));
    }
}
