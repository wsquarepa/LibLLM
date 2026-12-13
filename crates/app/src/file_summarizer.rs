//! File summaries (ADR-0031): the short summary that stands in for a file snapshot's file inside
//! a condensing request. One is made only when condensing needs it, or when the user asks for it,
//! and is stored per Session under the content hash of the file's text, so identical content is
//! summarized once. A row is `pending` while its summary is made, then `done` with the summary or
//! `failed` with the reason in place of it.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use thiserror::Error;
use tokio::sync::Mutex;

use adamantine_core::files::{FileSummary, FileSummaryStatus, FileToSummarize};
use adamantine_core::sampling::SamplingParams;
use adamantine_core::text::error_chain;
use adamantine_protocol::client::ApiClient;
use adamantine_protocol::error::{ApiError, user_text};
use adamantine_protocol::redact::redact_error_text;
use adamantine_protocol::summarize::SAFETY_PAD;
use adamantine_protocol::tokenizer::TokenCounter;
use adamantine_storage::DbError;
use adamantine_storage::db::{Database, FileSummaryRow};

use crate::chat::ChatContext;

/// The reason a file whose summary request would not fit the context is failed with.
const TOO_LARGE_TO_SUMMARIZE: &str = "Too large to summarize";
const EMPTY_SUMMARY: &str = "The summary came back empty";
const SUMMARY_STOP_TOKENS: &[&str] = &["\nUser:", "\nAssistant:", "\nSystem:"];
/// The most tokens a file summary may take: the request's `max_tokens`.
const MAX_FILE_SUMMARY_TOKENS: usize = 512;
const SUMMARY_TEMPERATURE: f64 = 0.3;
const SUMMARY_API_RETRIES: u32 = 2;
/// How long one summary request may take, and how long condensing waits on one file.
const PER_FILE_TIMEOUT: Duration = Duration::from_secs(60);
/// How long past the per-file limit a `pending` row must sit before it counts as abandoned: row
/// times have whole-second resolution, and clocks need not agree to the second.
const STALE_GRACE: Duration = Duration::from_secs(2);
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
    #[error("the file summary row changed at {updated_at}, which is not a timestamp")]
    Timestamp {
        updated_at: String,
        #[source]
        source: chrono::ParseError,
    },
    #[error("the file summary query did not finish")]
    Interrupted(#[source] tokio::task::JoinError),
    #[error("the summary request for {basename} could not be counted")]
    Count {
        basename: String,
        #[source]
        source: ApiError,
    },
}

/// What a person waiting on a file's summary is told of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SummaryProgress {
    /// There is no summary, and none is being made: no row, or a `pending` one that was not
    /// touched for longer than the per-file limit, as when the process making it was lost.
    Absent,
    InProgress,
    Done(String),
    /// Failed, with the reason.
    Failed(String),
}

/// How [`FileSummarizer::regenerate`] ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Regeneration {
    /// The outcome is stored in the file's row, or is being stored by whoever else is making it:
    /// read it with [`FileSummarizer::progress`].
    Stored,
    /// The request failed with this reason, and the `done` summary it was to replace is still
    /// stored.
    KeptPrevious(String),
}

pub type Result<T> = std::result::Result<T, FileSummaryError>;

/// Makes and reads the file summaries of one data directory, through its own database
/// connection, for the length of one condensing or one request from the user. Its async methods
/// run every query on the runtime's blocking pool. Its methods that await take `&mut self`, so
/// one summarizer runs one of them at a time.
pub struct FileSummarizer {
    /// Locked by each query from before it is handed to the blocking pool until it finishes, so a
    /// query whose caller was dropped still finishes before the next one starts.
    connection: Arc<Mutex<Connection>>,
    client: ApiClient,
    prompt: String,
    context_limit: usize,
    token_counter: TokenCounter,
    per_file_timeout: Duration,
    poll_interval: Duration,
}

struct Connection {
    db: Database,
    /// The rows this summarizer marked `pending` and has not resolved, as session id and content
    /// hash. Changed by the query that marks or resolves a row, so a caller dropped while it waits
    /// on that query never loses track of a row.
    started: Vec<(String, String)>,
}

