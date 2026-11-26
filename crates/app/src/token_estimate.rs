//! The input token estimate shown while a message is being typed.

use adamantine_protocol::client::ApiClient;
use adamantine_protocol::tokenizer::TokenCounter;
use tokio::sync::mpsc;

/// Counts tokens with the server's tokenize endpoint, or a character-based estimate when the
/// server offers none or stops answering.
#[derive(Clone)]
pub struct TokenEstimator {
    counter: TokenCounter,
}

impl TokenEstimator {
    /// Probes the server's tokenize endpoints once and keeps the one that answered. Awaits up to
    /// the probe timeout per endpoint, so call it off the UI thread.
    pub async fn new(client: ApiClient) -> Self {
        // The counter's background refresh is never used here, so nothing reads its updates.
        let (updates, _unread) = mpsc::channel(1);
        Self {
            counter: TokenCounter::new(client, updates).await,
        }
    }

    /// The token count of `text`. A failed server request is logged and answered with the
    /// character-based estimate instead.
    pub async fn estimate(&self, text: &str) -> usize {
        if text.is_empty() {
            return 0;
        }
        match self.counter.count_authoritative(text).await {
            Ok(count) => count,
            Err(error) => {
                tracing::warn!(error = %error, "token_estimate.fallback");
                self.counter.heuristic_count(text, 1)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use adamantine_core::config::Auth;
    use serde_json::json;
    use tokio::net::TcpListener;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    #[tokio::test]
    async fn the_server_count_is_used_when_the_server_tokenizes() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/tokenize"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({ "tokens": [1, 2, 3, 4, 5, 6, 7] })),
            )
            .mount(&server)
            .await;
        let client = ApiClient::new(&format!("{}/v1", server.uri()), false, Auth::None);

        let estimator = TokenEstimator::new(client).await;

        assert_eq!(estimator.estimate("some text").await, 7);
    }

    #[tokio::test]
    async fn an_unreachable_server_gets_the_character_estimate() {
        let unused = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("port is bound");
        let url = format!("http://{}/v1", unused.local_addr().expect("local address"));
        drop(unused);
        let estimator = TokenEstimator::new(ApiClient::new(&url, false, Auth::None)).await;

        // Ten characters per 33 tokens, rounded up, plus two per message: ceil(8 * 10 / 33) + 2.
        assert_eq!(estimator.estimate("abcdefgh").await, 5);
        assert_eq!(estimator.estimate("").await, 0);
    }
}
