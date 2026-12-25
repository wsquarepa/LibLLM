//! The backend probe: the loaded model's name, the server's context size and its tokenizer,
//! delivered in order through the caller's bounded channel. The server's chat template is the
//! template-match probe's, in [`crate::server_template`].

use adamantine_protocol::client::ApiClient;
use adamantine_protocol::error::{ApiError, user_text};
use adamantine_protocol::tokenizer::TokenCounter;
use tokio::sync::mpsc;

use crate::chat::failure::refusal_words;

/// Results of the backend probe, consumed by the active interface.
pub enum StartupEvent {
    ModelFetched(Result<String, ApiError>),
    ServerContextSize(usize),
    TokenizerReloaded(TokenCounter),
}

async fn emit_backend_probe_events<E>(client: ApiClient, bg_tx: mpsc::Sender<E>)
where
    E: From<StartupEvent> + Send + 'static,
{
    let result = client.fetch_model_name().await;
    let models_ok = result.is_ok();
    let _ = bg_tx.send(StartupEvent::ModelFetched(result).into()).await;

    if !models_ok {
        return;
    }

    let token_counter = TokenCounter::new(client.clone()).await;
    let _ = bg_tx
        .send(StartupEvent::TokenizerReloaded(token_counter).into())
        .await;

    if let Some(server_ctx) = client.fetch_server_context_size().await {
        let _ = bg_tx
            .send(StartupEvent::ServerContextSize(server_ctx).into())
            .await;
    }
}

/// The outcome of asking a server for its model list with the current settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConnectionReport {
    Reachable {
        model: String,
    },
    /// `url` is the request that failed, without its login and query; `reason` carries the HTTP
    /// status with the server's whole answer, or the connection error.
    Failed {
        url: String,
        reason: String,
        /// Set when the server answered and refused the request.
        refusal: Option<ServerRefusal>,
    },
}

/// How a server refused a request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerRefusal {
    pub status: u16,
    /// The reason it gave, empty when it gave none that reads as a sentence.
    pub said: String,
}

/// Runs the model probe once against `client`. Unlike the startup probes it reports the failure,
/// so the user can tell a down server from a rejected key.
pub async fn test_connection(client: &ApiClient) -> ConnectionReport {
    match client.fetch_model_name().await {
        Ok(model) => ConnectionReport::Reachable { model },
        Err(error) => ConnectionReport::Failed {
            url: client.shown_models_url(),
            refusal: match &error {
                ApiError::HttpStatus { status, body } => Some(ServerRefusal {
                    status: *status,
                    said: refusal_words(body),
                }),
                _ => None,
            },
            reason: user_text(&error),
        },
    }
}

/// Runs the backend probe, emitting its results into the caller's bounded channel and awaiting
/// its capacity. The channel item type can wrap `StartupEvent` through `From<StartupEvent>`.
pub fn spawn_backend_probe<E>(client: ApiClient, bg_tx: mpsc::Sender<E>)
where
    E: From<StartupEvent> + Send + 'static,
{
    tokio::spawn(async move {
        emit_backend_probe_events(client, bg_tx).await;
    });
}

#[cfg(test)]
mod tests {
    use adamantine_core::config::Auth;
    use serde_json::json;
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    fn client(server: &MockServer, auth: Auth) -> ApiClient {
        ApiClient::new(&format!("{}/v1", server.uri()), false, auth)
    }

    #[tokio::test]
    async fn a_reachable_server_reports_its_model() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .and(header("authorization", "Bearer secret"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({ "data": [{ "id": "tiny" }] })),
            )
            .mount(&server)
            .await;

        let report = test_connection(&client(
            &server,
            Auth::Bearer {
                token: "secret".to_owned(),
            },
        ))
        .await;

        assert_eq!(
            report,
            ConnectionReport::Reachable {
                model: "tiny".to_owned()
            }
        );
    }

    #[tokio::test]
    async fn a_refusing_server_reports_the_request_url_and_status() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .respond_with(ResponseTemplate::new(401).set_body_string("no key"))
            .mount(&server)
            .await;

        let report = test_connection(&client(&server, Auth::None)).await;

        let ConnectionReport::Failed {
            url,
            reason,
            refusal,
        } = report
        else {
            panic!("a 401 was reported as reachable");
        };
        assert_eq!(url, format!("{}/v1/models", server.uri()));
        assert!(reason.contains("401"), "{reason}");
        assert_eq!(
            refusal,
            Some(ServerRefusal {
                status: 401,
                said: "no key".to_owned()
            })
        );
    }

    #[tokio::test]
    async fn a_refusal_gives_the_message_out_of_the_servers_json() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .respond_with(ResponseTemplate::new(500).set_body_json(
                serde_json::json!({ "error": { "code": 500, "message": "Internal error" } }),
            ))
            .mount(&server)
            .await;

        let report = test_connection(&client(&server, Auth::None)).await;

        let ConnectionReport::Failed {
            reason, refusal, ..
        } = report
        else {
            panic!("a 500 was reported as reachable");
        };
        assert!(reason.contains(r#""message":"Internal error""#), "{reason}");
        assert_eq!(
            refusal.map(|refusal| refusal.said).as_deref(),
            Some("Internal error")
        );
    }

    #[tokio::test]
    async fn an_unreachable_server_reports_the_request_url_and_the_error() {
        let client = ApiClient::new("http://127.0.0.1:9/v1", false, Auth::None);

        let report = test_connection(&client).await;

        let ConnectionReport::Failed {
            url,
            reason,
            refusal,
        } = report
        else {
            panic!("a closed port was reported as reachable");
        };
        assert_eq!(url, "http://127.0.0.1:9/v1/models");
        assert!(!reason.is_empty());
        assert_eq!(refusal, None);
    }
}
