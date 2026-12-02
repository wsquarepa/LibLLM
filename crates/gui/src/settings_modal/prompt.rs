//! The multiline text field of a summary prompt, which commits when it is left.

use gpui::{App, AppContext as _, Context, Entity, Pixels, Subscription, Window, px};
use gpui_component::input::{InputEvent, Textarea, TextareaState};

/// The height of the field while it shows a few lines, and while it is expanded.
const COLLAPSED_HEIGHT: Pixels = px(72.);
const EXPANDED_HEIGHT: Pixels = px(240.);

/// A multiline field that reports its text when the user leaves it. Enter adds a line, so unlike
/// [`CommitInput`](crate::form::CommitInput) it does not commit on Enter.
pub(super) struct PromptField {
    state: Entity<TextareaState>,
    expanded: bool,
    _commit: Subscription,
}

impl PromptField {
    pub(super) fn new<V: 'static>(
        window: &mut Window,
        cx: &mut Context<V>,
        on_commit: impl Fn(&mut V, String, &mut Window, &mut Context<V>) + 'static,
    ) -> Self {
        let state = cx.new(|cx| TextareaState::new(window, cx));
        let commit = cx.subscribe_in(
            &state,
            window,
            move |view, state, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::Blur) {
                    let text = state.read(cx).value().to_string();
                    on_commit(view, text, window, cx);
                }
            },
        );
        Self {
            state,
            expanded: false,
            _commit: commit,
        }
    }

    pub(super) fn text(&self, cx: &App) -> String {
        self.state.read(cx).value().to_string()
    }

    pub(super) fn set_text(&self, text: &str, window: &mut Window, cx: &mut App) {
        self.state
            .update(cx, |state, cx| state.set_value(text.to_owned(), window, cx));
    }

    pub(super) fn is_expanded(&self) -> bool {
        self.expanded
    }

    pub(super) fn toggle_expanded(&mut self) {
        self.expanded = !self.expanded;
    }

    pub(super) fn element(&self) -> Textarea {
        let height = if self.expanded {
            EXPANDED_HEIGHT
        } else {
            COLLAPSED_HEIGHT
        };
        Textarea::new(&self.state).h(height)
    }
}
