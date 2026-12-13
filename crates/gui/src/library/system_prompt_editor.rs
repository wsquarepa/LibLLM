//! The in-place system prompt draft.

use std::rc::Rc;

use adamantine_core::system_prompt::SystemPrompt;
use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Render, Subscription, Window,
    div, prelude::*,
};
use gpui_component::input::Input;
use gpui_component::{ActiveTheme as _, v_flex};
use uuid::Uuid;

use super::editor::{
    DraftHead, EDITOR_ERROR_SELECTOR, EditorEvent, EditorId, LibraryEditor, Refusal, editor_footer,
};
use super::{Kind, LibraryEvent, SystemPromptRequest, usage_label};
use crate::feedback_line::{Tone, feedback_line};
use crate::long_text::{LongTextEvent, LongTextField, LongTextSelectors};

const EDITOR: &str = "system-prompt-editor";
const USAGE: &str = "system-prompt-editor-usage";
const BODY_SELECTORS: LongTextSelectors =
    LongTextSelectors::new("system-prompt-editor-body", "system-prompt-editor-expand");

/// The source of a system prompt draft.
#[derive(Clone, Copy)]
pub enum SystemPromptEditorStart {
    New,
    Stored(Uuid),
    Duplicate(Uuid),
}

/// The in-place editor calls this each time it has stored the prompt.
pub type SystemPromptSaved = Rc<dyn Fn(Uuid, &mut Window, &mut App)>;

/// What a save stores. `id` is `None` for a prompt that does not exist yet.
#[derive(Clone, Default, PartialEq)]
pub(crate) struct SystemPromptDraft {
    pub(crate) id: Option<Uuid>,
    pub(crate) name: String,
    pub(crate) content: String,
}

/// What an editor opens on: the draft, whether it is a built-in, and how many sessions link the
/// stored prompt, `None` for a draft that is not stored yet.
pub(super) struct EditorDraft {
    pub(super) draft: SystemPromptDraft,
    pub(super) builtin: bool,
    pub(super) usage: Option<usize>,
}

impl EditorDraft {
    /// A draft of a prompt that is not stored yet.
    pub(super) fn unsaved(draft: SystemPromptDraft) -> Self {
        Self {
            draft,
            builtin: false,
            usage: None,
        }
    }
}

pub(crate) struct SystemPromptEditor {
    original: SystemPromptDraft,
    head: DraftHead,
    body: Entity<LongTextField>,
    builtin: bool,
    usage: Option<usize>,
    /// Called each time the draft is stored.
    pub(super) on_saved: Option<SystemPromptSaved>,
    _body_events: Subscription,
}

impl EventEmitter<EditorEvent> for SystemPromptEditor {}

impl SystemPromptEditor {
    pub(super) fn new(
        EditorDraft {
            draft,
            builtin,
            usage,
        }: EditorDraft,
        on_saved: Option<SystemPromptSaved>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let head = DraftHead::new(&draft.name, "New system prompt", "", window, cx);
        let body = cx
            .new(|cx| LongTextField::new(&draft.content, "Body", BODY_SELECTORS, None, window, cx));
        let body_events = cx.subscribe(&body, |editor: &mut Self, _, event, cx| match event {
            LongTextEvent::Changed => {
                editor.head.clear();
                cx.notify();
            }
            LongTextEvent::Resized => cx.notify(),
            LongTextEvent::Blurred => {}
        });
        Self {
            original: draft,
            head,
            body,
            builtin,
            usage,
            on_saved,
            _body_events: body_events,
        }
    }
}

impl From<SystemPrompt> for SystemPromptDraft {
    fn from(prompt: SystemPrompt) -> Self {
        Self {
            id: Some(prompt.id),
            name: prompt.name,
            content: prompt.content,
        }
    }
}

impl LibraryEditor for SystemPromptEditor {
    const KIND: Kind = Kind::SystemPrompt;

    type Stored = SystemPromptDraft;

    fn head(&self) -> &DraftHead {
        &self.head
    }

    fn head_mut(&mut self) -> &mut DraftHead {
        &mut self.head
    }

    fn is_dirty(&self, cx: &App) -> bool {
        self.head.name(cx) != self.original.name
            || self.body.read(cx).value(cx) != self.original.content
    }

    fn save(
        &mut self,
        editor: EditorId,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<LibraryEvent, Refusal> {
        let draft = SystemPromptDraft {
            id: self.original.id,
            name: self.head.name(cx),
            content: self.body.read(cx).value(cx),
        };
        Ok(LibraryEvent::SystemPrompt(SystemPromptRequest::Save(
            editor, draft,
        )))
    }

    fn continue_on(&mut self, stored: SystemPromptDraft) {
        self.head.stored_as(&stored.name);
        self.original = stored;
    }

    fn initial_focus(&self, cx: &App) -> FocusHandle {
        if self.builtin {
            self.body.read(cx).focus_handle(cx)
        } else {
            self.head.focus_handle(cx)
        }
    }

    fn collapse(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.body.update(cx, |field, cx| field.collapse(window, cx))
    }
}

impl Render for SystemPromptEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let expanded = self.body.read(cx).is_expanded();
        // Beside Cancel and Save, which would move down for a line of its own: no part of this
        // form scrolls to make room for one.
        let error = self.head.error().map(|error| {
            let error = error.to_owned();
            feedback_line(EDITOR_ERROR_SELECTOR, "Save", error, Tone::Failed, cx).into_any_element()
        });
        v_flex()
            .debug_selector(|| EDITOR.to_owned())
            .size_full()
            .gap_3()
            .when(!expanded, |form| {
                form.child(
                    self.head
                        .name_field_as(
                            div(),
                            Input::new(self.head.input()).readonly(self.builtin),
                            cx,
                        )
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
            .child(self.body.clone())
            .map(|form| {
                if expanded {
                    form.children(error)
                } else {
                    form.child(editor_footer(error, cx))
                }
            })
    }
}
