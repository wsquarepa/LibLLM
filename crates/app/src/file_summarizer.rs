//! Background LLM summarisation orchestrator.
//!
//! Drives scheduling, persistence, and ready-event broadcasting for the
//! file-summary cache feature. Pure types and lookup traits live in
//! `adamantine_core::files`; this module owns only the stateful orchestrator that
//! depends on both the database and the HTTP client.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rusqlite::Connection;
use thiserror::Error;
use tokio::sync::mpsc;

use adamantine_core::files::{
    FileSummary, FileSummaryStatus, FileToSummarize, ReadyEvent, SessionScopedLookup,
};
use adamantine_core::sampling::SamplingParams;
use adamantine_core::text::error_chain;
use adamantine_protocol::client::ApiClient;
use adamantine_protocol::error::ApiError;
use adamantine_protocol::redact::redact_error_text;
use adamantine_storage::DbError;
use adamantine_storage::db::file_summaries;

const SUMMARY_STOP_TOKENS: &[&str] = &["\nUser:", "\nAssistant:", "\nSystem:"];
const DEFAULT_POLL_INTERVAL: Duration = Duration::from_millis(100);
const DEFAULT_PER_FILE_TIMEOUT: Duration = Duration::from_secs(60);
const SUMMARY_API_RETRIES: u32 = 2;

#[derive(Debug, Error)]
pub enum FileSummaryError {
    #[error("could not {operation} for summarizer database at {path}")]
    Database {
        operation: &'static str,
        path: PathBuf,
        #[source]
        source: rusqlite::Error,
    },
    #[error("could not mark file summary {content_hash} in session {session_id} as failed")]
    MarkFailed {
        session_id: String,
        content_hash: String,
        #[source]
        source: Box<DbError>,
    },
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
}

pub type Result<T> = std::result::Result<T, FileSummaryError>;

/// `error` with its causes, for a log field. A non-2xx response is named by its status alone,
/// because the server's body can echo the file it was sent.
fn log_text(error: &FileSummaryError) -> String {
    match error {
        FileSummaryError::Request {
            source: ApiError::HttpStatus { status, .. },
            ..
        } => format!("{error}: API returned {status}"),
        _ => error_chain(error),
    }
}

/// Orchestrates background LLM summarisation of attached file snapshots,
/// writing results to the `file_summaries` SQLite table via a dedicated
/// `rusqlite::Connection` (isolated from `App.db`) and broadcasting
/// `ReadyEvent`s on state transitions.
pub struct FileSummarizer {
    pub(crate) conn: Arc<Mutex<Connection>>,
    client: ApiClient,
    prompt: String,
    pub(crate) poll_interval: Duration,
    pub(crate) per_file_timeout: Duration,
    pub(crate) ready_tx: mpsc::UnboundedSender<ReadyEvent>,
    pub(crate) shutting_down: Arc<AtomicBool>,
    pub(crate) in_flight: Arc<AtomicUsize>,
}

impl FileSummarizer {
    pub fn new(
        conn: Arc<Mutex<Connection>>,
        client: ApiClient,
        prompt: String,
        ready_tx: mpsc::UnboundedSender<ReadyEvent>,
    ) -> Self {
        Self {
            conn,
            client,
            prompt,
            poll_interval: DEFAULT_POLL_INTERVAL,
            per_file_timeout: DEFAULT_PER_FILE_TIMEOUT,
            ready_tx,
            shutting_down: Arc::new(AtomicBool::new(false)),
            in_flight: Arc::new(AtomicUsize::new(0)),
        }
    }

