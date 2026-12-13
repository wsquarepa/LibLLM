//! The in-place Macro draft and its argument preview.

use adamantine_core::macros::{self, MacroError};
use adamantine_core::macros::{Macro, check_macro_name};
use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, Render, SharedString, Subscription,
    Window, div, prelude::*,
};
use gpui_component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::v_flex;

use super::detail::marked;
use super::editor::{DraftHead, EditorEvent, EditorId, LibraryEditor, Refusal, editor_footer};
use super::{Kind, LibraryEvent, MacroRequest};
use crate::feedback_line::{Tone, beside, feedback_line};
use crate::long_text::{LongTextEvent, LongTextField, LongTextSelectors};

const TEMPLATE_ERROR: &str = "macro-editor-template-error";
const PREVIEW: &str = "macro-editor-preview";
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
    /// Why the template cannot expand, or `None` when `preview_text` holds its expansion.
    preview_error: Option<MacroError>,
    /// The expansion as plain text, whitespace kept, in a read-only field so it can be selected.
    preview_text: Entity<TextareaState>,
    _subscriptions: [Subscription; 2],
}

impl EventEmitter<EditorEvent> for MacroEditor {}

impl MacroEditor {
    pub(super) fn new(original: MacroDraft, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let head = DraftHead::new(&original.stored.name, "New macro", "", window, cx);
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
        let (preview_error, expansion) = match macros::expand(&original.stored.template, "") {
            Ok(text) => (None, text),
            Err(error) => (Some(error), String::new()),
        };
        let preview_text = cx.new(|cx| {
            let mut state = TextareaState::new(window, cx).auto_grow(1, PREVIEW_MAX_ROWS);
            state.set_value(expansion, window, cx);
            state
        });
        Self {
            preview_error,
            preview_text,
            original,
            head,
            template,
            arguments,
            _subscriptions: [template_changed, arguments_changed],
        }
    }

    /// The text the preview field shows, or `None` while it shows the template's error instead.
    pub fn preview(&self, cx: &App) -> Option<String> {
        self.preview_error
            .is_none()
            .then(|| self.preview_text.read(cx).value().to_string())
    }

    fn update_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let expanded = macros::expand(
            &self.template.read(cx).value(cx),
            &self.arguments.read(cx).value(),
        );
        match expanded {
            Ok(text) => {
                self.preview_error = None;
                if self.preview_text.read(cx).value().as_str() != text {
                    self.preview_text
                        .update(cx, |state, cx| state.set_value(text, window, cx));
                }
            }
            Err(error) => self.preview_error = Some(error),
        }
        cx.notify();
    }
}

impl LibraryEditor for MacroEditor {
    const KIND: Kind = Kind::Macro;

    type Stored = Macro;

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
        Ok(LibraryEvent::Macro(MacroRequest::Save(editor, draft)))
    }

    fn continue_on(&mut self, stored: Macro) {
        self.head.stored_as(&stored.name);
        self.original = MacroDraft {
            original_name: Some(stored.name.clone()),
            stored,
        };
    }

    fn collapse(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.template
            .update(cx, |field, cx| field.collapse(window, cx))
    }
}

impl Render for MacroEditor {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let template_error = self
            .preview_error
            .as_ref()
            .map(|error| error.to_string().into());
        let template = v_flex().gap_1().child(self.template.clone());
        let form = v_flex()
            .debug_selector(|| "macro-editor".to_owned())
            .size_full()
            .gap_3();
        let line = |selector: &'static str, title, error: SharedString| {
            feedback_line(selector, title, error, Tone::Failed, cx)
        };
        let beside_arguments = template_error
            .clone()
            .map(|error| line(TEMPLATE_ERROR, "Template", error));
        if self.template.read(cx).is_expanded() {
            return form.child(template.flex_1().min_h_0()).children(
                match self.head.error_line(cx) {
                    Some(refused) => Some(refused.into_any_element()),
                    None => beside_arguments.map(IntoElement::into_any_element),
                },
            );
        }

        // The field keeps its space under the error that stands for the expansion.
        let preview = div()
            .relative()
            .child(
                marked(
                    PREVIEW,
                    Textarea::new(&self.preview_text)
                        .aria_label("Preview")
                        .readonly(true),
                )
                .when(template_error.is_some(), |preview| preview.invisible()),
            )
            .children(template_error.map(|error| {
                div().absolute().inset_0().child(line(
                    "macro-editor-preview-error",
                    "Preview",
                    error,
                ))
            }));
        let page = self.head.page();
        let fields = v_flex()
            .gap_3()
            .child(self.head.name_field(div(), cx))
            .child(template)
            .child(
                v_flex()
                    .gap_1()
                    .child(beside(div().child("Try with arguments"), beside_arguments))
                    .child(marked(
                        "macro-editor-arguments",
                        Input::new(&self.arguments).aria_label("Try with arguments"),
                    ))
                    .child(preview),
            );
        form.child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(
                    div()
                        .id("macro-editor-scroll")
                        .size_full()
                        .track_scroll(page)
                        .overflow_y_scroll()
                        .child(fields),
                )
                .vertical_scrollbar(page),
        )
        .children(self.head.error_line(cx))
        .child(editor_footer(None, cx))
    }
}
