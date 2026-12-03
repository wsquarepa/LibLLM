//! Rendering the turn prompt previews the Library's editors and details ask for.

use adamantine_app::turn_prompt_preview::PreviewSource;
use adamantine_core::text::error_chain;
use gpui::{Context, Window};

use super::AppView;
use crate::chat_view::COUNT_DEBOUNCE;
use crate::library::{PreviewOutcome, PreviewSourceKind, PreviewWanted};
use crate::tokio_bridge;

const NO_CONNECTION: &str = "No preview while the chat has no connection.";

impl AppView {
    /// Renders what `wanted` asks for once changes have paused, and shows it in its pane. The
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
        let wanted = wanted.clone();
        let task = cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(COUNT_DEBOUNCE).await;
            let Ok((source, chat_available, tokenizer, reading)) = this.update(cx, |view, cx| {
                let chat = view.chat.read(cx);
                let current = chat.preview_source(cx);
                let chat_available = current.is_some();
                let (kind, source) = match (wanted.source, current) {
                    (Some(PreviewSourceKind::Sample), _) | (_, None) => {
                        (PreviewSourceKind::Sample, PreviewSource::Sample)
                    }
                    (_, Some(current)) => (PreviewSourceKind::CurrentChat, current),
                };
                let reading = chat.read_turn_prompt_preview(source, wanted.draft.clone(), cx);
                (kind, chat_available, chat.tokenizer_state(), reading)
            }) else {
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
            if let Err(error) = &result {
                tracing::warn!(error = %error, "app_view.turn_prompt_preview");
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
