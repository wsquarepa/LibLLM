//! The in-place system prompt draft.

use adamantine_core::system_prompt::SystemPrompt;
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Render, Subscription, Window, div, prelude::*,
};
use gpui_component::{ActiveTheme as _, v_flex};
use uuid::Uuid;

use super::editor::{
    DraftHead, EditorEvent, EditorId, LibraryEditor, Refusal, editor_page, long_text,
};
use super::request::{Draft, LibraryRequest};
use super::{Kind, LibraryEvent, PADDING, session_count};
use crate::dialog_controls::room;
use crate::long_text::{LongTextField, LongTextSelectors};

pub const SYSTEM_PROMPT_EDITOR_SELECTOR: &str = "system-prompt-editor";
pub const SYSTEM_PROMPT_USAGE_SELECTOR: &str = "system-prompt-editor-usage";
const BODY_SELECTORS: LongTextSelectors =
    LongTextSelectors::new("system-prompt-editor-body", "system-prompt-editor-expand");

/// The source of a system prompt draft.
#[derive(Clone, Copy)]
pub enum SystemPromptEditorStart {
    New,
    Stored(Uuid),
    Duplicate(Uuid),
}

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
    _body_changes: Subscription,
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
        let head = DraftHead::new(&draft.name, "New system prompt", window, cx);
        let (body, body_changes) = long_text(&draft.content, "Prompt", BODY_SELECTORS, window, cx);
        Self {
            original: draft,
            head,
            body,
            builtin,
            usage,
            _body_changes: body_changes,
        }
    }
}

/// Who a save of a stored prompt reaches, when `sessions` sessions link it.
fn usage_notice(sessions: usize) -> String {
    let possessive = if sessions == 1 { "its" } else { "their" };
    format!(
        "Changes apply to {} from {possessive} next turn.",
        session_count(sessions)
    )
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

    fn request(&self, editor: EditorId, cx: &App) -> Result<LibraryEvent, Refusal> {
        let draft = SystemPromptDraft {
            id: self.original.id,
            name: self.head.name(cx),
            content: self.body.read(cx).value(cx),
        };
        Ok(LibraryRequest::save(editor, Draft::SystemPrompt(draft)).into())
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
        let body = if self.body.read(cx).is_expanded() {
            room().p(PADDING).child(self.body.clone())
        } else {
            let usage = self.usage.filter(|&usage| usage > 0).map(|usage| {
                div()
                    .debug_selector(|| SYSTEM_PROMPT_USAGE_SELECTOR.to_owned())
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(usage_notice(usage))
            });
            // A built-in's name cannot change, so its form has no field for it; the header names it.
            let fields = if self.builtin {
                v_flex().children(usage)
            } else {
                v_flex().child(self.head.name_field().children(usage))
            };
            self.head.form(fields.child(self.body.clone()))
        };
        editor_page(
            SYSTEM_PROMPT_EDITOR_SELECTOR,
            &self.head,
            body,
            None,
            None,
            cx,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_usage_notice_counts_one_session_and_several() {
        assert_eq!(
            usage_notice(1),
            "Changes apply to 1 session from its next turn."
        );
        assert_eq!(
            usage_notice(3),
            "Changes apply to 3 sessions from their next turn."
        );
    }
}
