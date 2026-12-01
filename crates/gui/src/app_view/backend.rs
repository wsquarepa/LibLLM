//! The connection to the backend: the startup probes, what they report, and the chat pane's
//! connection settings.

use adamantine_app::chat::{ChatConnection, ServerReports};
use adamantine_app::probes::{self, StartupEvent};
use adamantine_app::settings::EffectiveConnectionConfig;
use adamantine_core::text::error_chain;
use adamantine_protocol::client::ApiClient;
use adamantine_protocol::tokenizer::TokenCounter;
use gpui::{Context, Task};
use tokio::sync::mpsc;

use super::AppView;
use crate::tokio_bridge;

const PROBE_EVENT_CAPACITY: usize = 16;

const TOKENIZER_UPDATE_CAPACITY: usize = 1;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ModelStatus {
    #[default]
    Pending,
    Ready(String),
    Failed(String),
}

/// What the last backend probe reported.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BackendState {
    pub model: ModelStatus,
    pub context_size: Option<usize>,
}

impl AppView {
    pub fn backend(&self) -> &BackendState {
        &self.backend
    }

    /// Gives the chat pane its current connection settings. The chat reads `config.toml` and
    /// resolves sampling when each request starts, and takes its prompt presets from the
    /// library read here. Without an open database, as while a passkey change re-keys it or a
    /// restore replaces it and nothing else may use it, the chat has no connection.
    pub(super) fn connect_chat(&mut self, cx: &mut Context<Self>) {
        let connection = match (
            self.session.open.as_ref(),
            self.client.clone(),
            self.session.presets.as_ref(),
        ) {
            (Some(open), Some(client), Some(presets)) => presets.as_ref().map(|presets| {
                Some(ChatConnection {
                    config_path: adamantine_config::config_path(),
                    presets: presets.clone(),
                    client,
                    sampling_overrides: self.flags.sampling.clone(),
                    database_path: open.directory.database_path(),
                    database_key: open.keys.as_ref().map(|keys| keys.db_key().clone()),
                    server: ServerReports {
                        token_counter: self.token_counter.clone(),
                        context_size: self.backend.context_size,
                    },
                })
            }),
            _ => Ok(None),
        };
        self.chat.update(cx, |chat, cx| match connection {
            Ok(connection) => chat.connect(connection, cx),
            Err(error) => {
                tracing::error!(error = %error_chain(&**error), "app_view.chat_presets");
                chat.disconnect(error_chain(&**error), cx);
            }
        });
    }

    /// Probes the backend of `connection` through `client`, unless the latest probe already
    /// asked about this connection. What an earlier probe learned is forgotten.
    pub(super) fn probe_new_connection(
        &mut self,
        connection: &EffectiveConnectionConfig,
        client: ApiClient,
        cx: &mut Context<Self>,
    ) {
        if self.probed_connection.as_ref() == Some(connection) {
            return;
        }
        self.probed_connection = Some(connection.clone());
        self.backend = BackendState::default();
        self.set_token_counter(None, cx);
        self.probe = Some(self.probe_backend(client, cx));
        cx.notify();
    }

    fn set_token_counter(&mut self, counter: Option<TokenCounter>, cx: &mut Context<Self>) {
        self.token_counter = counter;
        self.chat
            .update(cx, |chat, _| chat.forget_tokenizer_failure());
    }

    /// Runs the application crate's startup probes against `client` on the tokio runtime, folds
    /// each event into the view as it arrives, and then keeps applying the counts the reported
    /// token counter refreshes in the background. The task ends once that counter is dropped.
    fn probe_backend(&mut self, client: ApiClient, cx: &mut Context<Self>) -> Task<()> {
        let (events_tx, mut events_rx) = mpsc::channel(PROBE_EVENT_CAPACITY);
        let (tokenizer_tx, mut tokenizer_rx) = mpsc::channel(TOKENIZER_UPDATE_CAPACITY);
        // The probes call `tokio::spawn`, so they must be started from inside the runtime.
        // No template candidates are passed because the root view does not offer to switch presets.
        let launched = tokio_bridge::spawn(cx, async move {
            probes::spawn_startup_probes(client, tokenizer_tx, events_tx, None);
        });
        cx.spawn(async move |this, cx| {
            if let Err(error) = launched.await {
                tracing::error!(error = %error_chain(&error), "app_view.probe_launch");
                let reason = error_chain(&error);
                this.update(cx, |view, cx| {
                    view.backend.model = ModelStatus::Failed(reason);
                    cx.notify();
                })
                .ok();
                return;
            }
            loop {
                let applied = tokio::select! {
                    Some(event) = events_rx.recv() => {
                        this.update(cx, |view, cx| view.apply_startup_event(event, cx))
                    }
                    Some(update) = tokenizer_rx.recv() => this.update(cx, |view, _| {
                        if let Some(counter) = &view.token_counter {
                            counter.apply_update(update);
                        }
                    }),
                    else => return,
                };
                if applied.is_err() {
                    return;
                }
            }
        })
    }

    fn apply_startup_event(&mut self, event: StartupEvent, cx: &mut Context<Self>) {
        match event {
            StartupEvent::ModelFetched(Ok(name)) => self.backend.model = ModelStatus::Ready(name),
            StartupEvent::ModelFetched(Err(error)) => {
                self.backend.model = ModelStatus::Failed(error_chain(&error));
            }
            StartupEvent::ServerContextSize(size) => {
                self.backend.context_size = Some(size);
                self.connect_chat(cx);
            }
            StartupEvent::TokenizerReloaded(counter) => {
                self.set_token_counter(Some(counter), cx);
                self.connect_chat(cx);
            }
            StartupEvent::TemplateMatch { .. } => {}
        }
        cx.notify();
    }
}
