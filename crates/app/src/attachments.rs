//! The one way to attach a file: read it, check it, and count it with the server's tokenizer.
//! A file only an estimate could count is refused, so an unchecked file is never attached.

use std::path::Path;

use adamantine_core::files::{ExtractedFile, FileError, extract_file, extract_stdin};
use adamantine_core::text::error_chain;
use adamantine_protocol::tokenizer::TokenCounter;

/// What a single file may be. A file exactly at a limit is accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AttachmentLimits {
    /// The most bytes a file may have on disk.
    pub per_file_bytes: usize,
    /// The most tokens a file's extracted text may count; the turn's context limit.
    pub context_tokens: usize,
}

/// A file accepted as an attachment: the text its file snapshot stores, counted by the server's
/// tokenizer within the context limit. Only [`read_attachment`], [`read_stdin_attachment`] and
/// [`stored_attachment`] make one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attachment {
    basename: String,
    text: String,
    tokens: usize,
}

impl Attachment {
    /// The file's name, which names its file snapshot.
    pub fn basename(&self) -> &str {
        &self.basename
    }

    /// The file's text, or a PDF's extracted text.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The tokens the server's tokenizer counts in [`Self::text`].
    pub fn tokens(&self) -> usize {
        self.tokens
    }

    /// The bytes of the extracted text: what the per-message cap measures
    /// (`adamantine_core::files::check_message_total`).
    pub fn byte_size(&self) -> usize {
        self.text.len()
    }
}

/// Reads the file at `path` as an attachment.
///
/// Refuses it, as a [`FileError`] that names it, for every reason
/// `adamantine_core::files::extract_file` gives, when its text counts more than
/// `limits.context_tokens`, or when `counter` cannot count it with the server's tokenizer,
/// including when the counter only estimates. Blocks on the file and on PDF extraction before
/// it awaits the tokenizer, so a user interface calls it off its UI thread.
pub async fn read_attachment(
    path: &Path,
    limits: AttachmentLimits,
    counter: &TokenCounter,
) -> Result<Attachment, FileError> {
    let extracted = extract_file(path, limits.per_file_bytes)?;
    count(extracted, limits.context_tokens, counter).await
}

/// Reads bytes piped to stdin as an attachment named `stdin`, refused for the same reasons as
/// [`read_attachment`].
pub async fn read_stdin_attachment(
    bytes: Vec<u8>,
    limits: AttachmentLimits,
    counter: &TokenCounter,
) -> Result<Attachment, FileError> {
    let extracted = extract_stdin(&bytes, limits.per_file_bytes)?;
    count(extracted, limits.context_tokens, counter).await
}

/// The attachment a file snapshot stores, named `basename` and holding `text`, as an edit of its
/// message keeps it. Nothing is read from disk: only the stored text is counted again.
///
/// Refused, as a [`FileError`] that names it, when its text counts more than `context_tokens`
/// or when `counter` cannot count it with the server's tokenizer.
pub async fn stored_attachment(
    basename: String,
    text: String,
    context_tokens: usize,
    counter: &TokenCounter,
) -> Result<Attachment, FileError> {
    count(ExtractedFile { basename, text }, context_tokens, counter).await
}

async fn count(
    extracted: ExtractedFile,
    context_tokens: usize,
    counter: &TokenCounter,
) -> Result<Attachment, FileError> {
    let ExtractedFile { basename, text } = extracted;
    let tokens = counter
        .count_by_server(&text)
        .await
        .map_err(|error| FileError::Tokenize {
            name: basename.clone(),
            reason: error_chain(&error),
        })?;
    if tokens > context_tokens {
        return Err(FileError::OverContext {
            name: basename,
            tokens,
            limit: context_tokens,
        });
    }
    Ok(Attachment {
        basename,
        text,
        tokens,
    })
}

