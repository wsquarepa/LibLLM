//! File summaries (ADR-0031): the short summary that stands in for a file snapshot's file inside
//! a condensing request. One is made only when condensing needs it, or when the user asks for it,
//! and is stored per Session under the content hash of the file's text, so identical content is
//! summarized once. Only how an attempt ended is stored. One under way is known through
//! [`SummariesInFlight`] alone, so an attempt that was cancelled, or lost with its process, leaves
//! nothing behind and is made again the next time the summary is needed.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use thiserror::Error;
use tokio::sync::watch;

use adamantine_core::files::{FileSummary, FileToSummarize};
use adamantine_core::sampling::SamplingParams;
use adamantine_core::text::error_chain;
use adamantine_protocol::client::ApiClient;
use adamantine_protocol::error::ApiError;
use adamantine_protocol::summarize::SAFETY_PAD;
use adamantine_storage::DbError;
use adamantine_storage::db::Database;

use crate::chat::failure::FrontEnd;
use crate::chat::{ChatContext, ConnectionGuard};

/// The reason a file whose summary request would not fit the context is failed with.
const TOO_LARGE_TO_SUMMARIZE: &str = "Too large to summarize";
const EMPTY_SUMMARY: &str = "The summary came back empty";
const SUMMARY_STOP_TOKENS: &[&str] = &["\nUser:", "\nAssistant:", "\nSystem:"];
/// The most tokens a file summary may take: the request's `max_tokens`.
const MAX_FILE_SUMMARY_TOKENS: usize = 512;
const SUMMARY_TEMPERATURE: f64 = 0.3;
const SUMMARY_API_RETRIES: u32 = 2;
/// How long one attempt at a summary may take, its retries included.
const PER_FILE_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Debug, Error)]
pub enum FileSummaryError {
    #[error("the file summaries could not be read or stored")]
    Storage(#[source] DbError),
    #[error("the file summary query did not finish")]
    Interrupted(#[source] tokio::task::JoinError),
    #[error("the summary request for {basename} could not be counted")]
    Count {
        basename: String,
        #[source]
        source: ApiError,
    },
}

pub type Result<T> = std::result::Result<T, FileSummaryError>;

/// A file of a Session: the session id, and the content hash of the file's text.
type FileKey = (String, String);

/// The attempts at file summaries under way, so that whoever needs a summary that is being made
/// waits for it instead of asking the server again. Cloning shares it: condensing and the
/// attachment viewer of one open database use the same one.
#[derive(Clone, Default)]
pub struct SummariesInFlight(Arc<Mutex<HashMap<FileKey, Attempt>>>);

/// An attempt somebody else makes.
#[derive(Clone)]
pub struct Attempt(watch::Receiver<Option<FileSummary>>);

/// Who makes a file's summary.
enum Maker {
    /// The caller does.
    Caller(Claim),
    /// Somebody else did, while the caller waited.
    Other(FileSummary),
}

/// The right to make one file's summary. Dropping it, as a cancelled or panicked attempt does,
/// lets the next who needs the summary make it.
struct Claim {
    in_flight: SummariesInFlight,
    file: FileKey,
    ended: watch::Sender<Option<FileSummary>>,
}

impl SummariesInFlight {
    /// Gives the summary of `file` to the caller to make, or waits for the attempt under way. One
    /// that ends without a summary or a reason leaves it to the caller after all.
    async fn claim_or_wait(&self, file: &FileKey) -> Maker {
        loop {
            let attempt = match self.lock().entry(file.clone()) {
                Entry::Vacant(free) => {
                    let (ended, attempt) = watch::channel(None);
                    free.insert(Attempt(attempt));
                    return Maker::Caller(Claim {
                        in_flight: self.clone(),
                        file: file.clone(),
                        ended,
                    });
                }
                Entry::Occupied(under_way) => under_way.get().clone(),
            };
            if let Some(summary) = attempt.ended().await {
                return Maker::Other(summary);
            }
        }
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<FileKey, Attempt>> {
        // Each change is one insertion or removal, so a panic elsewhere cannot leave it torn.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Attempt {
    /// Waits until the attempt is over, and gives how it ended once that is stored, or `None` when
    /// it was cancelled or broken off by an error.
    pub async fn ended(mut self) -> Option<FileSummary> {
        let ended = self.0.wait_for(Option::is_some).await.ok()?;
        ended.clone()
    }
}

impl Claim {
    /// Tells whoever waits that the attempt ended with `summary`, which is stored.
    fn settle(self, summary: FileSummary) {
        let ended = self.ended.clone();
        drop(self);
        ended.send_replace(Some(summary));
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        // Before `ended` is dropped, so that who wakes up by that finds the file free.
        self.in_flight.lock().remove(&self.file);
    }
}

/// What a person waiting on a file's summary is told of it.
pub enum SummaryProgress {
    /// There is no summary, and none is being made.
    Absent,
    UnderWay(Attempt),
    Ended(FileSummary),
}

/// Shared with the queries under way, the last of which closes it. The fields drop in this order,
/// so the guard outlives the open database.
struct Connection {
    db: tokio::sync::Mutex<Database>,
    _guard: Option<ConnectionGuard>,
}

/// Makes and reads the file summaries of the Sessions in one context's database, through one
/// connection of its own: opening another by path to store an outcome, up to a minute later, could
/// meet a database that a restore is just replacing. Every query runs on the runtime's blocking
/// pool.
pub struct FileSummarizer {
    ctx: ChatContext,
    connection: Arc<Connection>,
    per_file_timeout: Duration,
}

impl FileSummarizer {
    /// Its requests go to `ctx`'s summarization URL, or the main one when that is unset, with the
    /// main authentication and `[files] summary_prompt`. Errors with [`FileSummaryError::Storage`]
    /// when the database cannot be opened.
    pub async fn open(ctx: ChatContext) -> Result<Self> {
        let (path, key) = (ctx.database_path.clone(), ctx.database_key.clone());
        let guard = ctx.connection_guard.clone();
        let connection = blocking(move || {
            Ok(Connection {
                db: tokio::sync::Mutex::new(Database::open_current(&path, key.as_ref())?),
                _guard: guard,
            })
        })
        .await?;
        Ok(Self {
            ctx,
            connection: Arc::new(connection),
            per_file_timeout: PER_FILE_TIMEOUT,
        })
    }

    async fn query<T: Send + 'static>(
        &self,
        query: impl FnOnce(&Database) -> std::result::Result<T, DbError> + Send + 'static,
    ) -> Result<T> {
        let connection = Arc::clone(&self.connection);
        blocking(move || query(&connection.db.blocking_lock())).await
    }

    async fn stored(&self, file: &FileKey) -> Result<Option<FileSummary>> {
        let (session_id, content_hash) = file.clone();
        self.query(move |db| db.file_summary(&session_id, &content_hash))
            .await
    }

    /// How the summary of `content_hash` in `session_id` stands. A finished one is
    /// [`SummaryProgress::Ended`] also while it is made again. Errors with
    /// [`FileSummaryError::Storage`] when it cannot be read.
    pub async fn progress(&self, session_id: &str, content_hash: &str) -> Result<SummaryProgress> {
        let file = (session_id.to_owned(), content_hash.to_owned());
        // Looked up before the row is read: an attempt that ends in between is stored by then.
        let under_way = self.ctx.file_summaries.lock().get(&file).cloned();
        Ok(match (self.stored(&file).await?, under_way) {
            (Some(done @ FileSummary::Done(_)), _) => SummaryProgress::Ended(done),
            (_, Some(attempt)) => SummaryProgress::UnderWay(attempt),
            (Some(failed), None) => SummaryProgress::Ended(failed),
            (None, None) => SummaryProgress::Absent,
        })
    }

    /// Asks again for the summary of `file` in `session_id`, for the user's Summarize now and
    /// Regenerate, or waits for the attempt under way, and returns how that ended. It is stored by
    /// then, except that a failed attempt leaves a finished summary in place, so that condensing
    /// never loses a good summary to it.
    ///
    /// An attempt fails when its request would not fit the context limit less the reply cap and a
    /// safety pad ("Too large to summarize"), failed after two retries, returned only whitespace,
    /// or took more than 60 seconds with its retries. Dropping this ends the attempt with nothing
    /// stored. Errors with [`FileSummaryError::Storage`] when the outcome cannot be stored, or
    /// [`FileSummaryError::Count`] when the server's tokenizer cannot count the request, which
    /// says nothing about the file, so nothing is stored.
    pub async fn regenerate(
        &self,
        session_id: &str,
        file: &FileToSummarize,
    ) -> Result<FileSummary> {
        let key = (session_id.to_owned(), file.content_hash.clone());
        match self.ctx.file_summaries.claim_or_wait(&key).await {
            Maker::Caller(claim) => self.make(claim, file).await,
            Maker::Other(summary) => Ok(summary),
        }
    }

    /// The summary of each of `files` in `session_id`, by content hash. A file that has none yet
    /// is summarized as [`Self::regenerate`] does, and one being summarized is waited for, unless
    /// it already has a finished summary. Files are taken one at a time, and identical content
    /// once. Errors as [`Self::regenerate`] does, or with [`FileSummaryError::Storage`] when a
    /// summary cannot be read.
    pub async fn ensure_ready(
        &self,
        session_id: &str,
        files: &[FileToSummarize],
    ) -> Result<HashMap<String, FileSummary>> {
        let mut ready = HashMap::new();
        for file in files {
            if !ready.contains_key(&file.content_hash) {
                let summary = self.ready(session_id, file).await?;
                ready.insert(file.content_hash.clone(), summary);
            }
        }
        Ok(ready)
    }

    async fn ready(&self, session_id: &str, file: &FileToSummarize) -> Result<FileSummary> {
        let key = (session_id.to_owned(), file.content_hash.clone());
        if let Some(done @ FileSummary::Done(_)) = self.stored(&key).await? {
            return Ok(done);
        }
        let claim = match self.ctx.file_summaries.claim_or_wait(&key).await {
            Maker::Caller(claim) => claim,
            Maker::Other(summary) => return Ok(summary),
        };
        // Read again, since an attempt may have ended between the read above and the claim.
        match self.stored(&key).await? {
            Some(summary) => Ok(summary),
            None => self.make(claim, file).await,
        }
    }

    /// Makes the summary of `file`, which `claim` is for, and stores how that ended. The claim is
    /// held until the write is over, also when this is dropped meanwhile.
    async fn make(&self, claim: Claim, file: &FileToSummarize) -> Result<FileSummary> {
        let (session_id, content_hash) = claim.file.clone();
        tracing::info!(
            session_id,
            content_hash,
            body_bytes = file.body.len(),
            "files.summary.start"
        );
        let summary = match tokio::time::timeout(self.per_file_timeout, self.request(file)).await {
            Ok(summary) => summary?,
            Err(_) => {
                tracing::warn!(
                    session_id,
                    content_hash,
                    limit = ?self.per_file_timeout,
                    "files.summary.timeout"
                );
                FileSummary::Failed(format!("No summary after {:?}", self.per_file_timeout))
            }
        };
        tracing::info!(
            session_id,
            content_hash,
            done = matches!(summary, FileSummary::Done(_)),
            "files.summary.end"
        );
        let (basename, ended) = (file.basename.clone(), summary.clone());
        self.query(move |db| {
            db.store_file_summary(&session_id, &content_hash, &basename, &ended)?;
            claim.settle(ended);
            Ok(())
        })
        .await?;
        Ok(summary)
    }

    /// Errors with [`FileSummaryError::Count`] when the request cannot be counted.
    async fn request(&self, file: &FileToSummarize) -> Result<FileSummary> {
        let prompt = summary_prompt(&self.ctx.files.summary_prompt, &file.body);
        let tokens = self
            .ctx
            .token_counter
            .count_authoritative(&prompt)
            .await
            .map_err(|source| FileSummaryError::Count {
                basename: file.basename.clone(),
                source,
            })?;
        let budget = self
            .ctx
            .context_limit
            .saturating_sub(MAX_FILE_SUMMARY_TOKENS + SAFETY_PAD);
        if tokens > budget {
            tracing::info!(
                basename = %file.basename,
                tokens,
                budget,
                "files.summary.too_large"
            );
            return Ok(FileSummary::Failed(TOO_LARGE_TO_SUMMARIZE.to_owned()));
        }
        let client = self.ctx.summarization_client();
        Ok(match complete(&client, &prompt).await {
            Ok(summary) if summary.is_empty() => FileSummary::Failed(EMPTY_SUMMARY.to_owned()),
            Ok(summary) => FileSummary::Done(summary),
            Err(error) => {
                let failure = self.ctx.summary_request_failure(&client, &error);
                // Only the desktop app shows the reason, also of one that `admc` stored.
                FileSummary::Failed(failure.described(FrontEnd::DesktopApp))
            }
        })
    }
}

/// Runs `work` on the runtime's blocking pool. Errors with [`FileSummaryError::Storage`] when it
/// fails, or [`FileSummaryError::Interrupted`] when it does not finish.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> std::result::Result<T, DbError> + Send + 'static,
) -> Result<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(FileSummaryError::Interrupted)?
        .map_err(FileSummaryError::Storage)
}

fn summary_prompt(instruction: &str, body: &str) -> String {
    format!("--- FILE ---\n{body}\n--- END FILE ---\n\n{instruction}\n\nSummary:")
}

/// The trimmed text the server completes `prompt` with, asked for again at most twice. Errors with
/// the last attempt's error.
async fn complete(client: &ApiClient, prompt: &str) -> std::result::Result<String, ApiError> {
    let sampling = SamplingParams {
        temperature: SUMMARY_TEMPERATURE,
        max_tokens: MAX_FILE_SUMMARY_TOKENS as i64,
        ..SamplingParams::default()
    };
    let mut attempt = 1;
    loop {
        let error = match client
            .complete(prompt, SUMMARY_STOP_TOKENS, &sampling)
            .await
        {
            Ok(text) => return Ok(text.trim().to_owned()),
            Err(error) => error,
        };
        let retries = attempt <= SUMMARY_API_RETRIES;
        tracing::warn!(
            url = client.shown_completions_url(),
            attempt,
            retries,
            error = %error_chain(&error),
            "files.summary.api"
        );
        if !retries {
            return Err(error);
        }
        attempt += 1;
    }
}

#[cfg(test)]
mod tests {
    use std::pin::{Pin, pin};
    use std::task::Poll;