    /// Schedules summarisation for one file. Idempotent: if a row already
    /// exists for `(session_id, content_hash)`, no task is spawned. Silently
    /// skips scheduling when `shutdown()` has been called.
    #[expect(
        clippy::expect_used,
        reason = "a poisoned conn mutex means a summarizer task panicked mid-write; the summarizer cannot continue"
    )]
    pub fn schedule(&self, session_id: &str, file: &FileToSummarize) {
        if self.shutting_down.load(Ordering::SeqCst) {
            tracing::debug!(
                session_id = %session_id,
                content_hash = %file.content_hash,
                "files.summary.schedule.skipped_shutdown"
            );
            return;
        }

        let inserted = {
            let guard = match self.conn.lock() {
                Ok(g) => g,
                Err(err) => {
                    tracing::error!(
                        result = "error",
                        session_id = %session_id,
                        content_hash = %file.content_hash,
                        error = %error_chain(&err),
                        "files.summary.schedule.lock_poisoned"
                    );
                    return;
                }
            };
            match file_summaries::insert_pending(
                &guard,
                session_id,
                &file.content_hash,
                &file.basename,
            ) {
                Ok(v) => v,
                Err(err) => {
                    tracing::error!(
                        result = "error",
                        session_id = %session_id,
                        content_hash = %file.content_hash,
                        error = %error_chain(&err),
                        "files.summary.schedule"
                    );
                    return;
                }
            }
        };
        if !inserted {
            tracing::debug!(
                session_id = %session_id,
                content_hash = %file.content_hash,
                "files.summary.schedule.skipped_existing"
            );
            return;
        }
        tracing::info!(
            result = "scheduled",
            session_id = %session_id,
            content_hash = %file.content_hash,
            basename = %file.basename,
            body_bytes = file.body.len(),
            "files.summary.schedule"
        );

        let conn = Arc::clone(&self.conn);
        let client = self.client.clone();
        let prompt_instruction = self.prompt.clone();
        let ready_tx = self.ready_tx.clone();
        let session_id = session_id.to_owned();
        let content_hash = file.content_hash.clone();
        let body = file.body.clone();
        let per_file_timeout = self.per_file_timeout;
        let in_flight = Arc::clone(&self.in_flight);
        in_flight.fetch_add(1, Ordering::SeqCst);
        tokio::spawn(async move {
            tracing::debug!(
                session_id = %session_id,
                content_hash = %content_hash,
                body_bytes = body.len(),
                "files.summary.task.start"
            );
            let outcome =
                run_summary_task(&client, &prompt_instruction, &body, per_file_timeout).await;
            let status = match &outcome {
                Ok(text) => {
                    let guard = conn.lock().expect("summarizer conn poisoned");
                    if let Err(err) =
                        file_summaries::set_done(&guard, &session_id, &content_hash, text)
                    {
                        tracing::error!(
                            result = "error",
                            error = %error_chain(&err),
                            session_id = %session_id,
                            content_hash = %content_hash,
                            "files.summary.persist_done"
                        );
                    }
                    FileSummaryStatus::Done
                }
                Err(err) => {
                    tracing::warn!(
                        result = "failed",
                        error = %log_text(err),
                        session_id = %session_id,
                        content_hash = %content_hash,
                        "files.summary.api"
                    );
                    let guard = conn.lock().expect("summarizer conn poisoned");
                    if let Err(set_err) =
                        file_summaries::set_failed(&guard, &session_id, &content_hash)
                    {
                        tracing::error!(
                            result = "error",
                            error = %error_chain(&set_err),
                            session_id = %session_id,
                            content_hash = %content_hash,
                            "files.summary.persist_failed"
                        );
                    }
                    FileSummaryStatus::Failed
                }
            };
            tracing::info!(
                session_id = %session_id,
                content_hash = %content_hash,
                status = ?status,
                "files.summary.task.done"
            );
            let _ = ready_tx.send(ReadyEvent {
                session_id,
                content_hash,
                status,
            });
            in_flight.fetch_sub(1, Ordering::SeqCst);
        });
    }

    /// Signals shutdown and waits up to 2 seconds for in-flight tasks to complete.
    ///
    /// After this returns, `schedule` will silently drop any new requests on
    /// **this** instance. Destroy All awaits this before `snapshot_data_dir` so
    /// the recovery archive is not taken while summarizer tasks can still write
    /// SQLite/WAL. On snapshot failure the UI replaces the instance (fresh latch)
    /// rather than clearing the latch in place.
    pub async fn shutdown(&self) {
        self.shutting_down.store(true, Ordering::SeqCst);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while self.in_flight.load(Ordering::SeqCst) > 0 {
            if std::time::Instant::now() >= deadline {
                tracing::warn!(
                    in_flight = self.in_flight.load(Ordering::SeqCst),
                    "files.summary.shutdown.timeout"
                );
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    }

    /// Resolves once every file in `files` is `done` or `failed`.
    /// Lazy-schedules any missing rows before waiting. Force-transitions
    /// stuck `pending` rows to `failed` after
    /// `per_file_timeout * files.len()` has elapsed.
    #[expect(
        clippy::expect_used,
        reason = "a poisoned conn mutex means a summarizer task panicked mid-write; the summarizer cannot continue"
    )]
    pub async fn ensure_ready(&self, session_id: &str, files: &[FileToSummarize]) -> Result<()> {
        if files.is_empty() {
            return Ok(());
        }

        for file in files {
            if self.lookup(session_id, &file.content_hash).is_none() {
                self.schedule(session_id, file);
            }
        }

        let start = std::time::Instant::now();
        let deadline = self.per_file_timeout * (files.len() as u32).max(1);
        loop {
            let pending: Vec<&FileToSummarize> = files
                .iter()
                .filter(|f| {
                    matches!(
                        self.lookup(session_id, &f.content_hash).map(|r| r.status),
                        Some(FileSummaryStatus::Pending)
                    )
                })
                .collect();
            if pending.is_empty() {
                tracing::info!(
                    result = "ready",
                    session_id = %session_id,
                    file_count = files.len(),
                    elapsed_ms = start.elapsed().as_secs_f64() * 1000.0,
                    "files.summary.ensure_ready"
                );
                return Ok(());
            }
            if start.elapsed() > deadline {
                let guard = self.conn.lock().expect("summarizer conn poisoned");
                for f in pending {
                    tracing::warn!(
                        result = "timeout",
                        session_id = %session_id,
                        content_hash = %f.content_hash,
                        "files.summary.ensure_ready"
                    );
                    file_summaries::set_failed(&guard, session_id, &f.content_hash).map_err(
                        |source| FileSummaryError::MarkFailed {
                            session_id: session_id.to_owned(),
                            content_hash: f.content_hash.clone(),
                            source: Box::new(source),
                        },
                    )?;
                    let _ = self.ready_tx.send(ReadyEvent {
                        session_id: session_id.to_owned(),
                        content_hash: f.content_hash.clone(),
                        status: FileSummaryStatus::Failed,
                    });
                }
                return Ok(());
            }
            tokio::time::sleep(self.poll_interval).await;
        }
    }

    #[cfg(test)]
    pub fn set_per_file_timeout_for_test(&mut self, d: std::time::Duration) {
        self.per_file_timeout = d;
        self.poll_interval = std::time::Duration::from_millis(10);
    }

    #[doc(hidden)]
    pub fn conn_clone_for_reload(&self) -> Arc<Mutex<Connection>> {
        Arc::clone(&self.conn)
    }

    #[doc(hidden)]
    pub fn ready_tx_clone_for_reload(&self) -> mpsc::UnboundedSender<ReadyEvent> {
        self.ready_tx.clone()
    }

    /// Synchronous DB lookup through the dedicated connection.
    pub fn lookup(&self, session_id: &str, content_hash: &str) -> Option<FileSummary> {
        let guard = match self.conn.lock() {
            Ok(g) => g,
            Err(err) => {
                tracing::error!(
                    result = "error",
                    session_id = %session_id,
                    content_hash = %content_hash,
                    error = %error_chain(&err),
                    "files.summary.lookup.lock_poisoned"
                );
                return None;
            }
        };
        match file_summaries::lookup(&guard, session_id, content_hash) {
            Ok(Some(row)) => {
                tracing::debug!(
                    session_id = %session_id,
                    content_hash = %content_hash,
                    status = ?row.status,
                    summary_bytes = row.summary.len(),
                    "files.summary.lookup.hit"
                );
                Some(FileSummary {
                    basename: row.basename,
                    summary: row.summary,
                    status: row.status,
                })
            }
            Ok(None) => {
                tracing::debug!(
                    session_id = %session_id,
                    content_hash = %content_hash,
                    "files.summary.lookup.miss"
                );
                None
            }
            Err(err) => {
                tracing::error!(
                    result = "error",
                    session_id = %session_id,
                    content_hash = %content_hash,
                    error = %error_chain(&err),
                    "files.summary.lookup"
                );
                None
            }
        }
    }
}

