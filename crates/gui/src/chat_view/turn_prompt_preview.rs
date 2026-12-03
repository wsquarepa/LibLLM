//! What the turn prompt preview reads from the chat: the current chat's next prompt, read under
//! the same guard as the composer's count so a passkey change or a restore waits for it.

use adamantine_app::chat::{ChatError, TokenizerState};
use adamantine_app::turn_prompt_preview::{PresetDraft, PreviewRead, PreviewSource, read_preview};
use gpui::App;

use super::{ChatView, message_text};
use crate::tokio_bridge::{self, TokioBridgeError};

impl ChatView {
    /// The current chat as a preview source: the shown session as sending what is composed
    /// would extend it, as the composer counts it. `None` without a shown session.
    pub(crate) fn preview_source(&self, cx: &App) -> Option<PreviewSource> {
        Some(PreviewSource::CurrentChat {
            session_id: self.shown.as_ref()?.id.clone(),
            composed: message_text(&self.composer.read(cx).value()).to_owned(),
            editing: self.composer_edit_node(),
        })
    }

    /// Reads, off the foreground, the turn prompt preview of `source` with `draft`. `None`
    /// without a connection.
    pub(crate) fn read_turn_prompt_preview(
        &self,
        source: PreviewSource,
        draft: PresetDraft,
        cx: &App,
    ) -> Option<
        impl Future<Output = Result<Result<PreviewRead, ChatError>, TokioBridgeError>> + use<>,
    > {
        let connection = self.connection.clone()?;
        let reading = self.prompt_reads.guard();
        Some(tokio_bridge::spawn_blocking(cx, move || {
            let _reading = reading;
            let context = connection.read_context()?;
            read_preview(&context, &source, &draft)
        }))
    }

    /// Whether the tokenizer answered the last count, which the next count is asked with.
    pub(crate) fn tokenizer_state(&self) -> TokenizerState {
        self.tokenizer_state
    }
}
