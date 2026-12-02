//! File summaries (ADR-0031): the short summary that stands in for a file snapshot's file inside
//! a condensing request. One is made only when condensing needs it, or when the user asks for it,
//! and is stored per Session under the content hash of the file's text, so identical content is
//! summarized once. A row is `pending` while its summary is made, then `done` with the summary or
//! `failed` with the reason in place of it.

use std::collections::HashMap;
use std::time::Duration;

use thiserror::Error;

use adamantine_core::files::{FileSummary, FileSummaryStatus, FileToSummarize};
use adamantine_core::sampling::SamplingParams;
use adamantine_core::text::error_chain;
use adamantine_protocol::client::ApiClient;
use adamantine_protocol::error::{ApiError, user_text};
use adamantine_protocol::redact::redact_error_text;
use adamantine_protocol::summarize::SAFETY_PAD;
use adamantine_protocol::tokenizer::TokenCounter;
use adamantine_storage::DbError;
use adamantine_storage::db::Database;

use crate::chat::ChatContext;

/// The reason a file whose summary request would not fit the context is failed with.
pub const TOO_LARGE_TO_SUMMARIZE: &str = "Too large to summarize";
const EMPTY_SUMMARY: &str = "The summary came back empty";
const SUMMARY_STOP_TOKENS: &[&str] = &["\nUser:", "\nAssistant:", "\nSystem:"];
/// The most tokens a file summary may take: the request's `max_tokens`.
const MAX_FILE_SUMMARY_TOKENS: usize = 512;
const SUMMARY_TEMPERATURE: f64 = 0.3;
const SUMMARY_API_RETRIES: u32 = 2;
/// How long one summary request may take, and how long condensing waits on one file.
const PER_FILE_TIMEOUT: Duration = Duration::from_secs(60);
const PENDING_POLL_INTERVAL: Duration = Duration::from_millis(100);

#[derive(Debug, Error)]
pub enum FileSummaryError {
    #[error("the file summaries could not be read or stored")]
    Storage(#[source] DbError),
    #[error("summary request to {url} failed on attempt {attempt}")]
    Request {
        url: String,
        attempt: u32,
        #[source]
        source: ApiError,
    },
    #[error("summary request to {url} timed out after {timeout:?} on attempt {attempt}")]
    Timeout {
        url: String,
        attempt: u32,
        timeout: Duration,
        #[source]
        source: tokio::time::error::Elapsed,
    },
    #[error("the summary request for {basename} could not be counted")]
    Count {
        basename: String,
        #[source]
        source: ApiError,
    },
}

pub type Result<T> = std::result::Result<T, FileSummaryError>;

/// Makes and reads the file summaries of one data directory, through its own database
/// connection, for the length of one condensing or one request from the user. Its methods that
/// await take `&mut self`, since the connection may not be shared between threads.
pub struct FileSummarizer {
    db: Database,
    client: ApiClient,
    prompt: String,
    context_limit: usize,
    token_counter: TokenCounter,
    per_file_timeout: Duration,
    poll_interval: Duration,
    /// The rows this summarizer marked `pending` and has not resolved, as session id and content
    /// hash.
    started: Vec<(String, String)>,
}

impl FileSummarizer {
    /// Opens a summarizer on `ctx`'s database. Its requests go to the summarization URL, or the
    /// main one when that is unset, with the main authentication and `[files] summary_prompt`.
    ///
    /// Errors with [`FileSummaryError::Storage`] when the database cannot be opened.
    pub fn open(ctx: &ChatContext) -> Result<Self> {
        let db = Database::open_current(&ctx.database_path, ctx.database_key.as_ref())
            .map_err(FileSummaryError::Storage)?;
        Ok(Self {
            db,
            client: ctx.summarization_client(),
            prompt: ctx.files.summary_prompt.clone(),
            context_limit: ctx.context_limit,
            token_counter: ctx.token_counter.clone(),
            per_file_timeout: PER_FILE_TIMEOUT,
            poll_interval: PENDING_POLL_INTERVAL,
            started: Vec::new(),
        })
    }

    /// The stored summary of `content_hash` in `session_id`, in whatever state it is, or `None`
    /// when it has none. Errors with [`FileSummaryError::Storage`] when it cannot be read.
    pub fn stored(&self, session_id: &str, content_hash: &str) -> Result<Option<FileSummary>> {
        let row = self
            .db
            .file_summary(session_id, content_hash)
            .map_err(FileSummaryError::Storage)?;
        Ok(row.map(|row| FileSummary {
            basename: row.basename,
            summary: row.summary,
            status: row.status,
        }))
    }