impl SessionScopedLookup for FileSummarizer {
    fn lookup(&self, session_id: &str, content_hash: &str) -> Option<FileSummary> {
        Self::lookup(self, session_id, content_hash)
    }
}

async fn run_summary_task(
    client: &ApiClient,
    instruction: &str,
    body: &str,
    per_call_timeout: Duration,
) -> Result<String> {
    let prompt = format!("--- FILE ---\n{body}\n--- END FILE ---\n\n{instruction}\n\nSummary:");
    let sampling = SamplingParams {
        temperature: 0.3,
        max_tokens: 512,
        ..SamplingParams::default()
    };

    let mut attempt = 1;
    loop {
        let call = client.complete(&prompt, SUMMARY_STOP_TOKENS, &sampling);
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
        tracing::warn!(result = "retry", attempt, error = %log_text(&error), "files.summary.api");
        attempt += 1;
    }
}

fn build_summarize_client(
    config: &adamantine_core::config::Config,
    cli_overrides: &adamantine_core::config::CliOverrides,
) -> ApiClient {
    let auth = adamantine_core::config::resolve_auth(config, &cli_overrides.auth_overrides());
    let url = summarize_api_url(config, cli_overrides);
    ApiClient::new(
        &url,
        config.tls_skip_verify || cli_overrides.tls_skip_verify,
        auth,
    )
}