#[cfg(test)]
mod tests {
    use adamantine_core::config::Auth;
    use adamantine_protocol::client::ApiClient;
    use adamantine_protocol::tokenizer::{
        HeuristicTokenizer, ServerTokenizeFlavor, ServerTokenizer, TokenizerBackend,
    };
    use tempfile::TempDir;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    const LIMITS: AttachmentLimits = AttachmentLimits {
        per_file_bytes: 100,
        context_tokens: 4,
    };

    /// A counter on a server whose tokenizer answers every text with `response`.
    async fn server_counter(response: ResponseTemplate) -> (MockServer, TokenCounter) {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/tokenize"))
            .respond_with(response)
            .mount(&server)
            .await;
        let client = ApiClient::new(&format!("{}/v1", server.uri()), false, Auth::None);
        let counter = TokenCounter::new_with_backend(TokenizerBackend::Server(
            ServerTokenizer::new(client, ServerTokenizeFlavor::LlamaCpp),
        ));
        (server, counter)
    }

    fn tokens(count: usize) -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_json(serde_json::json!({ "tokens": vec![0; count] }))
    }

    fn notes(dir: &TempDir) -> std::path::PathBuf {
        let path = dir.path().join("notes.md");
        std::fs::write(&path, "the notes").unwrap();
        path
    }

    #[tokio::test]
    async fn a_file_counted_by_the_server_within_the_context_is_attached_with_its_count() {
        let dir = TempDir::new().unwrap();
        let (_server, counter) = server_counter(tokens(4)).await;

        let attachment = read_attachment(&notes(&dir), LIMITS, &counter)
            .await
            .unwrap();

        assert_eq!(attachment.basename(), "notes.md");
        assert_eq!(attachment.text(), "the notes");
        assert_eq!(attachment.byte_size(), 9);
        assert_eq!(attachment.tokens(), 4);
    }

    #[tokio::test]
    async fn a_file_whose_text_alone_is_over_the_context_limit_is_refused_with_its_count() {
        let dir = TempDir::new().unwrap();
        let (_server, counter) = server_counter(tokens(5)).await;

        let error = read_attachment(&notes(&dir), LIMITS, &counter)
            .await
            .unwrap_err();

        assert_eq!(
            error.to_string(),
            "notes.md is 5 tokens; the context limit is 4"
        );
    }

    #[tokio::test]
    async fn a_counter_that_only_estimates_refuses_the_file_and_piped_stdin() {
        let dir = TempDir::new().unwrap();
        let estimating = TokenCounter::new_with_backend(TokenizerBackend::Heuristic(
            HeuristicTokenizer::standard(),
        ));

        let file = read_attachment(&notes(&dir), LIMITS, &estimating)
            .await
            .unwrap_err();
        let stdin = read_stdin_attachment(b"piped".to_vec(), LIMITS, &estimating)
            .await
            .unwrap_err();

        assert_eq!(
            file.to_string(),
            "notes.md can't be tokenized: the server tokenizer is unavailable"
        );
        assert_eq!(
            stdin.to_string(),
            "stdin can't be tokenized: the server tokenizer is unavailable"
        );
    }

    #[tokio::test]
    async fn a_tokenizer_failure_refuses_the_file_with_its_reason() {
        let dir = TempDir::new().unwrap();
        let (_server, counter) = server_counter(ResponseTemplate::new(500)).await;

        let error = read_attachment(&notes(&dir), LIMITS, &counter)
            .await
            .unwrap_err();

        assert_eq!(
            error.to_string(),
            "notes.md can't be tokenized: API returned 500"
        );
    }

    #[tokio::test]
    async fn a_file_refused_before_counting_is_never_sent_to_the_tokenizer() {
        let dir = TempDir::new().unwrap();
        let (server, counter) = server_counter(tokens(1)).await;

        let error = read_attachment(&dir.path().join("nope.md"), LIMITS, &counter)
            .await
            .unwrap_err();

        assert_eq!(error.to_string(), "nope.md not found");
        assert_eq!(server.received_requests().await.unwrap().len(), 0);
    }
}