    /// Summarizes `file` in `session_id` when it has no stored summary yet, and stores the
    /// outcome: `done` with the summary, or `failed` with the reason when the request would not
    /// fit the context limit less the reply cap and a safety pad ([`TOO_LARGE_TO_SUMMARIZE`]),
    /// failed after two retries, or returned only whitespace. A file that has a stored summary,
    /// in any state, is left as it is. Read the outcome with [`Self::stored`].
    ///
    /// Dropped before it finishes, it leaves the row `pending` until [`Self::discard_started`]
    /// deletes it. Errors with [`FileSummaryError::Storage`] when the row cannot be written.
    pub async fn summarize(&mut self, session_id: &str, file: &FileToSummarize) -> Result<()> {
        let inserted = self
            .db
            .insert_pending_file_summary(session_id, &file.content_hash, &file.basename)
            .map_err(FileSummaryError::Storage)?;
        if !inserted {
            return Ok(());
        }
        self.started
            .push((session_id.to_owned(), file.content_hash.clone()));
        tracing::info!(
            session_id,
            content_hash = %file.content_hash,
            body_bytes = file.body.len(),
            "files.summary.start"
        );
        let outcome = match self.request(file).await {
            Ok(summary) if summary.is_empty() => Err(EMPTY_SUMMARY.to_owned()),
            outcome => outcome,
        };
        self.resolve(session_id, &file.content_hash, outcome)
    }

    /// Replaces the stored summary of `file` in `session_id` with a new one, for the user's
    /// Summarize now on a failed summary and Regenerate on a done one: the settled row is
    /// deleted, then the file is summarized as [`Self::summarize`] does. A row that is `pending`,
    /// made by someone else, is left as it is. Errors with [`FileSummaryError::Storage`] when a
    /// row cannot be deleted or written.
    pub async fn regenerate(&mut self, session_id: &str, file: &FileToSummarize) -> Result<()> {
        self.db
            .delete_settled_file_summary(session_id, &file.content_hash)
            .map_err(FileSummaryError::Storage)?;
        self.summarize(session_id, file).await
    }

    /// Makes sure each of `files` has a `done` or `failed` summary in `session_id`, and returns
    /// those summaries by content hash. A missing one is summarized as [`Self::summarize`] does,
    /// and a `pending` one, made elsewhere, is waited on. A file still `pending` after 60 seconds
    /// is failed. Files are taken one at a time, and identical content once.
    ///
    /// Errors with [`FileSummaryError::Storage`] when a row cannot be read or written.
    pub async fn ensure_ready(
        &mut self,
        session_id: &str,
        files: &[FileToSummarize],
    ) -> Result<HashMap<String, FileSummary>> {
        let mut ready = HashMap::new();
        for file in files {
            if ready.contains_key(&file.content_hash) {
                continue;
            }
            let stored = self.stored(session_id, &file.content_hash)?;
            let timeout = self.per_file_timeout;
            let waited = match stored {
                Some(ref summary) if summary.status != FileSummaryStatus::Pending => Ok(Ok(())),
                Some(_) => {
                    let wait = self.wait_while_pending(session_id, &file.content_hash);
                    tokio::time::timeout(timeout, wait).await
                }
                None => tokio::time::timeout(timeout, self.summarize(session_id, file)).await,
            };
            match waited {
                Ok(result) => result?,
                Err(_) => {
                    tracing::warn!(
                        result = "timeout",
                        session_id,
                        content_hash = %file.content_hash,
                        "files.summary.ensure_ready"
                    );
                    let reason = format!("No summary after {timeout:?}");
                    self.resolve(session_id, &file.content_hash, Err(reason))?;
                }
            }
            if let Some(summary) = self.stored(session_id, &file.content_hash)? {
                ready.insert(file.content_hash.clone(), summary);
            }
        }
        Ok(ready)
    }

    /// Deletes the rows this summarizer marked `pending` and has not resolved, so that a
    /// cancelled summary is retried next time rather than failed. Errors with
    /// [`FileSummaryError::Storage`] when a row cannot be deleted.
    pub fn discard_started(&mut self) -> Result<()> {
        for (session_id, content_hash) in std::mem::take(&mut self.started) {
            self.db
                .delete_pending_file_summary(&session_id, &content_hash)
                .map_err(FileSummaryError::Storage)?;
            tracing::info!(session_id, content_hash, "files.summary.discarded");
        }
        Ok(())
    }

    async fn wait_while_pending(&mut self, session_id: &str, content_hash: &str) -> Result<()> {
        loop {
            let stored = self.stored(session_id, content_hash)?;
            if stored.is_none_or(|summary| summary.status != FileSummaryStatus::Pending) {
                return Ok(());
            }
            tokio::time::sleep(self.poll_interval).await;
        }
    }

