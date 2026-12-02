//! Accurate token counting against llama.cpp `/tokenize` or KoboldCPP
//! `/api/extra/tokencount`, with a heuristic fallback.

use std::num::NonZeroUsize;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use crate::error::{ApiError, Result};
use adamantine_core::text::error_chain;
use lru::LruCache;
use tokio::time::timeout;

use crate::client::ApiClient;

/// How long one tokenize request, a probe's or a count's, may take before it counts as failed.
pub const TOKENIZE_TIMEOUT: Duration = Duration::from_secs(5);

/// Awaits `count`, failing with [`ApiError::Timeout`] naming `request` once
/// [`TOKENIZE_TIMEOUT`] passes.
async fn within_tokenize_timeout(
    count: impl Future<Output = Result<usize>>,
    request: &str,
) -> Result<usize> {
    timeout(TOKENIZE_TIMEOUT, count).await.unwrap_or_else(|_| {
        Err(ApiError::Timeout(format!(
            "{request} timed out after {TOKENIZE_TIMEOUT:?}"
        )))
    })
}

/// Identifies which backend a `TokenCounter` is using. Exposed for UI prefix logic.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenizerKind {
    Server,
    Heuristic,
}

/// Which server-side tokenize endpoint a `ServerTokenizer` talks to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerTokenizeFlavor {
    /// llama.cpp `POST /tokenize` with `{content, add_special}` returning `{tokens: [...]}`.
    LlamaCpp,
    /// KoboldCPP `POST /api/extra/tokencount` with `{prompt}` returning `{value, ids}`.
    KoboldCpp,
}

impl ServerTokenizeFlavor {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::LlamaCpp => "llama_cpp",
            Self::KoboldCpp => "kobold_cpp",
        }
    }
}

/// Authoritative tokenizer that delegates to one of the supported server tokenize endpoints.
#[derive(Clone)]
pub struct ServerTokenizer {
    client: ApiClient,
    flavor: ServerTokenizeFlavor,
}

impl ServerTokenizer {
    pub fn new(client: ApiClient, flavor: ServerTokenizeFlavor) -> Self {
        Self { client, flavor }
    }

    pub fn flavor(&self) -> ServerTokenizeFlavor {
        self.flavor
    }

    pub async fn count(&self, text: &str) -> Result<usize> {
        match self.flavor {
            ServerTokenizeFlavor::LlamaCpp => self.client.tokenize(text, true).await,
            ServerTokenizeFlavor::KoboldCpp => self.client.tokenize_kobold(text).await,
        }
    }
}

/// Offline estimator using a fixed-point tokens-per-char ratio plus a per-message overhead.
/// `chars_numerator / chars_denominator` is a tokens-per-char multiplier
/// (e.g. 10/33 ≈ 0.303 tokens/char, equivalent to 3.3 chars/token).
/// The formula is `ceil(text.len() * chars_numerator / chars_denominator) + overhead_per_message * message_count`.
#[derive(Clone)]
pub struct HeuristicTokenizer {
    chars_numerator: u32,
    chars_denominator: u32,
    overhead_per_message: usize,
}

impl HeuristicTokenizer {
    pub fn new(chars_numerator: u32, chars_denominator: u32, overhead_per_message: usize) -> Self {
        assert!(chars_denominator > 0, "chars_denominator must be non-zero");
        Self {
            chars_numerator,
            chars_denominator,
            overhead_per_message,
        }
    }

    /// 3.3 chars per token + 2 per-message overhead, ceiling-divided in integer arithmetic.
    pub fn standard() -> Self {
        Self::new(10, 33, 2)
    }

    pub fn count(&self, text: &str, message_count: usize) -> usize {
        let chars = text.len() as u64;
        let num = self.chars_numerator as u64;
        let den = self.chars_denominator as u64;
        let content = (chars * num).div_ceil(den) as usize;
        content + self.overhead_per_message * message_count
    }
}

/// Internal backend dispatch. Kept non-public; `TokenCounter` is the external surface.
pub enum TokenizerBackend {
    Server(ServerTokenizer),
    Heuristic(HeuristicTokenizer),
}

impl TokenizerBackend {
    pub fn kind(&self) -> TokenizerKind {
        match self {
            Self::Server(_) => TokenizerKind::Server,
            Self::Heuristic(_) => TokenizerKind::Heuristic,
        }
    }

    /// Counts tokens in `text` using the active backend.
    ///
    /// The heuristic branch passes `message_count = 1` because every caller of
    /// `TokenCounter::count_authoritative` hands us a single already-assembled
    /// prompt string, which we account for as one logical message for overhead
    /// purposes. Multi-message heuristic estimates go through `heuristic_count`,
    /// which takes `message_count` directly.
    pub async fn count(&self, text: &str) -> Result<usize> {
        match self {
            Self::Server(s) => s.count(text).await,
            Self::Heuristic(h) => Ok(h.count(text, 1)),
        }
    }
}

const DEFAULT_CACHE_CAPACITY: usize = 512;

