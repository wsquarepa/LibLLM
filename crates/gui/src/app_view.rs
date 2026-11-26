//! The root view's state and its connection to the application crate's backend probes.

use adamantine_app::probes::{self, StartupEvent};
use adamantine_protocol::client::ApiClient;
use gpui::{Context, IntoElement, Render, Task, Window, div, prelude::*};
use tokio::sync::mpsc;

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

pub struct AppView {
    backend: BackendState,
}

impl Default for AppView {
    fn default() -> Self {
        Self::new()
    }
}

impl AppView {
    pub fn new() -> Self {
        Self {
            backend: BackendState::default(),
        }
    }

    pub fn backend(&self) -> &BackendState {
        &self.backend
    }

    /// Runs the application crate's startup probes against `client` on the tokio runtime and
    /// folds each event into [`BackendState`] as it arrives. The task completes once the probes
    /// have emitted everything and closed their channel.
    pub fn probe_backend(&mut self, client: ApiClient, cx: &mut Context<Self>) -> Task<()> {
        let (events_tx, mut events_rx) = mpsc::channel(PROBE_EVENT_CAPACITY);
        let (tokenizer_tx, _tokenizer_rx) = mpsc::channel(TOKENIZER_UPDATE_CAPACITY);
        // The probes call `tokio::spawn`, so they must be started from inside the runtime.
        // Template matching is skipped (`true`) because the root view manages no instruct presets.
        let launched = tokio_bridge::spawn(cx, async move {
            probes::spawn_startup_probes(client, tokenizer_tx, events_tx, true, String::new());
        });
        cx.spawn(async move |this, cx| {
            if let Err(error) = launched.await {
                tracing::error!(error = %error, "app_view.probe_launch");
                let reason = error.to_string();
                this.update(cx, |view, cx| {
                    view.backend.model = ModelStatus::Failed(reason);
                    cx.notify();
                })
                .ok();
                return;
            }
            while let Some(event) = events_rx.recv().await {
                let applied = this.update(cx, |view, cx| view.apply_startup_event(event, cx));
                if applied.is_err() {
                    return;
                }
            }
        })
    }

    fn apply_startup_event(&mut self, event: StartupEvent, cx: &mut Context<Self>) {
        match event {
            StartupEvent::ModelFetched(Ok(name)) => self.backend.model = ModelStatus::Ready(name),
            StartupEvent::ModelFetched(Err(reason)) => {
                self.backend.model = ModelStatus::Failed(reason);
            }
            StartupEvent::ServerContextSize(size) => self.backend.context_size = Some(size),
            StartupEvent::TokenizerReloaded(_) | StartupEvent::TemplateMatch { .. } => {}
        }
        cx.notify();
    }
}

impl Render for AppView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full()
    }
}
