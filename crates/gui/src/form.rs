//! The text input of Settings, which commits on Enter or blur.

use gpui::{App, AppContext as _, Context, Entity, Subscription, Window};
use gpui_component::input::{Input, InputEvent, InputState};

/// A single-line input that reports its text when the user presses Enter or leaves the field.
///
/// The owner decides whether the text is a change; the input does not remember what it last
/// committed.
pub struct CommitInput {
    state: Entity<InputState>,
    _commit: Subscription,
}

impl CommitInput {
    pub fn new<V: 'static>(
        masked: bool,
        window: &mut Window,
        cx: &mut Context<V>,
        on_commit: impl Fn(&mut V, String, &mut Window, &mut Context<V>) + 'static,
    ) -> Self {
        let state = cx.new(|cx| InputState::new(window, cx).masked(masked));
        let commit = cx.subscribe_in(
            &state,
            window,
            move |view, state, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                    let text = state.read(cx).text().to_string();
                    on_commit(view, text, window, cx);
                }
            },
        );
        Self {
            state,
            _commit: commit,
        }
    }

    pub fn text(&self, cx: &App) -> String {
        self.state.read(cx).text().to_string()
    }

    pub fn is_masked(&self, cx: &App) -> bool {
        self.state.read(cx).presentation().is_masked()
    }

    pub fn set_text(&self, text: &str, window: &mut Window, cx: &mut App) {
        self.state
            .update(cx, |state, cx| state.set_value(text.to_owned(), window, cx));
    }

    /// The input, which cannot be edited while `read_only`.
    pub(crate) fn element(&self, read_only: bool) -> Input {
        Input::new(&self.state).disabled(read_only)
    }
}
