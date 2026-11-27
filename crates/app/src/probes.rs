//! Backend discovery and ordered startup events delivered through the caller's bounded channel.

use adamantine_core::preset::{InstructPreset, Stored};
use adamantine_protocol::client::ApiClient;
use adamantine_protocol::tokenizer::{TokenCountUpdate, TokenCounter};
use tokio::sync::mpsc;
use uuid::Uuid;

/// Results of headless backend discovery, consumed by the active interface.
pub enum StartupEvent {
    ModelFetched(Result<String, String>),
    ServerContextSize(usize),
    TokenizerReloaded(TokenCounter),
    TemplateMatch {
        outcome: adamantine_core::preset::matching::MatchOutcome,
        server_template_hash: String,
    },
}

/// What the server's chat template is matched against.
pub struct TemplateCandidates {
    pub presets: Vec<Stored<InstructPreset>>,
    /// The instruct preset in use, which wins a tie.
    pub current: Uuid,
}

async fn emit_startup_probe_events<E>(
    client: ApiClient,
    tokenizer_tx: mpsc::Sender<TokenCountUpdate>,
    bg_tx: mpsc::Sender<E>,
    template_candidates: Option<TemplateCandidates>,
) where
    E: From<StartupEvent> + Send + 'static,
{
    let result = client.fetch_model_name().await;
    let models_ok = result.is_ok();
    let _ = bg_tx.send(StartupEvent::ModelFetched(result).into()).await;

    if !models_ok {
        return;
    }

    let token_counter = TokenCounter::new(client.clone(), tokenizer_tx).await;
    let _ = bg_tx
        .send(StartupEvent::TokenizerReloaded(token_counter).into())
        .await;

    if let Some(server_ctx) = client.fetch_server_context_size().await {
        let _ = bg_tx
            .send(StartupEvent::ServerContextSize(server_ctx).into())
            .await;
    }

    if let Some(candidates) = template_candidates
        && let Some(server_template) = client.fetch_server_chat_template().await
    {
        let outcome = adamantine_core::preset::matching::pick_best_match(
            &server_template,
            &candidates.presets,
            candidates.current,
        );
        let _ = bg_tx
            .send(
                StartupEvent::TemplateMatch {
                    outcome,
                    server_template_hash: adamantine_core::preset::matching::template_hash(
                        &server_template,
                    ),
                }
                .into(),
            )
            .await;
    }
}

/// The outcome of asking a server for its model list with the current settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConnectionReport {
    Reachable {
        model: String,
    },
    /// `url` is the request that failed; `reason` carries the HTTP status or the connection
    /// error.
    Failed {
        url: String,
        reason: String,
    },
}

/// Runs the model probe once against `client`. Unlike the startup probes it reports the failure,
/// so the user can tell a down server from a rejected key.
pub async fn test_connection(client: &ApiClient) -> ConnectionReport {
    match client.fetch_model_name().await {
        Ok(model) => ConnectionReport::Reachable { model },
        Err(reason) => ConnectionReport::Failed {
            url: format!("{}/models", client.base_url()),
            reason,
        },
    }
}

/// Emits startup results into the caller's bounded channel, awaiting its capacity.
/// The channel item type can wrap `StartupEvent` through `From<StartupEvent>`.
/// Without `template_candidates` the server's chat template is not asked for.
pub fn spawn_startup_probes<E>(
    client: ApiClient,
    tokenizer_tx: mpsc::Sender<TokenCountUpdate>,
    bg_tx: mpsc::Sender<E>,
    template_candidates: Option<TemplateCandidates>,
) where
    E: From<StartupEvent> + Send + 'static,
{
    tokio::spawn(async move {
        emit_startup_probe_events(client, tokenizer_tx, bg_tx, template_candidates).await;
    });
}

/// Emits the backend context size into the caller's bounded channel when available.
pub fn spawn_context_probe<E>(client: ApiClient, bg_tx: mpsc::Sender<E>)
where
    E: From<StartupEvent> + Send + 'static,
{
    tokio::spawn(async move {
        if let Some(server_ctx) = client.fetch_server_context_size().await {
            let _ = bg_tx
                .send(StartupEvent::ServerContextSize(server_ctx).into())
                .await;
        }
    });
}

#[cfg(test)]
mod tests {
    use adamantine_core::config::Auth;
    use adamantine_core::preset::matching::MatchOutcome;
    use adamantine_core::preset::{
        DEFAULT_INSTRUCT_PRESET_ID, builtin_instruct_presets, find_by_name,
    };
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

        let ConnectionReport::Failed { url, reason } = report else {
            panic!("a 401 was reported as reachable");
        };
        assert_eq!(url, format!("{}/v1/models", server.uri()));
        assert!(reason.contains("401"), "{reason}");
    }

    #[tokio::test]
    async fn an_unreachable_server_reports_the_request_url_and_the_error() {
        let client = ApiClient::new("http://127.0.0.1:9/v1", false, Auth::None);

        let report = test_connection(&client).await;

        let ConnectionReport::Failed { url, reason } = report else {
            panic!("a closed port was reported as reachable");
        };
        assert_eq!(url, "http://127.0.0.1:9/v1/models");
        assert!(!reason.is_empty());
    }

    #[tokio::test]
    async fn the_server_template_is_matched_to_a_preset_identity() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({ "data": [{ "id": "tiny" }] })),
            )
            .mount(&server)
            .await;
        let chatml = "{% for m in messages %}<|im_start|>{{ m.role }}\n{{ m.content }}<|im_end|>\n{% endfor %}{% if add_generation_prompt %}<|im_start|>assistant\n{% endif %}";
        Mock::given(method("GET"))
            .and(path("/props"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({ "chat_template": chatml })),
            )
            .mount(&server)
            .await;
        let presets = builtin_instruct_presets();
        let expected = find_by_name(&presets, "ChatML").unwrap().id;
        let (tokenizer_tx, _tokenizer_rx) = mpsc::channel(8);
        let (events_tx, mut events) = mpsc::channel::<StartupEvent>(8);

        spawn_startup_probes(
            client(&server, Auth::None),
            tokenizer_tx,
            events_tx,
            Some(TemplateCandidates {
                presets,
                current: DEFAULT_INSTRUCT_PRESET_ID,
            }),
        );

        let mut matched = None;
        while let Some(event) = events.recv().await {
            if let StartupEvent::TemplateMatch { outcome, .. } = event {
                matched = Some(outcome);
            }
        }
        assert!(
            matches!(matched, Some(MatchOutcome::Confident { preset, .. }) if preset == expected),
            "{matched:?}"
        );
    }
}