    use serde_json::json;
    use tokio::sync::mpsc;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use adamantine_core::config::Auth;
    use adamantine_protocol::tokenizer::{
        ServerTokenizeFlavor, ServerTokenizer, TokenCounter, TokenizerBackend,
    };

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

    fn done(summary: &str) -> FileSummary {
        FileSummary::Done(summary.to_owned())
    }

    fn failed(reason: &str) -> FileSummary {
        FileSummary::Failed(reason.to_owned())
    }

    fn stored(store: &Store) -> Option<FileSummary> {
        store
            .reader
            .file_summary(&store.session_id, &notes().content_hash)
            .expect("the summary is read")
    }

    fn seed(store: &Store, summary: &FileSummary) {
        store
            .reader
            .store_file_summary(
                &store.session_id,
                &notes().content_hash,
                "notes.md",
                summary,
            )
            .expect("the summary is stored");
    }

    fn reply(text: &str) -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_json(json!({ "choices": [{ "text": text }] }))
    }

    fn late(text: &str) -> ResponseTemplate {
        reply(text).set_delay(Duration::from_secs(30))
    }

    /// A server that answers completions with each of `responses` once, and then with the last.
    async fn answering(responses: &[ResponseTemplate]) -> MockServer {
        let server = MockServer::start().await;
        for (index, response) in responses.iter().enumerate() {
            let mock = Mock::given(method("POST"))
                .and(path("/v1/completions"))
                .respond_with(response.clone());
            if index + 1 < responses.len() {
                mock.up_to_n_times(1).mount(&server).await;
            } else {
                mock.mount(&server).await;
            }
        }
        server
    }

