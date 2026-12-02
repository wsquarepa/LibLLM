//! The in-place system prompt draft.

use adamantine_core::system_prompt::SystemPrompt;
use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable as _, Render, Role,
    SharedString, Subscription, Window, div, prelude::*,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{ActiveTheme as _, Disableable as _, h_flex, v_flex};
use uuid::Uuid;

use super::detail::marked;
use super::sampling_editor::EditorEvent;
use super::usage_label;
use crate::long_text::{LongTextEvent, LongTextField, LongTextSelectors};

const EDITOR: &str = "system-prompt-editor";
const NAME: &str = "system-prompt-editor-name";
const ERROR: &str = "system-prompt-editor-error";
const USAGE: &str = "system-prompt-editor-usage";
const BODY_SELECTORS: LongTextSelectors = LongTextSelectors {
    field: "system-prompt-editor-body",
    expand: "system-prompt-editor-expand",
};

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

/// What an editor opens on: the draft, whether it is a built-in, and how many sessions link the
/// stored prompt, `None` for a draft that is not stored yet.
pub(super) struct EditorDraft {
    pub(super) draft: Draft,
    pub(super) builtin: bool,
    pub(super) usage: Option<usize>,
}

impl EditorDraft {
    /// A draft of a prompt that is not stored yet.
    pub(super) fn unsaved(draft: Draft) -> Self {
        Self {
            draft,
            builtin: false,
            usage: None,
        }
    }
}

pub(super) struct SystemPromptEditor {
    original: Draft,
    name: Entity<InputState>,
    body: Entity<LongTextField>,
    builtin: bool,
    usage: Option<usize>,
    saving: bool,
    error: Option<SharedString>,
    _subscriptions: [Subscription; 2],
}

impl EventEmitter<EditorEvent> for SystemPromptEditor {}

impl SystemPromptEditor {
    pub(super) fn new(
        EditorDraft {
            draft,
            builtin,
            usage,
        }: EditorDraft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let name = cx.new(|cx| {
            let mut input = InputState::new(window, cx);
            input.set_value(draft.name.clone(), window, cx);
            input
        });
        let body = cx
            .new(|cx| LongTextField::new(&draft.content, "Body", BODY_SELECTORS, None, window, cx));
        let name_changed = cx.subscribe(&name, |editor: &mut Self, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                editor.error = None;
                cx.notify();
            }
        });
        let body_resized = cx.subscribe(&body, |_, _, event: &LongTextEvent, cx| {
            if matches!(event, LongTextEvent::Resized) {
                cx.notify();
            }
        });
        Self {
            original: draft,
            name,
            body,
            builtin,
            usage,
            saving: false,
            error: None,
            _subscriptions: [name_changed, body_resized],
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
            content: self.body.read(cx).value(cx),
        }
    }

    pub(super) fn is_dirty(&self, cx: &App) -> bool {
        self.name.read(cx).value().as_str() != self.original.name
            || self.body.read(cx).value(cx) != self.original.content
    }

    pub(super) fn start_saving(&mut self, cx: &mut Context<Self>) {
        self.saving = true;
        self.body.update(cx, |body, cx| body.set_readonly(true, cx));
        self.error = None;
        cx.notify();
    }

    pub(super) fn fail(&mut self, message: String, cx: &mut Context<Self>) {
        self.saving = false;
        self.body
            .update(cx, |body, cx| body.set_readonly(false, cx));
        self.error = Some(message.into());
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
        let expanded = self.body.read(cx).is_expanded();
        v_flex()
            .debug_selector(|| EDITOR.to_owned())
            .size_full()
            .gap_3()
            .when(!expanded, |form| {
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
                        .when_some(self.usage, |field, usage| {
                            field.child(
                                div()
                                    .debug_selector(|| USAGE.to_owned())
                                    .text_sm()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(format!(
                                        "{} · changes apply from each one's next turn",
                                        usage_label(usage)
                                    )),
                            )
                        }),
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
            .child(self.body.clone())
            .when(!expanded, |form| {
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
