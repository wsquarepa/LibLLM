//! The in-place system prompt draft.

use adamantine_core::system_prompt::SystemPrompt;
use adamantine_protocol::tokenizer::HeuristicTokenizer;
use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable as _, Render, Role,
    SharedString, Subscription, Window, div, prelude::*, relative,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Escape, Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_component::{ActiveTheme as _, Disableable as _, h_flex, v_flex};
use uuid::Uuid;

use super::detail::marked;
use super::sampling_editor::EditorEvent;
use super::{ExpandPromptBody, system_prompts::usage_label};
use crate::keyboard::SYSTEM_PROMPT_BODY_CONTEXT;

const EDITOR: &str = "system-prompt-editor";
const NAME: &str = "system-prompt-editor-name";
const BODY: &str = "system-prompt-editor-body";
const ERROR: &str = "system-prompt-editor-error";
const EXPAND: &str = "system-prompt-editor-expand";

/// The source of a system prompt draft.
#[derive(Clone, Copy)]
pub enum SystemPromptEditorStart {
    New,
    Stored(Uuid),
    Duplicate(Uuid),
}

/// The in-place editor calls this after it has stored the prompt and left the editor.
pub type SystemPromptSaved = Box<dyn FnOnce(Uuid, &mut Window, &mut App)>;

#[derive(Clone, Default)]
pub(super) struct Draft {
    pub(super) id: Option<Uuid>,
    pub(super) name: String,
    pub(super) content: String,
}

pub(super) struct SystemPromptEditor {
    original: Draft,
    name: Entity<InputState>,
    body: Entity<TextareaState>,
    builtin: bool,
    usage: usize,
    expanded: bool,
    saving: bool,
    error: Option<SharedString>,
    _subscriptions: [Subscription; 2],
}

impl EventEmitter<EditorEvent> for SystemPromptEditor {}

impl SystemPromptEditor {
    pub(super) fn new(
        draft: Draft,
        builtin: bool,
        usage: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let name = cx.new(|cx| {
            let mut input = InputState::new(window, cx);
            input.set_value(draft.name.clone(), window, cx);
            input
        });
        let body = cx.new(|cx| {
            let mut input = TextareaState::new(window, cx).auto_grow(3, 8);
            input.set_value(draft.content.clone(), window, cx);
            input
        });
        let name_changed = cx.subscribe(&name, |editor: &mut Self, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                editor.error = None;
                cx.notify();
            }
        });
        let body_changed = cx.subscribe(&body, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        Self {
            original: draft,
            name,
            body,
            builtin,
            usage,
            expanded: false,
            saving: false,
            error: None,
            _subscriptions: [name_changed, body_changed],
        }
    }

    pub(super) fn title(&self) -> &str {
        if self.original.name.is_empty() {
            "New system prompt"
        } else {
            &self.original.name
        }
    }

    pub(super) fn initial_focus(&self, cx: &App) -> FocusHandle {
        if self.builtin {
            self.body.read(cx).focus_handle(cx)
        } else {
            self.name.read(cx).focus_handle(cx)
        }
    }

    pub(super) fn draft(&self, cx: &App) -> Draft {
        Draft {
            id: self.original.id,
            name: self.name.read(cx).value().to_string(),
            content: self.body.read(cx).value().to_string(),
        }
    }

    pub(super) fn is_dirty(&self, cx: &App) -> bool {
        self.name.read(cx).value().as_str() != self.original.name
            || self.body.read(cx).value().as_str() != self.original.content
    }

    pub(super) fn start_saving(&mut self, cx: &mut Context<Self>) {
        self.saving = true;
        self.error = None;
        cx.notify();
    }

    pub(super) fn fail(&mut self, message: String, cx: &mut Context<Self>) {
        self.saving = false;
        self.error = Some(message.into());
        cx.notify();
    }

    fn toggle_expand(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.expanded = !self.expanded;
        window.focus(&self.body.read(cx).focus_handle(cx), cx);
        cx.notify();
    }
}

impl From<SystemPrompt> for Draft {
    fn from(prompt: SystemPrompt) -> Self {
        Self {
            id: Some(prompt.id),
            name: prompt.name,
            content: prompt.content,
        }
    }
}

impl Render for SystemPromptEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Local counts estimate tokens without sending the draft to the server. A model
        // tokenizer running locally could provide exact counts.
        let count = HeuristicTokenizer::standard().count(self.body.read(cx).value().as_str(), 0);
        let body = v_flex()
            .id("system-prompt-body")
            .key_context(SYSTEM_PROMPT_BODY_CONTEXT)
            .gap_2()
            .when(self.expanded, |body| body.flex_1().min_h_0())
            .on_action(cx.listener(|editor, _: &ExpandPromptBody, window, cx| {
                editor.toggle_expand(window, cx);
            }))
            .capture_action(cx.listener(|editor, _: &Escape, window, cx| {
                if editor.expanded {
                    editor.toggle_expand(window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(div().child("Body"))
            .child(
                div()
                    .debug_selector(|| BODY.to_owned())
                    .when(self.expanded, |field| field.flex_1().min_h_0())
                    .child(
                        Textarea::new(&self.body)
                            .readonly(self.saving)
                            .aria_label("Body")
                            .when(self.expanded, |input| input.h(relative(1.))),
                    ),
            )
            .child(
                h_flex()
                    .justify_between()
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("≈{count} tokens")),
                    )
                    .child(marked(
                        EXPAND,
                        Button::new(EXPAND)
                            .ghost()
                            .label(if self.expanded { "Collapse" } else { "Expand" })
                            .on_click(cx.listener(|editor, _, window, cx| {
                                editor.toggle_expand(window, cx);
                            })),
                    )),
            );
        v_flex()
            .debug_selector(|| EDITOR.to_owned())
            .size_full()
            .gap_3()
            .when(!self.expanded, |form| {
                form.child(
                    v_flex()
                        .gap_1()
                        .child(div().child("Name"))
                        .child(marked(
                            NAME,
                            Input::new(&self.name)
                                .aria_label("Name")
                                .readonly(self.builtin || self.saving),
                        ))
                        .child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child(format!(
                                    "{} · changes apply from each one's next turn",
                                    usage_label(self.usage)
                                )),
                        ),
                )
            })
            .when_some(self.error.clone(), |form, error| {
                form.child(
                    div()
                        .id(ERROR)
                        .debug_selector(|| ERROR.to_owned())
                        .role(Role::Alert)
                        .text_color(cx.theme().danger)
                        .child(error),
                )
            })
            .child(body)
            .when(!self.expanded, |form| {
                form.child(
                    h_flex()
                        .gap_2()
                        .justify_end()
                        .child(
                            Button::new("system-prompt-editor-cancel")
                                .secondary()
                                .disabled(self.saving)
                                .label("Cancel")
                                .on_click(cx.listener(|_, _, _, cx| cx.emit(EditorEvent::Cancel))),
                        )
                        .child(
                            Button::new("system-prompt-editor-save")
                                .primary()
                                .disabled(self.saving)
                                .label("Save")
                                .on_click(cx.listener(|_, _, _, cx| cx.emit(EditorEvent::Save))),
                        ),
                )
            })
    }
}
