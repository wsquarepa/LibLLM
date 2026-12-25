//! The in-place Macro draft and its argument preview.

use adamantine_core::macros::{self, MacroError};
use adamantine_core::macros::{Macro, check_macro_name};
use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, Render, Subscription, Window, div,
    prelude::*,
};
use gpui_component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_component::{ActiveTheme as _, v_flex};

use super::detail::marked;
use super::editor::{DraftHead, EditorEvent, EditorId, LibraryEditor, Refusal, editor_page};
use super::request::{Draft, LibraryRequest};
use super::{Kind, LibraryEvent, PADDING};
use crate::dialog_controls::{field_label, room};
use crate::feedback_line::{Tone, feedback_line, kept_two_lines};
use crate::long_text::{LongTextEvent, LongTextField, LongTextSelectors};

/// Short enough to show whole in its two lines in the smallest window.
const TEMPLATE_HELP: &str =
    "{{1}} is the first word after the name, {{2..}} the second onwards, {{}} all of them.";
const EDITOR: &str = "macro-editor";
const PREVIEW_MAX_ROWS: usize = 12;
const TEMPLATE: LongTextSelectors =
    LongTextSelectors::new("macro-editor-template", "macro-editor-expand");

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MacroDraft {
    pub(crate) original_name: Option<String>,
    pub(crate) stored: Macro,
}

pub struct MacroEditor {
    original: MacroDraft,
    head: DraftHead,
    template: Entity<LongTextField>,
    arguments: Entity<InputState>,
    /// Why the template cannot expand, which leaves `preview_text` empty.
    template_error: Option<MacroError>,
    /// The expansion as plain text, whitespace kept, in a read-only field so it can be selected.
    preview_text: Entity<TextareaState>,
    _subscriptions: [Subscription; 2],
}

impl EventEmitter<EditorEvent> for MacroEditor {}

impl MacroEditor {
    pub(super) fn new(original: MacroDraft, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let head = DraftHead::new(&original.stored.name, "New macro", window, cx);
        let template = cx.new(|cx| {
            LongTextField::new(
                &original.stored.template,
                "Template",
                TEMPLATE,
                None,
                window,
                cx,
            )
        });
        let arguments = cx.new(|cx| InputState::new(window, cx));
        let template_changed = cx.subscribe_in(
            &template,
            window,
            |form: &mut Self, _, event, window, cx| match event {
                LongTextEvent::Changed => {
                    form.head.clear();
                    form.update_preview(window, cx);
                }
                LongTextEvent::Resized => cx.notify(),
                LongTextEvent::Blurred => {}
            },
        );
        let arguments_changed = cx.subscribe_in(
            &arguments,
            window,
            |form: &mut Self, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::Change) {
                    form.update_preview(window, cx);
                }
            },
        );
        let (expansion, template_error) = expand(&original.stored.template, "");
        let preview_text = cx.new(|cx| {
            let mut state = TextareaState::new(window, cx).auto_grow(1, PREVIEW_MAX_ROWS);
            state.set_value(expansion, window, cx);
            state
        });
        Self {
            template_error,
            preview_text,
            original,
            head,
            template,
            arguments,
            _subscriptions: [template_changed, arguments_changed],
        }
    }

    /// The text the preview field shows, or `None` while the template cannot expand.
    pub fn preview(&self, cx: &App) -> Option<String> {
        self.template_error
            .is_none()
            .then(|| self.preview_text.read(cx).value().to_string())
    }

    fn update_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (text, error) = expand(
            &self.template.read(cx).value(cx),
            &self.arguments.read(cx).value(),
        );
        self.template_error = error;
        if self.preview_text.read(cx).value().as_str() != text {
            self.preview_text
                .update(cx, |state, cx| state.set_value(text, window, cx));
        }
        cx.notify();
    }
}

/// What `template` expands to with `arguments`, or nothing and why it cannot.
fn expand(template: &str, arguments: &str) -> (String, Option<MacroError>) {
    match macros::expand(template, arguments) {
        Ok(text) => (text, None),
        Err(error) => (String::new(), Some(error)),
    }
}

impl LibraryEditor for MacroEditor {
    const KIND: Kind = Kind::Macro;

    type Stored = MacroDraft;

    fn head(&self) -> &DraftHead {
        &self.head
    }

    fn head_mut(&mut self) -> &mut DraftHead {
        &mut self.head
    }

    fn is_dirty(&self, cx: &App) -> bool {
        self.head.name(cx) != self.original.stored.name
            || self.template.read(cx).value(cx) != self.original.stored.template
    }

    fn save(
        &mut self,
        editor: EditorId,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<LibraryEvent, Refusal> {
        let name = self.head.name(cx);
        let template = self.template.read(cx).value(cx);
        check_macro_name(&name).map_err(|error| Refusal::Name(error.into(), error.to_string()))?;
        macros::validate(&template).map_err(|error| Refusal::Form(error.to_string()))?;
        let draft = MacroDraft {
            original_name: self.original.original_name.clone(),
            stored: Macro { name, template },
        };
        Ok(LibraryRequest::save(editor, Draft::Macro(draft)).into())
    }

    fn continue_on(&mut self, stored: MacroDraft) {
        self.head.stored_as(&stored.stored.name);
        self.original = stored;
    }

    fn collapse(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.template
            .update(cx, |field, cx| field.collapse(window, cx))
    }
}

impl Render for MacroEditor {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let error = self.template_error.as_ref().map(|error| {
            let selector = "macro-editor-template-error";
            feedback_line(selector, "Template", error.to_string(), Tone::Failed)
        });
        if self.template.read(cx).is_expanded() {
            let body = room().p(PADDING).child(self.template.clone());
            let notice = error.map(IntoElement::into_any_element);
            return editor_page(EDITOR, &self.head, body, notice, None, cx);
        }

        let about_template = error.unwrap_or_else(|| {
            let selector = "macro-editor-template-help";
            feedback_line(selector, "Template", TEMPLATE_HELP, Tone::Quiet)
        });
        // Without an input's frame on the fill of read-only text, so it does not look editable.
        let result = div().rounded(cx.theme().radius).bg(cx.theme().muted).child(
            Textarea::new(&self.preview_text)
                .aria_label("Result")
                .appearance(false)
                .readonly(true),
        );
        let fields = v_flex()
            .child(self.head.name_field())
            .child(
                v_flex()
                    .gap_1()
                    .child(self.template.clone())
                    .child(kept_two_lines(Some(about_template.two_lines()))),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(field_label("Try with arguments"))
                    .child(marked(
                        "macro-editor-arguments",
                        Input::new(&self.arguments).aria_label("Try with arguments"),
                    )),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(field_label("Result"))
                    .child(marked("macro-editor-preview", result)),
            );
        editor_page(EDITOR, &self.head, self.head.form(fields), None, None, cx)
    }
}
