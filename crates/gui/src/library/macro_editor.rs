//! The in-place Macro draft and its argument preview.

use adamantine_core::macros::{self, MacroError};
use adamantine_core::macros::{Macro, check_macro_name};
use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable as _, Render,
    SharedString, Subscription, Window, div, prelude::*,
};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::text::TextViewState;
use gpui_component::v_flex;

use super::detail::marked;
use super::editing::{EditorEvent, FooterSelectors, FormState, editor_error, editor_footer};
use crate::detail_panel;
use crate::long_text::{LongTextEvent, LongTextField, LongTextSelectors};
use crate::markdown::prepare;

const NAME_ERROR: &str = "macro-editor-name-error";
const TEMPLATE_ERROR: &str = "macro-editor-template-error";
const PREVIEW: &str = "macro-editor-preview";
const TEMPLATE: LongTextSelectors = LongTextSelectors {
    field: "macro-editor-template",
    expand: "macro-editor-expand",
};
const FOOTER: FooterSelectors = FooterSelectors {
    cancel: "macro-editor-cancel",
    save: "macro-editor-save",
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MacroDraft {
    pub(crate) original_name: Option<String>,
    pub(crate) stored: Macro,
}

pub(super) struct MacroEditor {
    original: MacroDraft,
    name: Entity<InputState>,
    template: Entity<LongTextField>,
    arguments: Entity<InputState>,
    preview: Result<String, MacroError>,
    preview_markdown: Entity<TextViewState>,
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
        let template_changed =
            cx.subscribe(&template, |form: &mut Self, _, event, cx| match event {
                LongTextEvent::Changed => form.update_preview(cx),
                LongTextEvent::Resized => cx.notify(),
                LongTextEvent::Blurred => {}
            });
        let arguments_changed =
            cx.subscribe(&arguments, |form: &mut Self, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    form.update_preview(cx);
                }
            });
        let preview = macros::expand(&original.stored.template, "");
        let preview_markdown = cx.new(|cx| {
            let markdown = prepare(preview.as_deref().unwrap_or_default()).markdown;
            TextViewState::markdown(&markdown, cx)
        });
        Self {
            preview,
            preview_markdown,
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

    pub(super) fn preview(&self) -> Result<&str, &MacroError> {
        self.preview.as_deref()
    }

    fn update_preview(&mut self, cx: &mut Context<Self>) {
        let preview = macros::expand(
            &self.template.read(cx).value(cx),
            &self.arguments.read(cx).value(),
        );
        if let Ok(text) = &preview
            && self.preview.as_ref().ok() != Some(text)
        {
            let markdown = prepare(text).markdown;
            self.preview_markdown
                .update(cx, |state, cx| state.set_text(&markdown, cx));
        }
        self.preview = preview;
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = if self.saving {
            FormState::Saving
        } else {
            FormState::Editing
        };
        let template_error = self
            .preview
            .as_ref()
            .err()
            .map(|error| error.to_string().into());
        let template = v_flex()
            .gap_1()
            .child(self.template.clone())
            .children(editor_error(TEMPLATE_ERROR, template_error.clone(), cx));
        let form = v_flex()
            .debug_selector(|| "macro-editor".to_owned())
            .size_full()
            .gap_3();
        if self.template.read(cx).is_expanded() {
            return form.child(template.flex_1().min_h_0());
        }

        let preview = match self.preview() {
            Ok(_) => marked(
                PREVIEW,
                detail_panel::markdown_text(&self.preview_markdown, window, cx),
            )
            .into_any_element(),
            Err(_) => div()
                .children(editor_error(
                    "macro-editor-preview-error",
                    template_error,
                    cx,
                ))
                .into_any_element(),
        };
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
                                .child(div().child("Name"))
                                .child(marked(
                                    "macro-editor-name",
                                    Input::new(&self.name)
                                        .aria_label("Name")
                                        .readonly(self.saving),
                                ))
                                .children(editor_error(NAME_ERROR, self.name_error.clone(), cx)),
                        )
                        .child(template)
                        .child(
                            v_flex()
                                .gap_1()
                                .child(div().child("Try with arguments"))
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