    async fn requests(server: &MockServer) -> usize {
        server
            .received_requests()
            .await
            .expect("requests are recorded")
            .iter()
            .filter(|request| request.url.path() == "/v1/completions")
            .count()
    }

    async fn wait_for_requests(server: &MockServer, count: usize) {
        while requests(server).await < count {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    async fn open(ctx: ChatContext) -> FileSummarizer {
        FileSummarizer::open(ctx).await.expect("the database opens")
    }

    /// Polls `future` once, and returns what that poll gave.
    async fn poll_once<F: Future>(mut future: Pin<&mut F>) -> Poll<F::Output> {
        std::future::poll_fn(move |cx| Poll::Ready(future.as_mut().poll(cx))).await
    }

    /// The summary [`notes`] is condensed with.
    async fn condensed_with(summarizer: &FileSummarizer, store: &Store) -> FileSummary {
        summarizer
            .ensure_ready(&store.session_id, &[notes()])
            .await
            .expect("the summaries are ready")
            .remove(&notes().content_hash)
            .expect("the file has a summary or a reason")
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

        let error = complete(&client, "a file").await.unwrap_err();

        assert!(
            matches!(&error, ApiError::HttpStatus { status: 429, body } if body == "rate limit"),
            "{error:?}"
        );
    }

    #[tokio::test]
    async fn a_refusal_from_the_summary_url_names_the_summary_setting() {
        let store = store();
        let server = answering(&[ResponseTemplate::new(404)]).await;
        let mut ctx = context(&store, &api_url(&server));
        ctx.summarization.api_url = Some(api_url(&server));

        let outcome = open(ctx)
            .await
            .regenerate(&store.session_id, &notes())
            .await
            .expect("the outcome is stored");

        let FileSummary::Failed(reason) = outcome else {
            panic!("a refused request gives no summary: {outcome:?}");
        };
        assert!(
            reason.contains("Correct the Summary API URL in Settings \u{203a} Generation."),
            "{reason}"
        );
    }

    #[tokio::test]
    async fn two_askers_at_once_cause_one_request_and_both_get_what_it_came_to() {
        for (response, sent, outcome) in [
            (reply(" new ").set_delay(SHORT_TIMEOUT), 1, done("new")),
            (
                ResponseTemplate::new(500).set_body_string("model crashed"),
                3,
                failed(
                    "The server failed: model crashed.\nHTTP status 500 from SERVER/completions",
                ),
            ),
        ] {
            let store = store();
            let server = answering(&[response]).await;
            let ctx = context(&store, &api_url(&server));
            let (viewer, condensing) = (open(ctx.clone()).await, open(ctx.clone()).await);
            let outcome = match outcome {
                FileSummary::Failed(reason) => {
                    FileSummary::Failed(reason.replace("SERVER", &api_url(&server)))
                }
                done => done,
            };

            let file = notes();
            let (asked, condensed) = tokio::join!(
                viewer.regenerate(&store.session_id, &file),
                condensed_with(&condensing, &store),
            );

            assert_eq!(asked.expect("the outcome is stored"), outcome);
            assert_eq!(condensed, outcome);
            assert_eq!(stored(&store), Some(outcome));
            assert_eq!(requests(&server).await, sent);
        }
    }

    #[tokio::test]
    async fn who_waits_for_a_dropped_attempt_makes_the_summary() {
        let store = store();
        let server = answering(&[late("unused"), reply("fresh")]).await;
        let ctx = context(&store, &api_url(&server));
        let (first, second) = (open(ctx.clone()).await, open(ctx.clone()).await);
        let session_id = store.session_id.clone();
        let dropped =
            tokio::spawn(async move { first.regenerate(&session_id, &notes()).await.map(drop) });
        wait_for_requests(&server, 1).await;
        let file = notes();
        let mut waiting = pin!(second.regenerate(&store.session_id, &file));
        assert!(poll_once(waiting.as_mut()).await.is_pending());

        dropped.abort();

        assert_eq!(waiting.await.expect("it is summarized"), done("fresh"));
        assert_eq!(stored(&store), Some(done("fresh")));
        assert_eq!(requests(&server).await, 2);
    }

    #[tokio::test]
    async fn a_panicked_attempt_frees_its_file() {
        let in_flight = SummariesInFlight::default();
        let file = ("session".to_owned(), "hash".to_owned());
        let maker = tokio::spawn({
            let (in_flight, file) = (in_flight.clone(), file.clone());
            async move {
                let _claim = in_flight.claim_or_wait(&file).await;
                panic!("the maker breaks");
            }
        });

        maker.await.expect_err("the maker panicked");

        assert!(matches!(
            in_flight.claim_or_wait(&file).await,
            Maker::Caller(_)
        ));
    }

    #[tokio::test]
    async fn an_attempt_dropped_while_its_outcome_is_written_is_still_waited_for() {
        let store = store();
        let server = answering(&[reply("unused")]).await;
        let ctx = context(&store, &api_url(&server));
        let too_small = open(ChatContext {
            context_limit: 0,
            ..ctx.clone()
        })
        .await;
        let file = notes();
        store
            .reader
            .execute_batch("BEGIN IMMEDIATE")
            .expect("the write lock is held");
        {
            let mut writing = pin!(too_small.regenerate(&store.session_id, &file));
            assert!(
                poll_once(writing.as_mut()).await.is_pending(),
                "the write waits on the lock"
            );
        }

        let next = open(ctx).await;
        let mut waiting = pin!(next.regenerate(&store.session_id, &file));
        assert!(poll_once(waiting.as_mut()).await.is_pending());
        store
            .reader
            .execute_batch("COMMIT")
            .expect("the write lock is released");

        let refused = failed(TOO_LARGE_TO_SUMMARIZE);
        assert_eq!(waiting.await.expect("the outcome is stored"), refused);
        assert_eq!(stored(&store), Some(refused));
        assert_eq!(requests(&server).await, 0);
    }

    #[tokio::test]
    async fn the_guard_is_held_until_a_write_given_up_on_has_closed_its_connection() {
        let store = store();
        let server = answering(&[reply("unused")]).await;
        let (guard, mut closed) = mpsc::channel(1);
        let too_small = open(ChatContext {
            context_limit: 0,
            connection_guard: Some(guard),
            ..context(&store, &api_url(&server))
        })
        .await;
        store
            .reader
            .execute_batch("BEGIN IMMEDIATE")
            .expect("the write lock is held");
        let file = notes();
        {
            let mut writing = pin!(too_small.regenerate(&store.session_id, &file));
            assert!(poll_once(writing.as_mut()).await.is_pending());
        }
        drop(too_small);

        assert!(poll_once(pin!(closed.recv())).await.is_pending());
        store
            .reader
            .execute_batch("COMMIT")
            .expect("the write lock is released");
        assert_eq!(closed.recv().await, None);
        assert_eq!(stored(&store), Some(failed(TOO_LARGE_TO_SUMMARIZE)));
    }

    #[tokio::test]
    async fn a_regeneration_replaces_a_finished_summary_only_when_it_succeeds() {
        for (response, outcome, kept) in [
            (reply("new"), done("new"), done("new")),
            (reply("  "), failed(EMPTY_SUMMARY), done("old")),
            (late("late"), failed("No summary after 200ms"), done("old")),
        ] {
            let store = store();
            let server = answering(&[response]).await;
            seed(&store, &done("old"));
            let mut summarizer = open(context(&store, &api_url(&server))).await;
            summarizer.per_file_timeout = SHORT_TIMEOUT;

            let ended = summarizer
                .regenerate(&store.session_id, &notes())
                .await
                .expect("the outcome is known");

            assert_eq!(ended, outcome);
            assert_eq!(stored(&store), Some(kept));
        }
    }

    #[tokio::test]
    async fn two_regenerations_of_a_finished_summary_cause_one_request() {
        let store = store();
        let server = answering(&[reply("new").set_delay(SHORT_TIMEOUT)]).await;
        seed(&store, &done("old"));
        let summarizer = open(context(&store, &api_url(&server))).await;
        let file = notes();

        let (first, second) = tokio::join!(
            summarizer.regenerate(&store.session_id, &file),
            summarizer.regenerate(&store.session_id, &file),
        );

        assert_eq!(first.expect("the summary is made"), done("new"));
        assert_eq!(second.expect("the summary is made"), done("new"));
        assert_eq!(requests(&server).await, 1);
    }

    #[tokio::test]
    async fn condensing_uses_a_finished_summary_at_once_while_it_is_made_again() {
        let store = store();
        let server = answering(&[late("unused")]).await;
        seed(&store, &done("old"));
        let summarizer = open(context(&store, &api_url(&server))).await;
        let file = notes();
        let mut regenerating = pin!(summarizer.regenerate(&store.session_id, &file));
        assert!(poll_once(regenerating.as_mut()).await.is_pending());

        assert_eq!(condensed_with(&summarizer, &store).await, done("old"));
    }

    #[tokio::test]
    async fn condensing_asks_nothing_for_a_failed_summary_and_a_regeneration_does() {
        let store = store();
        let server = answering(&[reply("new")]).await;
        seed(&store, &failed("old reason"));
        let summarizer = open(context(&store, &api_url(&server))).await;

        assert_eq!(
            condensed_with(&summarizer, &store).await,
            failed("old reason")
        );
        assert_eq!(requests(&server).await, 0);
        summarizer
            .regenerate(&store.session_id, &notes())
            .await
            .expect("the summary is made");

        assert_eq!(stored(&store), Some(done("new")));
    }

    #[tokio::test]
    async fn a_row_an_earlier_build_left_pending_is_summarized_at_once() {
        let store = store();
        let server = answering(&[reply("fresh")]).await;
        store
            .reader
            .execute_batch(&format!(
                "INSERT INTO file_summaries
                 SELECT '{}', '{}', 'notes.md', '', 'pending', updated_at, updated_at FROM sessions",
                store.session_id,
                notes().content_hash
            ))
            .expect("the row is stored");
        let summarizer = open(context(&store, &api_url(&server))).await;

        assert_eq!(condensed_with(&summarizer, &store).await, done("fresh"));
        assert_eq!(stored(&store), Some(done("fresh")));
    }

    #[tokio::test]
    async fn a_request_the_tokenizer_cannot_count_is_an_error_that_stores_nothing() {
        let store = store();
        let server = answering(&[reply("unused")]).await;
        Mock::given(method("POST"))
            .and(path("/tokenize"))
            .respond_with(ResponseTemplate::new(503).set_body_string("loading model"))
            .mount(&server)
            .await;
        let summarizer = open(ChatContext {
            token_counter: TokenCounter::new_with_backend(TokenizerBackend::Server(
                ServerTokenizer::new(
                    ApiClient::new(&api_url(&server), false, Auth::None),
                    ServerTokenizeFlavor::LlamaCpp,
                ),
            )),
            ..context(&store, &api_url(&server))
        })
        .await;

        let error = summarizer
            .ensure_ready(&store.session_id, &[notes()])
            .await
            .expect_err("the request cannot be counted");

        assert!(matches!(error, FileSummaryError::Count { .. }), "{error:?}");
        assert_eq!(stored(&store), None, "the file is summarized next time");
        assert_eq!(requests(&server).await, 0);
    }

    #[tokio::test]
    async fn progress_tells_a_summary_under_way_from_one_that_ended() {
        let store = store();
        let server = answering(&[late("unused")]).await;
        let summarizer = open(context(&store, &api_url(&server))).await;
        let file = notes();
        let progress = async || {
            let progress = summarizer
                .progress(&store.session_id, &file.content_hash)
                .await
                .expect("the summary is read");
            match progress {
                SummaryProgress::Absent => "absent".to_owned(),
                SummaryProgress::UnderWay(_) => "under way".to_owned(),
                SummaryProgress::Ended(summary) => format!("{summary:?}"),
            }
        };
        assert_eq!(progress().await, "absent");
        {
            let mut making = pin!(summarizer.regenerate(&store.session_id, &file));
            assert!(poll_once(making.as_mut()).await.is_pending());
            assert_eq!(progress().await, "under way");
            seed(&store, &failed("why"));
            assert_eq!(progress().await, "under way");
            seed(&store, &done("text"));
            assert_eq!(progress().await, "Done(\"text\")");
        }
        store
            .reader
            .execute_batch("DELETE FROM file_summaries")
            .expect("the row is deleted");
        assert_eq!(
            progress().await,
            "absent",
            "a dropped attempt leaves nothing"
        );
        seed(&store, &failed("why"));
        assert_eq!(progress().await, "Failed(\"why\")");
    }
}
