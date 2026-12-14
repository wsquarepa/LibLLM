//! Rendering the turn prompt previews the Library's editors and details ask for.

use adamantine_app::chat::TokenizerState;
use adamantine_app::turn_prompt_preview::PreviewSource;
use adamantine_core::text::error_chain;
use gpui::{Context, Window};

use super::AppView;
use crate::chat_view::COUNT_DEBOUNCE;
use crate::library::turn_prompt_preview::{Pace, PreviewOutcome, PreviewSourceKind, PreviewWanted};
use crate::tokio_bridge;

const NO_CONNECTION: &str = "No preview while the app is not connected to a server.";

/// What a preview takes from the chat on the foreground before it renders off it.
struct PreviewStart<R> {
    source: PreviewSourceKind,
    /// Whether a session is shown, so the current chat could be chosen.
    chat_available: bool,
    tokenizer: TokenizerState,
    /// The preview being read, or `None` without a connection.
    reading: Option<R>,
}

impl AppView {
    /// Asks every preview pane on screen to render again, once changes have paused: the
    /// presets, the regex rules, the composer or the shown session behind the current chat may
    /// have changed.
    pub(super) fn refresh_turn_prompt_previews(&mut self, cx: &mut Context<Self>) {
        self.turn_prompt_previews.retain(|pane| {
            pane.update(cx, |pane, cx| pane.request(Pace::AfterPause, cx))
                .is_ok()
        });
    }

    /// Renders what `wanted` asks for, at its pace, and shows it in its pane. The
    /// current chat is rendered unless the sample was chosen or no session is open. A render
    /// asked for again replaces the one under way.
    pub(super) fn preview_turn_prompt(
        &mut self,
        wanted: &PreviewWanted,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pane) = wanted.preview.upgrade() else {
            return;
        };
        self.turn_prompt_previews
            .retain(|shown| shown.upgrade().is_some() && shown.entity_id() != pane.entity_id());
        self.turn_prompt_previews.push(wanted.preview.clone());
        let wanted = wanted.clone();
        let task = cx.spawn_in(window, async move |this, cx| {
            if wanted.pace == Pace::AfterPause {
                cx.background_executor().timer(COUNT_DEBOUNCE).await;
            }
            let Ok(PreviewStart {
                source,
                chat_available,
                tokenizer,
                reading,
            }) = this.update(cx, |view, cx| {
                let chat = view.chat.read(cx);
                let current = chat.preview_source(cx);
                let chat_available = current.is_some();
                let (kind, source) = match (wanted.source, current) {
                    (Some(PreviewSourceKind::Sample), _) | (_, None) => {
                        (PreviewSourceKind::Sample, PreviewSource::Sample)
                    }
                    (_, Some(current)) => (PreviewSourceKind::CurrentChat, current),
                };
                PreviewStart {
                    reading: chat.read_turn_prompt_preview(source, wanted.draft.clone(), cx),
                    source: kind,
                    chat_available,
                    tokenizer: chat.tokenizer_state(),
                }
            })
            else {
                return;
            };
            let result = match reading {
                None => Err(NO_CONNECTION.to_owned()),
                Some(reading) => match reading.await {
                    Ok(Ok(read)) => {
                        let rendering = this
                            .update(cx, |_, cx| tokio_bridge::spawn(cx, read.render(tokenizer)));
                        match rendering {
                            Ok(rendering) => rendering.await.map_err(|error| error_chain(&error)),
                            Err(_) => return,
                        }
                    }
                    Ok(Err(error)) => Err(error_chain(&error)),
                    Err(error) => Err(error_chain(&error)),
                },
            };
            match &result {
                Err(error) if error == NO_CONNECTION => {
                    tracing::debug!(result = "no_connection", "app_view.turn_prompt_preview");
                }
                Err(error) => tracing::warn!(error = %error, "app_view.turn_prompt_preview"),
                Ok(_) => {}
            }
            let outcome = PreviewOutcome {
                source,
                chat_available,
                result,
            };
            wanted
                .preview
                .update_in(cx, |pane, window, cx| pane.show(outcome, window, cx))
                .ok();
        });
        pane.update(cx, |pane, _| pane.run(task));
    }
}