impl FileSummarizer {
    /// Opens a summarizer on `ctx`'s database. Its requests go to the summarization URL, or the
    /// main one when that is unset, with the main authentication and `[files] summary_prompt`.
    /// Blocks on opening the database, so async code calls it on a blocking thread.
    ///
    /// Errors with [`FileSummaryError::Storage`] when the database cannot be opened.
    pub fn open(ctx: &ChatContext) -> Result<Self> {
        let db = Database::open_current(&ctx.database_path, ctx.database_key.as_ref())
            .map_err(FileSummaryError::Storage)?;
        Ok(Self {
            connection: Arc::new(Mutex::new(Connection {
                db,
                started: Vec::new(),
            })),
            client: ctx.summarization_client(),
            prompt: ctx.files.summary_prompt.clone(),
            context_limit: ctx.context_limit,
            token_counter: ctx.token_counter.clone(),
            per_file_timeout: PER_FILE_TIMEOUT,
            poll_interval: PENDING_POLL_INTERVAL,
        })
    }

    /// Runs `query` on the connection on the runtime's blocking pool. Errors with
    /// [`FileSummaryError::Storage`] when it fails, or [`FileSummaryError::Interrupted`] when it
    /// does not finish.
    async fn query<T: Send + 'static>(
        &self,
        query: impl FnOnce(&mut Connection) -> std::result::Result<T, DbError> + Send + 'static,
    ) -> Result<T> {
        let mut connection = Arc::clone(&self.connection).lock_owned().await;
        tokio::task::spawn_blocking(move || query(&mut connection))
            .await
            .map_err(FileSummaryError::Interrupted)?
            .map_err(FileSummaryError::Storage)
    }

    /// The stored row of `content_hash` in `session_id`, read on the blocking pool.
    async fn row(&self, session_id: &str, content_hash: &str) -> Result<Option<FileSummaryRow>> {
        let (session_id, content_hash) = (session_id.to_owned(), content_hash.to_owned());
        self.query(move |connection| connection.db.file_summary(&session_id, &content_hash))
            .await
    }

    /// How the summary of `content_hash` in `session_id` stands, as [`SummaryProgress`] says.
    /// Errors with [`FileSummaryError::Storage`] when it cannot be read, or
    /// [`FileSummaryError::Timestamp`] when a `pending` row has no readable time.
    pub async fn progress(&self, session_id: &str, content_hash: &str) -> Result<SummaryProgress> {
        Ok(match self.row(session_id, content_hash).await? {
            None => SummaryProgress::Absent,
            Some(row) => match row.status {
                FileSummaryStatus::Done => SummaryProgress::Done(row.summary),
                FileSummaryStatus::Failed => SummaryProgress::Failed(row.summary),
                FileSummaryStatus::Pending if self.is_stale(&row)? => SummaryProgress::Absent,
                FileSummaryStatus::Pending => SummaryProgress::InProgress,
            },
        })
    }

    /// Whether the `pending` `row` was last touched longer ago than the per-file limit and a
    /// grace. Every maker of a `pending` row settles it within that limit ([`Self::outcome`]),
    /// so an older one was abandoned, as when its process was lost.
    fn is_stale(&self, row: &FileSummaryRow) -> Result<bool> {
        let touched = DateTime::parse_from_rfc3339(&row.updated_at).map_err(|source| {
            FileSummaryError::Timestamp {
                updated_at: row.updated_at.clone(),
                source,
            }
        })?;
        let age = Utc::now().signed_duration_since(touched);
        Ok(age
            .to_std()
            .is_ok_and(|age| age > self.per_file_timeout + STALE_GRACE))
    }

    /// Summarizes `file` in `session_id` when it has no stored summary yet, and stores the
    /// outcome: `done` with the summary, or `failed` with the reason when the request would not
    /// fit the context limit less the reply cap and a safety pad ("Too large to summarize"),
    /// failed after two retries, or returned only whitespace. A file that has a stored summary,
    /// in any state, is left as it is. Read the outcome with [`Self::progress`].
    ///
    /// The request and its retries together take at most 60 seconds, after which the row is
    /// failed, so a `pending` row is always settled by its maker within that limit. Dropped
    /// before it finishes, it leaves the row `pending` until [`Self::discard_started`] deletes
    /// it. Errors with [`FileSummaryError::Storage`] when the row cannot be written, or
    /// [`FileSummaryError::Count`] when the server's tokenizer cannot count the request, which
    /// also leaves the row `pending` for [`Self::discard_started`], so that the file is
    /// summarized again next time.
    pub async fn summarize(&mut self, session_id: &str, file: &FileToSummarize) -> Result<()> {
        let (session, hash, basename) = (
            session_id.to_owned(),
            file.content_hash.clone(),
            file.basename.clone(),
        );
        let inserted = self
            .query(move |connection| {
                let inserted = connection
                    .db
                    .insert_pending_file_summary(&session, &hash, &basename)?;
                if inserted {
                    connection.started.push((session, hash));
                }
                Ok(inserted)
            })
            .await?;
        if !inserted {
            return Ok(());
        }
        tracing::info!(
            session_id,
            content_hash = %file.content_hash,
            body_bytes = file.body.len(),
            "files.summary.start"
        );
        let outcome = self.outcome(file).await?;
        self.resolve(session_id, &file.content_hash, outcome).await
    }

    /// The summary of `file`, or the reason there is none, within the per-file limit for the
    /// request and its retries together. An empty reply, and running out of time, are reasons.
    /// Errors as [`Self::request`] does.
    async fn outcome(
        &mut self,
        file: &FileToSummarize,
    ) -> Result<std::result::Result<String, String>> {
        let timeout = self.per_file_timeout;
        match tokio::time::timeout(timeout, self.request(file)).await {
            Ok(Ok(Ok(summary))) if summary.is_empty() => Ok(Err(EMPTY_SUMMARY.to_owned())),
            Ok(outcome) => outcome,
            Err(_) => {
                tracing::warn!(basename = %file.basename, "files.summary.timeout");
                Ok(Err(no_summary_after(timeout)))
            }
        }
    }

    /// Asks again for the summary of `file` in `session_id`, for the user's Summarize now and
    /// Regenerate.
    ///
    /// A `done` summary stays stored while the request runs, and is replaced only when it
    /// succeeds. When it fails the summary is kept and the reason is returned as
    /// [`Regeneration::KeptPrevious`], so that condensing never loses a good summary to a failed
    /// attempt. A `failed` row, or an abandoned `pending` one (not touched for longer than the
    /// per-file limit plus a two-second grace), holds nothing worth keeping and is replaced by
    /// [`Self::summarize`]'s outcome. A `pending` row still being made elsewhere is left as it is.
    ///
    /// Errors with [`FileSummaryError::Storage`] when a row cannot be read, deleted or written,
    /// or [`FileSummaryError::Count`] as [`Self::summarize`] does, when a `done` summary is kept.
    pub async fn regenerate(
        &mut self,
        session_id: &str,
        file: &FileToSummarize,
    ) -> Result<Regeneration> {
        let row = self.row(session_id, &file.content_hash).await?;
        let (session, hash) = (session_id.to_owned(), file.content_hash.clone());
        match row.map(|row| (row.status, row)) {
            Some((FileSummaryStatus::Done, _)) => {
                return match self.outcome(file).await? {
                    Ok(summary) => {
                        self.query(move |connection| {
                            connection
                                .db
                                .set_file_summary_done(&session, &hash, &summary)
                        })
                        .await?;
                        Ok(Regeneration::Stored)
                    }
                    Err(reason) => Ok(Regeneration::KeptPrevious(reason)),
                };
            }
            Some((FileSummaryStatus::Failed, _)) => {
                self.query(move |connection| {
                    connection.db.delete_settled_file_summary(&session, &hash)
                })
                .await?;
            }
            Some((FileSummaryStatus::Pending, row)) => {
                if !self.is_stale(&row)? {
                    return Ok(Regeneration::Stored);
                }
                return self
                    .take_over(session_id, file, &row)
                    .await
                    .map(|()| Regeneration::Stored);
            }
            None => {}
        }
        self.summarize(session_id, file).await?;
        Ok(Regeneration::Stored)
    }

    /// Deletes the `abandoned` row of `file` in `session_id`, as it was read, and summarizes the
    /// file as [`Self::summarize`] does. When another summarizer took the row over first, the row
    /// is theirs and is left to them.
    async fn take_over(
        &mut self,
        session_id: &str,
        file: &FileToSummarize,
        abandoned: &FileSummaryRow,
    ) -> Result<()> {
        let (session, hash, updated_at) = (
            session_id.to_owned(),
            file.content_hash.clone(),
            abandoned.updated_at.clone(),
        );
        let deleted = self
            .query(move |connection| {
                connection
                    .db
                    .delete_abandoned_file_summary(&session, &hash, &updated_at)
            })
            .await?;
        tracing::info!(
            session_id,
            content_hash = %file.content_hash,
            taken_over = deleted == 1,
            "files.summary.take_over"
        );
        self.summarize(session_id, file).await
    }

    /// Makes sure each of `files` has a `done` or `failed` summary in `session_id`, and returns
    /// those summaries by content hash. A missing one is summarized as [`Self::summarize`] does,
    /// and so is one whose `pending` row was abandoned (not touched for longer than the per-file
    /// limit plus a two-second grace). A `pending` one still being made elsewhere is waited on,
    /// and failed if it is still `pending` after 60 seconds. Files are taken one at a time, and
    /// identical content once.
    ///
    /// Errors with [`FileSummaryError::Storage`] when a row cannot be read or written,
    /// [`FileSummaryError::Timestamp`] when a `pending` row has no readable time, or
    /// [`FileSummaryError::Count`] as [`Self::summarize`] does.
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
            match self.row(session_id, &file.content_hash).await? {
                None => self.summarize(session_id, file).await?,
                Some(row) if row.status == FileSummaryStatus::Pending && self.is_stale(&row)? => {
                    self.take_over(session_id, file, &row).await?;
                }
                Some(_) => {}
            }
            let mut row = self.row(session_id, &file.content_hash).await?;
            if row
                .as_ref()
                .is_some_and(|row| row.status == FileSummaryStatus::Pending)
            {
                self.wait_or_fail(session_id, &file.content_hash).await?;
                row = self.row(session_id, &file.content_hash).await?;
            }
            if let Some(row) = row {
                ready.insert(file.content_hash.clone(), summary_of(row));
            }
        }
        Ok(ready)
    }

    /// Waits for the `pending` row of `content_hash` in `session_id`, made elsewhere, to settle,
    /// and fails it once it has waited the per-file limit.
    async fn wait_or_fail(&mut self, session_id: &str, content_hash: &str) -> Result<()> {
        let timeout = self.per_file_timeout;
        let wait = self.wait_while_pending(session_id, content_hash);
        if let Ok(result) = tokio::time::timeout(timeout, wait).await {
            return result;
        }
        tracing::warn!(
            result = "timeout",
            session_id,
            content_hash,
            "files.summary.ensure_ready"
        );
        self.fail_if_pending(session_id, content_hash, &no_summary_after(timeout))
            .await
    }

    /// Deletes the rows this summarizer marked `pending` and has not resolved, so that a
    /// cancelled summary is retried next time rather than failed. Errors with
    /// [`FileSummaryError::Storage`] when a row cannot be deleted.
    pub async fn discard_started(&mut self) -> Result<()> {
        self.query(|Connection { db, started }| {
            while let Some((session_id, content_hash)) = started.last() {
                db.delete_pending_file_summary(session_id, content_hash)?;
                tracing::info!(session_id, content_hash, "files.summary.discarded");
                started.pop();
            }
            Ok(())
        })
        .await
    }

    async fn wait_while_pending(&self, session_id: &str, content_hash: &str) -> Result<()> {
        loop {
            let row = self.row(session_id, content_hash).await?;
            if row.is_none_or(|row| row.status != FileSummaryStatus::Pending) {
                return Ok(());
            }
            tokio::time::sleep(self.poll_interval).await;
        }
    }

    /// The summary of `file`, or the reason there is none. Errors with
    /// [`FileSummaryError::Count`] when the request cannot be counted: that says nothing about the
    /// file, so it is no reason to fail its row.
    async fn request(
        &mut self,
        file: &FileToSummarize,
    ) -> Result<std::result::Result<String, String>> {
        let prompt = summary_prompt(&self.prompt, &file.body);
        let tokens = self
            .token_counter
            .count_authoritative(&prompt)
            .await
            .map_err(|source| FileSummaryError::Count {
                basename: file.basename.clone(),
                source,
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
            return Ok(Err(TOO_LARGE_TO_SUMMARIZE.to_owned()));
        }
        Ok(
            run_summary_task(&self.client, &prompt, self.per_file_timeout)
                .await
                .map_err(|error| {
                    tracing::warn!(error = %error_chain(&error), "files.summary.api");
                    user_text(&error)
                }),
        )
    }

    /// Fails the row with `reason` only while it is still `pending`: a waiter giving up on a
    /// summary made elsewhere must not overwrite what the maker stored meanwhile.
    async fn fail_if_pending(
        &self,
        session_id: &str,
        content_hash: &str,
        reason: &str,
    ) -> Result<()> {
        let (session, hash, reason) = (
            session_id.to_owned(),
            content_hash.to_owned(),
            reason.to_owned(),
        );
        self.query(move |connection| {
            connection
                .db
                .fail_pending_file_summary(&session, &hash, &reason)
        })
        .await?;
        Ok(())
    }

    /// Stores `outcome` for the row: `done` with the summary, or `failed` with the reason.
    async fn resolve(
        &mut self,
        session_id: &str,
        content_hash: &str,
        outcome: std::result::Result<String, String>,
    ) -> Result<()> {
        let done = outcome.is_ok();
        let (session, hash) = (session_id.to_owned(), content_hash.to_owned());
        self.query(move |Connection { db, started }| {
            match &outcome {
                Ok(summary) => db.set_file_summary_done(&session, &hash, summary),
                Err(reason) => db.set_file_summary_failed(&session, &hash, reason),
            }?;
            started.retain(|(started_session, started_hash)| {
                (started_session, started_hash) != (&session, &hash)
            });
            Ok(())
        })
        .await?;
        tracing::info!(session_id, content_hash, done, "files.summary.resolved");
        Ok(())
    }
}