pub fn summarize_api_url(
    config: &adamantine_core::config::Config,
    cli_overrides: &adamantine_core::config::CliOverrides,
) -> String {
    cli_overrides
        .api_url
        .clone()
        .or_else(|| config.summarization.api_url.clone())
        .unwrap_or_else(|| config.api_url().to_owned())
}

pub fn build_file_summarizer(
    db_path: &Path,
    key: Option<&std::sync::Arc<adamantine_core::crypto::DerivedKey>>,
    config: &adamantine_core::config::Config,
    cli_overrides: &adamantine_core::config::CliOverrides,
    ready_tx: tokio::sync::mpsc::UnboundedSender<adamantine_core::files::ReadyEvent>,
) -> Result<Arc<FileSummarizer>> {
    let database_error = |operation, source| FileSummaryError::Database {
        operation,
        path: db_path.to_owned(),
        source,
    };
    let conn = {
        let _span = tracing::info_span!(
            "app.file_summarizer.open_conn",
            path = %db_path.display()
        )
        .entered();
        rusqlite::Connection::open(db_path)
            .map_err(|source| database_error("open the connection", source))?
    };
    if let Some(key) = key {
        conn.execute_batch(&key.key_pragma())
            .map_err(|source| database_error("apply the key", source))?;
    }
    conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA foreign_keys = ON;")
        .map_err(|source| database_error("configure SQLite pragmas", source))?;
    let conn_arc = std::sync::Arc::new(std::sync::Mutex::new(conn));
    let summarize_client = build_summarize_client(config, cli_overrides);
    let api_url = summarize_api_url(config, cli_overrides);
    tracing::info!(
        api_url = %api_url,
        "app.file_summarizer.construct.done"
    );
    Ok(std::sync::Arc::new(FileSummarizer::new(
        conn_arc,
        summarize_client,
        config.files.summary_prompt.clone(),
        ready_tx,
    )))
}