/// A poisoned lock means another thread panicked while holding it. The cache has no
/// cross-operation invariant a half-finished update could break, so recover the guard instead
/// of cascading the panic.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Facade over `TokenizerBackend` that caches authoritative counts by text. Clones are cheap
/// and share the cache.
#[derive(Clone)]
pub struct TokenCounter {
    backend: Arc<TokenizerBackend>,
    fallback: HeuristicTokenizer,
    cache: Arc<Mutex<LruCache<u64, usize>>>,
}

impl TokenCounter {
    /// Construct directly from a chosen backend. Used by tests and by `TokenCounter::new` once
    /// the startup probe decides which backend applies.
    pub fn new_with_backend(backend: TokenizerBackend) -> Self {
        #[expect(
            clippy::expect_used,
            reason = "DEFAULT_CACHE_CAPACITY is a non-zero constant"
        )]
        let capacity =
            NonZeroUsize::new(DEFAULT_CACHE_CAPACITY).expect("cache capacity must be non-zero");
        Self {
            backend: Arc::new(backend),
            fallback: HeuristicTokenizer::standard(),
            cache: Arc::new(Mutex::new(LruCache::new(capacity))),
        }
    }

    /// Probes server tokenize endpoints and picks the first one that succeeds: llama.cpp
    /// `/tokenize` first, then KoboldCPP `/api/extra/tokencount`. Falls back to
    /// `HeuristicTokenizer` when neither responds. Backend is fixed for the lifetime of
    /// this counter.
    pub async fn new(client: ApiClient) -> Self {
        let llama = ServerTokenizer::new(client.clone(), ServerTokenizeFlavor::LlamaCpp);
        let llama_probe =
            within_tokenize_timeout(llama.count("probe"), "llama.cpp /tokenize probe").await;
        let backend = match llama_probe {
            Ok(_) => {
                tracing::info!(
                    phase = "probe",
                    result = "ok",
                    kind = "server",
                    flavor = llama.flavor().as_str(),
                    "tokenizer.init"
                );
                TokenizerBackend::Server(llama)
            }
            Err(llama_err) => {
                let kobold = ServerTokenizer::new(client, ServerTokenizeFlavor::KoboldCpp);
                let kobold_probe = within_tokenize_timeout(
                    kobold.count("probe"),
                    "KoboldCPP /api/extra/tokencount probe",
                )
                .await;
                match kobold_probe {
                    Ok(_) => {
                        tracing::info!(
                            phase = "probe",
                            result = "ok",
                            kind = "server",
                            flavor = kobold.flavor().as_str(),
                            llama_error = %error_chain(&llama_err),
                            "tokenizer.init"
                        );
                        TokenizerBackend::Server(kobold)
                    }
                    Err(kobold_err) => {
                        tracing::warn!(
                            phase = "probe",
                            result = "fallback",
                            kind = "heuristic",
                            llama_error = %error_chain(&llama_err),
                            kobold_error = %error_chain(&kobold_err),
                            "tokenizer.init"
                        );
                        TokenizerBackend::Heuristic(HeuristicTokenizer::standard())
                    }
                }
            }
        };
        Self::new_with_backend(backend)
    }

    pub fn is_heuristic(&self) -> bool {
        self.backend.kind() == TokenizerKind::Heuristic
    }

    pub fn kind(&self) -> TokenizerKind {
        self.backend.kind()
    }

    /// When the active backend is a `ServerTokenizer`, returns which endpoint flavor it speaks.
    /// Returns `None` for the heuristic backend.
    pub fn server_flavor(&self) -> Option<ServerTokenizeFlavor> {
        match self.backend.as_ref() {
            TokenizerBackend::Server(s) => Some(s.flavor()),
            TokenizerBackend::Heuristic(_) => None,
        }
    }

    /// Returns a heuristic count for arbitrary text without touching the cache or backend.
    /// Used by the input-box render path.
    pub fn heuristic_count(&self, text: &str, message_count: usize) -> usize {
        self.fallback.count(text, message_count)
    }

    fn hash_key(text: &str) -> u64 {
        xxhash_rust::xxh3::xxh3_64(text.as_bytes())
    }

    /// Counts `text`, from the cache when it was counted before and otherwise with the backend.
    /// Fails with the backend's error, or with [`ApiError::Timeout`] when the backend has not
    /// answered within [`TOKENIZE_TIMEOUT`]; a failed count is not cached.
    pub async fn count_authoritative(&self, text: &str) -> Result<usize> {
        let key = Self::hash_key(text);
        if let Some(&n) = lock(&self.cache).get(&key) {
            return Ok(n);
        }
        let n = within_tokenize_timeout(self.backend.count(text), "tokenize request").await?;
        lock(&self.cache).put(key, n);
        Ok(n)
    }

    /// Counts `text` with the server's tokenizer, as [`Self::count_authoritative`] does, for a
    /// check that an estimate must not pass. Fails with [`ApiError::TokenizerUnavailable`]
    /// when the startup probe found no server tokenizer and the counter only estimates.
    pub async fn count_by_server(&self, text: &str) -> Result<usize> {
        if self.is_heuristic() {
            return Err(ApiError::TokenizerUnavailable);
        }
        self.count_authoritative(text).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[test]
    fn heuristic_matches_3_3_formula() {
        let t = HeuristicTokenizer::standard();
        // ceil(0 * 10 / 33) + 2 * 0 = 0
        assert_eq!(t.count("", 0), 0);
        // ceil(0 * 10 / 33) + 2 * 1 = 2
        assert_eq!(t.count("", 1), 2);
        // ceil(3 * 10 / 33) + 2 * 0 = ceil(30/33) = 1
        assert_eq!(t.count("abc", 0), 1);
        // ceil(5 * 10 / 33) + 2 * 1 = ceil(50/33) + 2 = 2 + 2 = 4
        assert_eq!(t.count("abcde", 1), 4);
        // ceil(33 * 10 / 33) + 2 * 0 = 10
        assert_eq!(t.count(&"a".repeat(33), 0), 10);
        // ceil(34 * 10 / 33) + 2 * 0 = ceil(340/33) = 11
        assert_eq!(t.count(&"a".repeat(34), 0), 11);
    }

    #[test]
    fn heuristic_tunable_overhead() {
        let t = HeuristicTokenizer::new(10, 33, 0);
        // no overhead; ceil(33 * 10 / 33) = 10
        assert_eq!(t.count(&"a".repeat(33), 1), 10);
    }

    #[tokio::test]
    async fn new_probes_server_and_selects_server_backend() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/tokenize"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "tokens": [1, 2]
            })))
            .mount(&server)
            .await;

        let base = format!("{}/v1", server.uri());
        let client = ApiClient::new(&base, false, adamantine_core::config::Auth::None);

        let counter = TokenCounter::new(client).await;
        assert_eq!(counter.kind(), TokenizerKind::Server);
        assert_eq!(
            counter.server_flavor(),
            Some(ServerTokenizeFlavor::LlamaCpp)
        );
    }

    #[tokio::test]
    async fn new_falls_through_to_kobold_when_llama_cpp_probe_fails() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/tokenize"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/extra/tokencount"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "value": 1,
                "ids": [42]
            })))
            .mount(&server)
            .await;

        let base = format!("{}/v1", server.uri());
        let client = ApiClient::new(&base, false, adamantine_core::config::Auth::None);

        let counter = TokenCounter::new(client).await;
        assert_eq!(counter.kind(), TokenizerKind::Server);
        assert_eq!(
            counter.server_flavor(),
            Some(ServerTokenizeFlavor::KoboldCpp)
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_count_the_server_does_not_answer_times_out() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/tokenize"))
            .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(3600)))
            .mount(&server)
            .await;
        let client = ApiClient::new(
            &format!("{}/v1", server.uri()),
            false,
            adamantine_core::config::Auth::None,
        );
        let counter = TokenCounter::new_with_backend(TokenizerBackend::Server(
            ServerTokenizer::new(client, ServerTokenizeFlavor::LlamaCpp),
        ));

        // Paused time jumps to the next timer whenever the runtime waits on the server, so the
        // count's own limit must fire before this longer one does.
        let counted = timeout(TOKENIZE_TIMEOUT * 2, counter.count_authoritative("text"))
            .await
            .expect("the count gives up within its own limit");

        assert!(matches!(counted, Err(ApiError::Timeout(_))), "{counted:?}");
    }

    #[tokio::test]
    async fn counting_by_server_fails_when_the_counter_only_estimates() {
        let counter = TokenCounter::new_with_backend(TokenizerBackend::Heuristic(
            HeuristicTokenizer::standard(),
        ));

        let error = counter.count_by_server("some text").await.unwrap_err();

        assert!(matches!(error, ApiError::TokenizerUnavailable), "{error:?}");
        assert_eq!(error.to_string(), "the server tokenizer is unavailable");
    }

    #[tokio::test]
    async fn counting_by_server_asks_the_server_tokenizer() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/tokenize"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "tokens": [1, 2, 3]
            })))
            .mount(&server)
            .await;
        let base = format!("{}/v1", server.uri());
        let client = ApiClient::new(&base, false, adamantine_core::config::Auth::None);
        let counter = TokenCounter::new_with_backend(TokenizerBackend::Server(
            ServerTokenizer::new(client, ServerTokenizeFlavor::LlamaCpp),
        ));

        assert_eq!(counter.count_by_server("some text").await.unwrap(), 3);
    }

    #[tokio::test]
    async fn new_falls_back_to_heuristic_when_probe_fails() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/tokenize"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;

        let base = format!("{}/v1", server.uri());
        let client = ApiClient::new(&base, false, adamantine_core::config::Auth::None);

        let counter = TokenCounter::new(client).await;
        assert_eq!(counter.kind(), TokenizerKind::Heuristic);
    }
}
