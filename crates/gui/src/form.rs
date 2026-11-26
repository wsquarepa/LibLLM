//! Building blocks shared by the settings view and the inspector's sampling form: a text input
//! that commits on Enter or blur, and a labelled row that says why a value is read-only.

use gpui::{
    App, AppContext as _, Context, Entity, InteractiveElement as _, ParentElement, SharedString,
    Styled, Subscription, Window, div,
};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{ActiveTheme as _, StyledExt as _, v_flex};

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

    fn element(&self, read_only: bool) -> Input {
        Input::new(&self.state).disabled(read_only)
    }
}

/// A label above `input`, and below it the reason the value cannot be edited when `locked_by`
/// is set. `selector` names the input's box so headless tests can find and click it.
pub fn field_row(
    label: &'static str,
    selector: &'static str,
    input: &CommitInput,
    locked_by: Option<SharedString>,
    cx: &App,
) -> gpui::Div {
    let row = v_flex()
        .gap_1()
        .child(div().text_sm().font_medium().child(label))
        .child(
            div()
                .debug_selector(|| selector.to_owned())
                .child(input.element(locked_by.is_some()).aria_label(label)),
        );
    match locked_by {
        Some(reason) => row.child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(reason),
        ),
        None => row,
    }
}