fn summary_of(row: FileSummaryRow) -> FileSummary {
    FileSummary {
        basename: row.basename,
        summary: row.summary,
        status: row.status,
    }
}

fn no_summary_after(timeout: Duration) -> String {
    format!("No summary after {timeout:?}")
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
    use std::pin::{Pin, pin};
    use std::task::Poll;

    use serde_json::json;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use adamantine_core::config::Auth;
    use adamantine_protocol::tokenizer::{ServerTokenizeFlavor, ServerTokenizer, TokenizerBackend};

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
    async fn waiting_for_a_summary_propagates_an_unreadable_status() {
        let store = store();
        let server = MockServer::start().await;
        seed(&store, FileSummaryStatus::Pending, "");
        store
            .reader
            .execute_statement("UPDATE file_summaries SET status = 'unknown'")
            .unwrap();

        let error = summarizer(&store, &server)
            .wait_or_fail(&store.session_id, &notes().content_hash)
            .await
            .expect_err("the stored status is unreadable");
        assert!(matches!(error, FileSummaryError::Storage(_)), "{error:?}");
        assert!(error_chain(&error).contains("unknown"), "{error:?}");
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
            .await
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

        summarizer
            .discard_started()
            .await
            .expect("the row is deleted");

        assert_eq!(stored(&store), None);
    }

    /// Polls `future` once, and returns what that poll gave.
    async fn poll_once<F: Future>(mut future: Pin<&mut F>) -> Poll<F::Output> {
        std::future::poll_fn(move |cx| Poll::Ready(future.as_mut().poll(cx))).await
    }

    #[tokio::test]
    async fn discarding_waits_for_the_insert_a_dropped_summary_left_running_and_deletes_its_row() {
        let store = store();
        let server = MockServer::start().await;
        let mut summarizer = summarizer(&store, &server);
        let file = notes();
        store
            .reader
            .execute_batch("BEGIN IMMEDIATE")
            .expect("the write lock is held");
        {
            let mut summarize = pin!(summarizer.summarize(&store.session_id, &file));
            assert!(
                poll_once(summarize.as_mut()).await.is_pending(),
                "the insert waits on the write lock"
            );
        }

        let mut discard = pin!(summarizer.discard_started());
        assert!(
            poll_once(discard.as_mut()).await.is_pending(),
            "discarding waits for the insert still running"
        );
        store
            .reader
            .execute_batch("COMMIT")
            .expect("the write lock is released");
        discard.await.expect("the row is deleted");

        assert_eq!(stored(&store), None);
        assert!(
            server
                .received_requests()
                .await
                .unwrap_or_default()
                .is_empty()
        );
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
        summarizer.per_file_timeout = PER_FILE_TIMEOUT;

        summarizer
            .regenerate(&store.session_id, &notes())
            .await
            .expect("the summary is left alone");
        summarizer
            .discard_started()
            .await
            .expect("nothing is discarded");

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

    fn seed(store: &Store, status: FileSummaryStatus, summary: &str) {
        let file = notes();
        let reader = &store.reader;
        reader
            .insert_pending_file_summary(&store.session_id, &file.content_hash, "notes.md")
            .expect("the row is stored");
        match status {
            FileSummaryStatus::Done => {
                reader.set_file_summary_done(&store.session_id, &file.content_hash, summary)
            }
            FileSummaryStatus::Failed => {
                reader.set_file_summary_failed(&store.session_id, &file.content_hash, summary)
            }
            FileSummaryStatus::Pending => Ok(0),
        }
        .expect("the row is resolved");
    }

    fn backdate(store: &Store) {
        rusqlite::Connection::open(&store.path)
            .expect("the database opens")
            .execute(
                "UPDATE file_summaries SET updated_at = '2000-01-01T00:00:00Z'",
                [],
            )
            .expect("the row is backdated");
    }

    async fn completing(server: &MockServer, response: ResponseTemplate) {
        Mock::given(method("POST"))
            .and(path("/v1/completions"))
            .respond_with(response)
            .mount(server)
            .await;
    }

    fn reply(text: &str) -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_json(json!({ "choices": [{ "text": text }] }))
    }

    #[tokio::test]
    async fn regenerating_a_done_summary_replaces_it_only_when_the_request_succeeds() {
        let store = store();
        let server = MockServer::start().await;
        completing(&server, reply("new")).await;
        seed(&store, FileSummaryStatus::Done, "old");
        let mut summarizer = summarizer(&store, &server);

        let outcome = summarizer
            .regenerate(&store.session_id, &notes())
            .await
            .expect("the summary is regenerated");

        assert_eq!(outcome, Regeneration::Stored);
        assert_eq!(
            stored(&store),
            Some((FileSummaryStatus::Done, "new".to_owned()))
        );
    }

    #[tokio::test]
    async fn a_failed_regeneration_keeps_the_done_summary() {
        let store = store();
        let server = MockServer::start().await;
        completing(
            &server,
            ResponseTemplate::new(500).set_body_string("crashed"),
        )
        .await;
        seed(&store, FileSummaryStatus::Done, "old");
        let mut summarizer = summarizer(&store, &server);

        let outcome = summarizer
            .regenerate(&store.session_id, &notes())
            .await
            .expect("the failure is reported");

        let Regeneration::KeptPrevious(reason) = outcome else {
            panic!("expected the previous summary kept, got {outcome:?}");
        };
        assert!(reason.contains("500"), "{reason}");
        assert_eq!(
            stored(&store),
            Some((FileSummaryStatus::Done, "old".to_owned()))
        );
    }

    #[tokio::test]
    async fn an_empty_regeneration_keeps_the_done_summary() {
        let store = store();
        let server = MockServer::start().await;
        completing(&server, reply("  ")).await;
        seed(&store, FileSummaryStatus::Done, "old");
        let mut summarizer = summarizer(&store, &server);

        let outcome = summarizer
            .regenerate(&store.session_id, &notes())
            .await
            .expect("the failure is reported");

        assert_eq!(
            outcome,
            Regeneration::KeptPrevious(EMPTY_SUMMARY.to_owned())
        );
        assert_eq!(
            stored(&store),
            Some((FileSummaryStatus::Done, "old".to_owned()))
        );
    }

    #[tokio::test]
    async fn a_pending_row_past_the_per_file_limit_is_absent_and_regeneration_takes_it_over() {
        let store = store();
        let server = MockServer::start().await;
        completing(&server, reply("fresh")).await;
        seed(&store, FileSummaryStatus::Pending, "");
        backdate(&store);
        let mut summarizer = summarizer(&store, &server);
        summarizer.per_file_timeout = PER_FILE_TIMEOUT;
        let hash = notes().content_hash;

        assert_eq!(
            summarizer.progress(&store.session_id, &hash).await.unwrap(),
            SummaryProgress::Absent
        );
        summarizer
            .regenerate(&store.session_id, &notes())
            .await
            .expect("the stale row is replaced");

        assert_eq!(
            stored(&store),
            Some((FileSummaryStatus::Done, "fresh".to_owned()))
        );
    }

    #[tokio::test]
    async fn condensing_takes_over_a_pending_row_past_the_per_file_limit_and_never_waits_on_it() {
        let store = store();
        let server = MockServer::start().await;
        completing(&server, reply("fresh")).await;
        seed(&store, FileSummaryStatus::Pending, "");
        backdate(&store);
        let mut summarizer = summarizer(&store, &server);
        summarizer.per_file_timeout = PER_FILE_TIMEOUT;

        let ready = tokio::time::timeout(
            SHORT_TIMEOUT,
            summarizer.ensure_ready(&store.session_id, &[notes()]),
        )
        .await
        .expect("an abandoned row is not waited on")
        .expect("the summaries are read");

        let fresh = (FileSummaryStatus::Done, "fresh".to_owned());
        assert_eq!(stored(&store), Some(fresh));
        assert_eq!(ready[&notes().content_hash].summary, "fresh");
    }

    #[tokio::test]
    async fn a_row_another_summarizer_took_over_first_is_left_to_it() {
        let store = store();
        let server = MockServer::start().await;
        completing(&server, reply("duplicate")).await;
        seed(&store, FileSummaryStatus::Pending, "");
        backdate(&store);
        let mut summarizer = summarizer(&store, &server);
        summarizer.per_file_timeout = PER_FILE_TIMEOUT;
        let hash = notes().content_hash;
        let abandoned = store
            .reader
            .file_summary(&store.session_id, &hash)
            .unwrap()
            .expect("the abandoned row is read");
        store
            .reader
            .delete_pending_file_summary(&store.session_id, &hash)
            .unwrap();
        seed(&store, FileSummaryStatus::Pending, "");

        summarizer
            .take_over(&store.session_id, &notes(), &abandoned)
            .await
            .expect("the row is left to the other summarizer");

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

    #[tokio::test]
    async fn a_request_the_tokenizer_cannot_count_is_an_error_and_its_row_is_discarded_not_failed()
    {
        let store = store();
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/tokenize"))
            .respond_with(ResponseTemplate::new(503).set_body_string("loading model"))
            .mount(&server)
            .await;
        completing(&server, reply("unused")).await;
        let mut summarizer = summarizer(&store, &server);
        summarizer.token_counter =
            TokenCounter::new_with_backend(TokenizerBackend::Server(ServerTokenizer::new(
                ApiClient::new(&api_url(&server), false, Auth::None),
                ServerTokenizeFlavor::LlamaCpp,
            )));

        let error = summarizer
            .ensure_ready(&store.session_id, &[notes()])
            .await
            .expect_err("the request cannot be counted");
        assert!(matches!(error, FileSummaryError::Count { .. }), "{error:?}");
        summarizer
            .discard_started()
            .await
            .expect("the row is deleted");

        assert_eq!(stored(&store), None, "the file is summarized next time");
        let completions = server
            .received_requests()
            .await
            .unwrap_or_default()
            .into_iter()
            .filter(|request| request.url.path() == "/v1/completions")
            .count();
        assert_eq!(completions, 0);
    }

    #[tokio::test]
    async fn a_recent_pending_row_is_in_progress_and_progress_reads_the_other_states() {
        let store = store();
        let server = MockServer::start().await;
        seed(&store, FileSummaryStatus::Pending, "");
        let mut summarizer = summarizer(&store, &server);
        summarizer.per_file_timeout = PER_FILE_TIMEOUT;
        let hash = notes().content_hash;
        let progress = async |summarizer: &FileSummarizer| {
            summarizer.progress(&store.session_id, &hash).await.unwrap()
        };

        assert_eq!(progress(&summarizer).await, SummaryProgress::InProgress);
        store
            .reader
            .set_file_summary_failed(&store.session_id, &hash, "why")
            .unwrap();
        assert_eq!(
            progress(&summarizer).await,
            SummaryProgress::Failed("why".into())
        );
        store
            .reader
            .set_file_summary_done(&store.session_id, &hash, "text")
            .unwrap();
        assert_eq!(
            progress(&summarizer).await,
            SummaryProgress::Done("text".into())
        );
        assert_eq!(
            summarizer
                .progress(&store.session_id, "other")
                .await
                .unwrap(),
            SummaryProgress::Absent
        );
    }

    #[tokio::test]
    async fn a_manual_summary_the_server_never_answers_is_failed_within_the_per_file_limit() {
        let store = store();
        let server = MockServer::start().await;
        completing(&server, reply("late").set_delay(Duration::from_secs(5))).await;
        let mut summarizer = summarizer(&store, &server);

        tokio::time::timeout(
            Duration::from_secs(2),
            summarizer.summarize(&store.session_id, &notes()),
        )
        .await
        .expect("the summary ends within the limit")
        .expect("the outcome is stored");

        assert_eq!(
            stored(&store),
            Some((
                FileSummaryStatus::Failed,
                "No summary after 200ms".to_owned()
            ))
        );
    }

    #[tokio::test]
    async fn a_regeneration_the_server_never_answers_keeps_the_done_summary() {
        let store = store();
        let server = MockServer::start().await;
        completing(&server, reply("late").set_delay(Duration::from_secs(5))).await;
        seed(&store, FileSummaryStatus::Done, "old");
        let mut summarizer = summarizer(&store, &server);

        let outcome = tokio::time::timeout(
            Duration::from_secs(2),
            summarizer.regenerate(&store.session_id, &notes()),
        )
        .await
        .expect("the regeneration ends within the limit")
        .expect("the failure is reported");

        assert_eq!(
            outcome,
            Regeneration::KeptPrevious("No summary after 200ms".to_owned())
        );
        assert_eq!(
            stored(&store),
            Some((FileSummaryStatus::Done, "old".to_owned()))
        );
    }

    #[tokio::test]
    async fn a_waiter_giving_up_fails_a_pending_row_but_never_overwrites_a_done_one() {
        let store = store();
        let server = MockServer::start().await;
        let summarizer = summarizer(&store, &server);
        let hash = notes().content_hash;

        seed(&store, FileSummaryStatus::Done, "text");
        summarizer
            .fail_if_pending(&store.session_id, &hash, "No summary after 200ms")
            .await
            .expect("the row is read");
        assert_eq!(
            stored(&store),
            Some((FileSummaryStatus::Done, "text".to_owned()))
        );

        store
            .reader
            .delete_settled_file_summary(&store.session_id, &hash)
            .unwrap();
        seed(&store, FileSummaryStatus::Pending, "");
        summarizer
            .fail_if_pending(&store.session_id, &hash, "No summary after 200ms")
            .await
            .expect("the row is failed");
        assert_eq!(
            stored(&store),
            Some((
                FileSummaryStatus::Failed,
                "No summary after 200ms".to_owned()
            ))
        );
    }
}