    /// The summary of `file`, or the reason there is none.
    async fn request(&mut self, file: &FileToSummarize) -> std::result::Result<String, String> {
        let prompt = summary_prompt(&self.prompt, &file.body);
        let tokens = self
            .token_counter
            .count_authoritative(&prompt)
            .await
            .map_err(|source| {
                user_text(&FileSummaryError::Count {
                    basename: file.basename.clone(),
                    source,
                })
            })?;
        let budget = self
            .context_limit
            .saturating_sub(MAX_FILE_SUMMARY_TOKENS + SAFETY_PAD);
        if tokens > budget {
            tracing::info!(
                basename = %file.basename,
                tokens,
                budget,
                "files.summary.too_large"
            );
            return Err(TOO_LARGE_TO_SUMMARIZE.to_owned());
        }
        run_summary_task(&self.client, &prompt, self.per_file_timeout)
            .await
            .map_err(|error| {
                tracing::warn!(error = %error_chain(&error), "files.summary.api");
                user_text(&error)
            })
    }

    /// Stores `outcome` for the row: `done` with the summary, or `failed` with the reason.
    fn resolve(
        &mut self,
        session_id: &str,
        content_hash: &str,
        outcome: std::result::Result<String, String>,
    ) -> Result<()> {
        let stored = match &outcome {
            Ok(summary) => self
                .db
                .set_file_summary_done(session_id, content_hash, summary),
            Err(reason) => self
                .db
                .set_file_summary_failed(session_id, content_hash, reason),
        };
        stored.map_err(FileSummaryError::Storage)?;
        self.started.retain(|(session, hash)| {
            (session.as_str(), hash.as_str()) != (session_id, content_hash)
        });
        tracing::info!(
            session_id,
            content_hash,
            done = outcome.is_ok(),
            "files.summary.resolved"
        );
        Ok(())
    }
}

fn summary_prompt(instruction: &str, body: &str) -> String {
    format!("--- FILE ---\n{body}\n--- END FILE ---\n\n{instruction}\n\nSummary:")
}

/// The trimmed text the server completes `prompt` with, retried twice, each attempt given
/// `per_call_timeout`. Errors with the last attempt's [`FileSummaryError::Request`] or
/// [`FileSummaryError::Timeout`].
async fn run_summary_task(
    client: &ApiClient,
    prompt: &str,
    per_call_timeout: Duration,
) -> Result<String> {
    let sampling = SamplingParams {
        temperature: SUMMARY_TEMPERATURE,
        max_tokens: MAX_FILE_SUMMARY_TOKENS as i64,
        ..SamplingParams::default()
    };

    let mut attempt = 1;
    loop {
        let call = client.complete(prompt, SUMMARY_STOP_TOKENS, &sampling);
        let error = match tokio::time::timeout(per_call_timeout, call).await {
            Ok(Ok(text)) => return Ok(text.trim().to_owned()),
            Ok(Err(source)) => FileSummaryError::Request {
                url: redact_error_text(&client.completions_url()),
                attempt,
                source,
            },
            Err(source) => FileSummaryError::Timeout {
                url: redact_error_text(&client.completions_url()),
                attempt,
                timeout: per_call_timeout,
                source,
            },
        };
        if attempt > SUMMARY_API_RETRIES {
            return Err(error);
        }
        tracing::warn!(result = "retry", attempt, error = %error_chain(&error), "files.summary.api");
        attempt += 1;
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use adamantine_core::config::Auth;

    use super::*;
    use crate::chat::tests::{Store, api_url, context, store};

    const SHORT_TIMEOUT: Duration = Duration::from_millis(200);

    fn notes() -> FileToSummarize {
        FileToSummarize {
            basename: "notes.md".to_owned(),
            content_hash: "notes-hash".to_owned(),
            body: "the notes".to_owned(),
        }
    }

    /// A summarizer of `store` against `server` that waits [`SHORT_TIMEOUT`] per file.
    fn summarizer(store: &Store, server: &MockServer) -> FileSummarizer {
        let mut summarizer =
            FileSummarizer::open(&context(store, &api_url(server))).expect("summarizer opens");
        summarizer.per_file_timeout = SHORT_TIMEOUT;
        summarizer.poll_interval = Duration::from_millis(10);
        summarizer
    }

    fn stored(store: &Store) -> Option<(FileSummaryStatus, String)> {
        store
            .reader
            .file_summary(&store.session_id, &notes().content_hash)
            .expect("the row is read")
            .map(|row| (row.status, row.summary))
    }

    #[tokio::test]
    async fn exhausted_retries_return_the_last_api_error() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/completions"))
            .respond_with(ResponseTemplate::new(503).set_body_string("try again"))
            .up_to_n_times(2)
            .with_priority(1)
            .expect(2)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/completions"))
            .respond_with(ResponseTemplate::new(429).set_body_string("rate limit"))
            .expect(1)
            .mount(&server)
            .await;
        let client = ApiClient::new(&server.uri(), false, Auth::None);

        let error = run_summary_task(&client, "a file", Duration::from_secs(5))
            .await
            .unwrap_err();

        assert_eq!(
            error_chain(&error),
            format!(
                "summary request to {}/completions failed on attempt 3: API returned 429",
                server.uri()
            )
        );
        let FileSummaryError::Request {
            url,
            attempt: 3,
            source: ApiError::HttpStatus { status: 429, body },
        } = error
        else {
            panic!("expected the third request's HTTP error, got {error:?}");
        };
        assert_eq!(url, format!("{}/completions", server.uri()));
        assert_eq!(body, "rate limit");
    }

    #[tokio::test]
    async fn a_file_pending_elsewhere_past_the_per_file_timeout_is_failed() {
        let store = store();
        let server = MockServer::start().await;
        store
            .reader
            .insert_pending_file_summary(&store.session_id, &notes().content_hash, "notes.md")
            .expect("the row is stored");
        let mut summarizer = summarizer(&store, &server);

        let ready = summarizer
            .ensure_ready(&store.session_id, &[notes()])
            .await
            .expect("the summaries are read");

        let failed = (
            FileSummaryStatus::Failed,
            "No summary after 200ms".to_owned(),
        );
        assert_eq!(stored(&store), Some(failed));
        assert_eq!(
            ready[&notes().content_hash].status,
            FileSummaryStatus::Failed
        );
        assert!(
            server
                .received_requests()
                .await
                .unwrap_or_default()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn a_summary_still_unanswered_past_the_per_file_timeout_is_failed() {
        let store = store();
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({ "choices": [{ "text": "late" }] }))
                    .set_delay(Duration::from_secs(5)),
            )
            .mount(&server)
            .await;
        let mut summarizer = summarizer(&store, &server);

        summarizer
            .ensure_ready(&store.session_id, &[notes()])
            .await
            .expect("the summaries are read");
        summarizer
            .discard_started()
            .expect("nothing is left to discard");

        let failed = (
            FileSummaryStatus::Failed,
            "No summary after 200ms".to_owned(),
        );
        assert_eq!(stored(&store), Some(failed));
    }

    #[tokio::test]
    async fn discarding_deletes_the_rows_a_dropped_summary_left_pending() {
        let store = store();
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(5)))
            .mount(&server)
            .await;
        let mut summarizer = summarizer(&store, &server);
        let file = notes();
        let summarize = summarizer.summarize(&store.session_id, &file);
        tokio::time::timeout(Duration::from_millis(100), summarize)
            .await
            .expect_err("the summary is still being made");
        assert_eq!(
            stored(&store).map(|(status, _)| status),
            Some(FileSummaryStatus::Pending)
        );

