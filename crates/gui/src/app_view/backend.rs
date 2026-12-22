//! The connection to the backend: the startup probes, what they report, and the chat pane's
//! connection settings.

use adamantine_app::chat::{ChatConnection, ServerReports};
use adamantine_app::probes::{self, StartupEvent};
use adamantine_core::sampling::SamplingOverrides;
use adamantine_core::text::error_chain;
use adamantine_protocol::client::ApiClient;
use adamantine_protocol::error::user_text;
use adamantine_protocol::tokenizer::TokenCounter;
use gpui::{Context, Task, Window};
use tokio::sync::mpsc;

use super::AppView;
use crate::tokio_bridge;

const PROBE_EVENT_CAPACITY: usize = 16;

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
        if let Some(error) = &self.settings_load_error {
            self.chat
                .update(cx, |chat, cx| chat.disconnect(error.clone(), cx));
            return;
        }
        let connection = match (
            self.session.open.as_ref(),
            self.client(cx).cloned(),
            self.session.library.as_ref(),
        ) {
            (Some(open), Some(client), Some(library)) => library.as_ref().map(|library| {
                Some(ChatConnection {
                    config_path: self.config_path(cx),
                    presets: library.presets.clone(),
                    client,
                    sampling_overrides: SamplingOverrides::default(),
                    database_path: open.directory.database_path(),
                    database_key: open.keys.as_ref().map(|keys| keys.db_key().clone()),
                    server: ServerReports {
                        token_counter: self.token_counter.clone(),
                        context_size: self.backend.context_size,
                    },
                    clock: self.process.clock.clone(),
                    file_summaries: open.file_summaries.clone(),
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

    /// Probes the backend of the connection in effect, unless the latest probe already asked about
    /// it. What an earlier probe learned is forgotten, the Server template match included.
    pub(super) fn probe_new_connection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings_load_error.is_some() {
            return;
        }
        let settings = self.settings.read(cx);
        if self.probed_connection.as_ref() == Some(settings.connection()) {
            return;
        }
        let client = settings.client().clone();
        self.probed_connection = Some(settings.connection().clone());
        self.forget_server_template(cx);
        self.start_backend_probe(client, window, cx);
    }

    /// Probes the latest probed connection again, unless that probe is still under way. A probe
    /// whose tokenize requests fail settles on the character estimate, which cannot fail, so a
    /// server without a tokenize endpoint is not probed again until the connection changes.
    /// The Server template is matched again only if the server now reports another model.
    pub(super) fn reprobe_backend(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let probing =
            self.token_counter.is_none() && !matches!(self.backend.model, ModelStatus::Failed(_));
        if probing {
            return;
        }
        if let Some(client) = self.client(cx).cloned() {
            self.start_backend_probe(client, window, cx);
        }
    }

    fn start_backend_probe(
        &mut self,
        client: ApiClient,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.backend = BackendState::default();
        self.set_token_counter(None, cx);
        self.probe = Some(self.probe_backend(client, window, cx));
        cx.notify();
    }

    /// Records a probe that could not ask for the model, so the chat estimates its counts and
    /// asks for another probe at the next.
    fn fail_model_probe(&mut self, reason: String, cx: &mut Context<Self>) {
        self.backend.model = ModelStatus::Failed(reason);
        self.chat.update(cx, |chat, _| chat.tokenizer_failed());
    }

    fn set_token_counter(&mut self, counter: Option<TokenCounter>, cx: &mut Context<Self>) {
        self.token_counter = counter;
        self.chat
            .update(cx, |chat, _| chat.forget_tokenizer_failure());
    }

    /// Runs the application crate's backend probe against `client` on the tokio runtime and
    /// folds each event into the view as it arrives. The task ends once the probe finishes.
    fn probe_backend(
        &mut self,
        client: ApiClient,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        let (events_tx, mut events_rx) = mpsc::channel(PROBE_EVENT_CAPACITY);
        // The probe calls `tokio::spawn`, so it must be started from inside the runtime.
        let launched = tokio_bridge::spawn(cx, async move {
            probes::spawn_backend_probe(client, events_tx);
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Err(error) = launched.await {
                tracing::error!(error = %error_chain(&error), "app_view.probe_launch");
                let reason = error_chain(&error);
                this.update(cx, |view, cx| {
                    view.fail_model_probe(reason, cx);
                    cx.notify();
                })
                .ok();
                return;
            }
            while let Some(event) = events_rx.recv().await {
                if this
                    .update_in(cx, |view, window, cx| {
                        view.apply_startup_event(event, window, cx);
                    })
                    .is_err()
                {
                    return;
                }
            }
        })
    }

    fn apply_startup_event(
        &mut self,
        event: StartupEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            StartupEvent::ModelFetched(Ok(name)) => {
                self.server_model_reported(&name, window, cx);
                self.backend.model = ModelStatus::Ready(name);
            }
            StartupEvent::ModelFetched(Err(error)) => {
                self.fail_model_probe(user_text(&error), cx);
            }
            StartupEvent::ServerContextSize(size) => {
                self.backend.context_size = Some(size);
                self.connect_chat(cx);
            }
            StartupEvent::TokenizerReloaded(counter) => {
                self.set_token_counter(Some(counter), cx);
                self.connect_chat(cx);
            }
        }
        cx.notify();
    }
}
