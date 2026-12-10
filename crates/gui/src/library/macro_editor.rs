//! The in-place Macro draft and its argument preview.

use adamantine_core::macros::{self, MacroError};
use adamantine_core::macros::{Macro, check_macro_name};
use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable as _, Render,
    SharedString, Subscription, Window, div, prelude::*,
};
use gpui_component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::v_flex;

use super::detail::marked;
use super::editing::{EditorEvent, FooterSelectors, FormState, editor_error, editor_footer};
use crate::feedback_line::{Tone, beside, feedback_line};
use crate::long_text::{LongTextEvent, LongTextField, LongTextSelectors};

const NAME_ERROR: &str = "macro-editor-name-error";
const TEMPLATE_ERROR: &str = "macro-editor-template-error";
const PREVIEW: &str = "macro-editor-preview";
const PREVIEW_MAX_ROWS: usize = 12;
const TEMPLATE: LongTextSelectors =
    LongTextSelectors::new("macro-editor-template", "macro-editor-expand");
const FOOTER: FooterSelectors = FooterSelectors {
    cancel: "macro-editor-cancel",
    save: "macro-editor-save",
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MacroDraft {
    pub(crate) original_name: Option<String>,
    pub(crate) stored: Macro,
}

pub(crate) struct MacroEditor {
    original: MacroDraft,
    name: Entity<InputState>,
    template: Entity<LongTextField>,
    arguments: Entity<InputState>,
    /// Why the template cannot expand, or `None` when `preview_text` holds its expansion.
    preview_error: Option<MacroError>,
    /// The expansion as plain text, whitespace kept, in a read-only field so it can be selected.
    preview_text: Entity<TextareaState>,
    saving: bool,
    name_error: Option<SharedString>,
    save_error: Option<SharedString>,
    _subscriptions: [Subscription; 3],
}

impl EventEmitter<EditorEvent> for MacroEditor {}

impl MacroEditor {
    pub(super) fn new(original: MacroDraft, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = cx.new(|cx| {
            let mut state = InputState::new(window, cx);
            state.set_value(original.stored.name.clone(), window, cx);
            state
        });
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
        let name_changed = cx.subscribe(&name, |form: &mut Self, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                form.name_error = None;
                cx.notify();
            }
        });
        let template_changed = cx.subscribe_in(
            &template,
            window,
            |form: &mut Self, _, event, window, cx| match event {
                LongTextEvent::Changed => form.update_preview(window, cx),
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
            name,
            template,
            arguments,
            saving: false,
            name_error: None,
            save_error: None,
            _subscriptions: [name_changed, template_changed, arguments_changed],
        }
    }

    pub(super) fn title(&self) -> &str {
        if self.original.stored.name.is_empty() {
            "New macro"
        } else {
            &self.original.stored.name
        }
    }

    pub(super) fn initial_focus(&self, cx: &App) -> FocusHandle {
        self.name.read(cx).focus_handle(cx)
    }

    pub(super) fn is_dirty(&self, cx: &App) -> bool {
        self.name.read(cx).value().as_str() != self.original.stored.name
            || self.template.read(cx).value(cx) != self.original.stored.template
    }

    pub(super) fn collapse(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.template
            .update(cx, |field, cx| field.collapse(window, cx))
    }

    /// The text the preview field shows, or `None` while it shows the template's error instead.
    pub(super) fn preview(&self, cx: &App) -> Option<String> {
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

    pub(super) fn prepare_save(&mut self, cx: &mut Context<Self>) -> Option<MacroDraft> {
        let name = self.name.read(cx).value().to_string();
        let template = self.template.read(cx).value(cx);
        self.name_error = check_macro_name(&name)
            .err()
            .map(|error| error.to_string().into());
        self.save_error = None;
        cx.notify();
        if self.name_error.is_some() || macros::validate(&template).is_err() {
            return None;
        }
        self.saving = true;
        self.template
            .update(cx, |field, cx| field.set_readonly(true, cx));
        Some(MacroDraft {
            original_name: self.original.original_name.clone(),
            stored: Macro { name, template },
        })
    }

    pub(super) fn fail(&mut self, message: String, at_name: bool, cx: &mut Context<Self>) {
        self.saving = false;
        self.template
            .update(cx, |field, cx| field.set_readonly(false, cx));
        if at_name {
            self.name_error = Some(message.into());
        } else {
            self.save_error = Some(message.into());
        }
        cx.notify();
    }
}

impl Render for MacroEditor {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = if self.saving {
            FormState::Saving
        } else {
            FormState::Editing
        };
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
            return form
                .child(template.flex_1().min_h_0())
                .children(beside_arguments);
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
        form.child(
            div()
                .id("macro-editor-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scrollbar()
                .child(
                    v_flex()
                        .gap_3()
                        .child(
                            v_flex()
                                .gap_1()
                                .child(beside(
                                    div().child("Name"),
                                    self.name_error.clone().map(|error| {
                                        feedback_line(NAME_ERROR, "Name", error, Tone::Failed, cx)
                                    }),
                                ))
                                .child(marked(
                                    "macro-editor-name",
                                    Input::new(&self.name)
                                        .aria_label("Name")
                                        .readonly(self.saving),
                                )),
                        )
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
                        )
                        .children(editor_error(
                            "macro-editor-error",
                            self.save_error.clone(),
                            cx,
                        )),
                ),
        )
        .child(editor_footer(FOOTER, None, state, cx))
    }
}
