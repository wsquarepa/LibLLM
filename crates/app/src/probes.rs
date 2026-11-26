//! Backend discovery and ordered startup events delivered through the caller's bounded channel.

use adamantine_protocol::client::ApiClient;
use adamantine_protocol::tokenizer::{TokenCountUpdate, TokenCounter};
use tokio::sync::mpsc;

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

async fn emit_startup_probe_events<E>(
    client: ApiClient,
    tokenizer_tx: mpsc::Sender<TokenCountUpdate>,
    bg_tx: mpsc::Sender<E>,
    cli_override_template_set: bool,
    current_preset_name: String,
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

    if !cli_override_template_set
        && let Some(server_template) = client.fetch_server_chat_template().await
    {
        let instruct_dir = adamantine_config::instruct_presets_dir();
        let presets: Vec<adamantine_core::preset::InstructPreset> =
            adamantine_core::preset::list_instruct_preset_names(&instruct_dir)
                .into_iter()
                .map(|n| adamantine_core::preset::resolve_instruct_preset(&n, &instruct_dir))
                .collect();
        let outcome = adamantine_core::preset::matching::pick_best_match(
            &server_template,
            &presets,
            &current_preset_name,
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

/// Emits startup results into the caller's bounded channel, awaiting its capacity.
/// The channel item type can wrap `StartupEvent` through `From<StartupEvent>`.
pub fn spawn_startup_probes<E>(
    client: ApiClient,
    tokenizer_tx: mpsc::Sender<TokenCountUpdate>,
    bg_tx: mpsc::Sender<E>,
    cli_override_template_set: bool,
    current_preset_name: String,
) where
    E: From<StartupEvent> + Send + 'static,
{
    tokio::spawn(async move {
        emit_startup_probe_events(
            client,
            tokenizer_tx,
            bg_tx,
            cli_override_template_set,
            current_preset_name,
        )
        .await;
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
