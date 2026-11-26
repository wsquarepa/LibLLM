//! Adapters from headless application operations to terminal view state.

use libllm_app::business::{self, JumpError};
use libllm_protocol::client::ApiClient;
use libllm_protocol::tokenizer::TokenCountUpdate;
use libllm_storage::search::SearchHit;
use tokio::sync::mpsc;

use super::{App, BackgroundEvent};

pub(super) fn load_active_persona(app: &mut App) {
    let persona = business::load_active_persona(app.session, app.db.as_ref());
    match persona {
        Some(persona) => {
            app.persona.active_name = Some(persona.name);
            app.persona.active_desc = Some(persona.persona);
        }
        None => {
            app.persona.active_name = None;
            app.persona.active_desc = None;
        }
    }
}

pub(super) fn rebuild_character_cards_cache(app: &mut App) {
    app.character.cards_cache = business::load_character_cards(app.session, app.db.as_ref());
}

pub(super) fn load_active_card_author_note(app: &mut App) {
    app.active_card_author_note =
        business::load_active_card_author_note(app.session, app.db.as_ref());
}

pub(crate) fn reinit_file_summarizer_after_failed_snapshot(app: &mut App) {
    let Some(existing) = app.file_summary.summarizer.take() else {
        return;
    };
    tracing::info!("tui.file_summarizer.reinit_after_failed_destroy_snapshot");
    app.file_summary.summarizer = Some(business::reload_file_summarizer(
        &existing,
        &app.config,
        &app.cli_overrides,
    ));
}

fn startup_event_sender(
    bg_tx: mpsc::Sender<BackgroundEvent>,
) -> mpsc::Sender<business::StartupEvent> {
    let (tx, mut rx) = mpsc::channel(64);
    tokio::spawn(async move {
        while let Some(event) = rx.recv().await {
            let event = match event {
                business::StartupEvent::ModelFetched(result) => {
                    BackgroundEvent::ModelFetched(result)
                }
                business::StartupEvent::ServerContextSize(size) => {
                    BackgroundEvent::ServerContextSize(size)
                }
                business::StartupEvent::TokenizerReloaded(counter) => {
                    BackgroundEvent::TokenizerReloaded(counter)
                }
                business::StartupEvent::TemplateMatch {
                    outcome,
                    server_template_hash,
                } => BackgroundEvent::TemplateMatch {
                    outcome,
                    server_template_hash,
                },
            };
            if bg_tx.send(event).await.is_err() {
                break;
            }
        }
    });
    tx
}

pub(super) fn spawn_startup_probes(
    client: ApiClient,
    tokenizer_tx: mpsc::Sender<TokenCountUpdate>,
    bg_tx: mpsc::Sender<BackgroundEvent>,
    cli_override_template_set: bool,
    current_preset_name: String,
) {
    business::spawn_startup_probes(
        client,
        tokenizer_tx,
        startup_event_sender(bg_tx),
        cli_override_template_set,
        current_preset_name,
    );
}

fn spawn_context_probe(client: ApiClient, bg_tx: mpsc::Sender<BackgroundEvent>) {
    business::spawn_context_probe(client, startup_event_sender(bg_tx));
}

pub(super) fn apply_config(app: &mut App) {
    let previous_connection =
        business::EffectiveConnectionConfig::from_config(&app.config, &app.cli_overrides);
    let runtime = business::load_runtime_reload_state(&app.cli_overrides);

    app.file_summary.summarizer = app.file_summary.summarizer.as_ref().map(|existing| {
        business::reload_file_summarizer(existing, &runtime.config, &app.cli_overrides)
    });

    app.instruct_preset = runtime.instruct_preset;
    app.reasoning_preset = runtime.reasoning_preset;
    app.stop_tokens = runtime.stop_tokens;
    app.sampling = runtime.sampling;
    app.summarize.enabled = runtime.summarization_enabled;
    app.context_mgr.set_token_limit(runtime.local_context_limit);
    app.theme = super::theme::resolve_theme(&runtime.config);
    app.config = runtime.config;
    app.invalidate_worldbook_cache();
    app.invalidate_chat_render_cache();

    if runtime.connection != previous_connection {
        app.client = runtime.connection.build_client();
        app.model_name = None;
        app.api_available = true;
        app.api_error.clear();
        spawn_startup_probes(
            app.client.clone(),
            app.tokenizer_tx.clone(),
            app.bg_tx.clone(),
            app.cli_overrides.template.is_some(),
            app.instruct_preset.name.clone(),
        );
    } else {
        spawn_context_probe(app.client.clone(), app.bg_tx.clone());
    }
}

pub(super) fn refresh_sidebar_ages(app: &mut App) {
    business::prepare_sidebar_entries(&mut app.sidebar.sessions);
    app.sidebar.cache = None;
    app.sidebar.age_refresh_at =
        std::time::Instant::now() + super::types::SIDEBAR_AGE_REFRESH_INTERVAL;
}

pub(super) fn refresh_sidebar(app: &mut App) {
    let sessions = business::refresh_sidebar(
        app.session,
        &app.save_mode,
        app.db.as_ref(),
        &app.character.cards_cache,
    );
    let current_id = app.save_mode.id().map(str::to_owned);

    let selected = current_id
        .and_then(|cid| sessions.iter().position(|s| s.id == cid))
        .unwrap_or(0);
    app.sidebar.sessions = sessions;
    app.sidebar.list_state.select(Some(selected));
    app.sidebar.cache = None;
    app.sidebar.age_refresh_at =
        std::time::Instant::now() + super::types::SIDEBAR_AGE_REFRESH_INTERVAL;
}

pub(super) fn jump_to_search_hit(app: &mut App<'_>, hit: &SearchHit) -> Result<(), JumpError> {
    if app.save_mode.id() != Some(hit.session_id.as_str()) {
        if !app.flush_session_before_transition() {
            return Err(JumpError::Save(anyhow::anyhow!(
                "save failed before search jump"
            )));
        }
        let loaded = business::load_search_session(app.db.as_ref(), &hit.session_id)?;
        app.discard_pending_session_save();
        *app.session = loaded;
        load_active_persona(app);
        app.invalidate_chat_caches();
        app.invalidate_worldbook_cache();
        app.save_mode.set_id(hit.session_id.clone());
        app.chat_scroll = 0;
        app.auto_scroll = true;
    }

    let previous_head = app.session.tree.head();
    let node_id = business::jump_to_search_hit(app.session, hit).inspect_err(|err| {
        if matches!(err, JumpError::MissingNode) {
            app.set_status(
                "Message no longer exists".to_owned(),
                super::StatusLevel::Warning,
            );
        }
    })?;
    if previous_head != Some(node_id) {
        app.autosave.dirty = true;
    }
    app.nav_cursor = Some(node_id);
    app.focus = super::Focus::Chat;
    app.search_dialog = None;
    app.set_status(
        format!("Jumped to {}", hit.session_display_name),
        super::StatusLevel::Info,
    );
    Ok(())
}