        summarizer.discard_started().expect("the row is deleted");

        assert_eq!(stored(&store), None);
    }

    #[tokio::test]
    async fn regenerating_replaces_a_failed_summary_with_a_new_one() {
        let store = store();
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({ "choices": [{ "text": " new " }] })),
            )
            .mount(&server)
            .await;
        let file = notes();
        let reader = &store.reader;
        reader
            .insert_pending_file_summary(&store.session_id, &file.content_hash, "notes.md")
            .expect("the row is stored");
        reader
            .set_file_summary_failed(&store.session_id, &file.content_hash, "old reason")
            .expect("the row is failed");
        let mut summarizer = summarizer(&store, &server);

        summarizer
            .regenerate(&store.session_id, &file)
            .await
            .expect("the summary is made");

        assert_eq!(
            stored(&store),
            Some((FileSummaryStatus::Done, "new".to_owned()))
        );
    }

    #[tokio::test]
    async fn regenerating_leaves_a_summary_pending_elsewhere_and_discarding_never_deletes_it() {
        let store = store();
        let server = MockServer::start().await;
        store
            .reader
            .insert_pending_file_summary(&store.session_id, &notes().content_hash, "notes.md")
            .expect("the row is stored");
        let mut summarizer = summarizer(&store, &server);

        summarizer
            .regenerate(&store.session_id, &notes())
            .await
            .expect("the summary is left alone");
        summarizer.discard_started().expect("nothing is discarded");

        assert_eq!(
            stored(&store).map(|(status, _)| status),
            Some(FileSummaryStatus::Pending)
        );
        assert!(
            server
                .received_requests()
                .await
                .unwrap_or_default()
                .is_empty()
        );
    }
}