/// Rebuilds a summarizer on its existing connection with current settings and a fresh shutdown latch.
pub fn reload_file_summarizer(
    existing: &FileSummarizer,
    config: &adamantine_core::config::Config,
    cli_overrides: &adamantine_core::config::CliOverrides,
) -> std::sync::Arc<FileSummarizer> {
    std::sync::Arc::new(FileSummarizer::new(
        existing.conn_clone_for_reload(),
        build_summarize_client(config, cli_overrides),
        config.files.summary_prompt.clone(),
        existing.ready_tx_clone_for_reload(),
    ))
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use adamantine_core::files::{FileSummaryStatus, FileToSummarize};
    use rusqlite::Connection;
    use tokio::sync::mpsc;

    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::{
        ApiClient, ApiError, Duration, FileSummarizer, FileSummaryError, log_text, run_summary_task,
    };

    fn summarizer_conn() -> Arc<Mutex<Connection>> {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        adamantine_storage::db::migrations::run_migrations(&conn).unwrap();
        conn.execute(
            "INSERT INTO sessions (id, created_at, updated_at) VALUES ('s1', 'now', 'now')",
            [],
        )
        .unwrap();
        Arc::new(Mutex::new(conn))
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
        let client = ApiClient::new(&server.uri(), false, adamantine_core::config::Auth::None);

        let error = run_summary_task(&client, "summarize", "a file", Duration::from_secs(5))
            .await
            .unwrap_err();

        assert_eq!(
            log_text(&error),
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
    async fn summarizer_schedule_is_idempotent() {
        let conn = summarizer_conn();
        let (tx, _rx) = mpsc::unbounded_channel();
        let summarizer = FileSummarizer::new(
            Arc::clone(&conn),
            adamantine_protocol::client::ApiClient::new(
                "http://127.0.0.1:1",
                true,
                adamantine_core::config::Auth::None,
            ),
            "summarize this".to_owned(),
            tx,
        );
        let file = FileToSummarize {
            basename: "a.md".to_owned(),
            content_hash: "h1".to_owned(),
            body: "hello world".to_owned(),
        };
        summarizer.schedule("s1", &file);
        summarizer.schedule("s1", &file);

        let count: i64 = conn
            .lock()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM file_summaries", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 1);
    }

    #[tokio::test]
    async fn summarizer_lookup_returns_pending_row() {
        let conn = summarizer_conn();
        let (tx, _rx) = mpsc::unbounded_channel();
        let summarizer = FileSummarizer::new(
            Arc::clone(&conn),
            adamantine_protocol::client::ApiClient::new(
                "http://127.0.0.1:1",
                true,
                adamantine_core::config::Auth::None,
            ),
            "summarize this".to_owned(),
            tx,
        );
        let file = FileToSummarize {
            basename: "a.md".to_owned(),
            content_hash: "h1".to_owned(),
            body: "hello world".to_owned(),
        };
        summarizer.schedule("s1", &file);

        let got = summarizer.lookup("s1", "h1").unwrap();
        assert_eq!(got.status, FileSummaryStatus::Pending);
        assert_eq!(got.basename, "a.md");
    }

    #[tokio::test]
    async fn ensure_ready_returns_immediately_when_no_files() {
        let conn = summarizer_conn();
        let (tx, _rx) = mpsc::unbounded_channel();
        let summarizer = FileSummarizer::new(
            Arc::clone(&conn),
            adamantine_protocol::client::ApiClient::new(
                "http://127.0.0.1:1",
                true,
                adamantine_core::config::Auth::None,
            ),
            "summarize this".to_owned(),
            tx,
        );
        summarizer.ensure_ready("s1", &[]).await.unwrap();
    }

    #[tokio::test]
    async fn ensure_ready_schedules_missing_rows() {
        let conn = summarizer_conn();
        let (tx, _rx) = mpsc::unbounded_channel();
        let mut summarizer = FileSummarizer::new(
            Arc::clone(&conn),
            adamantine_protocol::client::ApiClient::new(
                "http://127.0.0.1:1",
                true,
                adamantine_core::config::Auth::None,
            ),
            "summarize this".to_owned(),
            tx,
        );
        summarizer.set_per_file_timeout_for_test(std::time::Duration::from_millis(200));

        let file = FileToSummarize {
            basename: "a.md".to_owned(),
            content_hash: "h1".to_owned(),
            body: "body".to_owned(),
        };

        summarizer
            .ensure_ready("s1", std::slice::from_ref(&file))
            .await
            .unwrap();
        let row = adamantine_storage::db::file_summaries::lookup(&conn.lock().unwrap(), "s1", "h1")
            .unwrap()
            .unwrap();
        assert_ne!(row.status, FileSummaryStatus::Pending);
    }

    #[tokio::test]
    async fn ensure_ready_resolves_when_rows_are_already_done() {
        let conn = summarizer_conn();
        let (tx, _rx) = mpsc::unbounded_channel();
        let summarizer = FileSummarizer::new(
            Arc::clone(&conn),
            adamantine_protocol::client::ApiClient::new(
                "http://127.0.0.1:1",
                true,
                adamantine_core::config::Auth::None,
            ),
            "summarize this".to_owned(),
            tx,
        );
        {
            let guard = conn.lock().unwrap();
            adamantine_storage::db::file_summaries::insert_pending(&guard, "s1", "h1", "a.md")
                .unwrap();
            adamantine_storage::db::file_summaries::set_done(&guard, "s1", "h1", "cached").unwrap();
        }

        let file = FileToSummarize {
            basename: "a.md".to_owned(),
            content_hash: "h1".to_owned(),
            body: "body".to_owned(),
        };

        let start = std::time::Instant::now();
        summarizer.ensure_ready("s1", &[file]).await.unwrap();
        assert!(start.elapsed() < std::time::Duration::from_millis(500));
    }
}
