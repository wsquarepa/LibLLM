//! The long-text field of the editors and the Prompt chip: a multiline plain-text field capped
//! at about eight lines that scrolls, with a live token estimate for nonempty prompt text and an
//! Expand control (button and Ctrl/Cmd+Shift+E) that enlarges it until Esc or Collapse.

use adamantine_protocol::tokenizer::HeuristicTokenizer;
use gpui::{
    App, AppContext as _, Context, DefiniteLength, Entity, EventEmitter, FocusHandle,
    Focusable as _, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Render,
    SharedString, Styled as _, Subscription, Window, actions, div, prelude::FluentBuilder as _,
    relative,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Escape, InputEvent, Textarea, TextareaState};
use gpui_component::{ActiveTheme as _, h_flex, v_flex};

use crate::dialog_controls::field_label;
use crate::keyboard::LONG_TEXT_CONTEXT;
use crate::theme::type_scale::SUPPORTING_LINE_HEIGHT;

actions!(long_text, [ExpandLongText]);

const MIN_LINES: usize = 3;
const MAX_LINES: usize = 8;

/// What a [`LongTextField`] reports to the view that holds it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LongTextEvent {
    /// The text was edited.
    Changed,
    Blurred,
    /// The field was expanded or collapsed.
    Resized,
}

/// The names headless tests find a field's parts by.
#[derive(Clone)]
pub(crate) struct LongTextSelectors {
    pub(crate) field: SharedString,
    pub(crate) expand: SharedString,
}

impl LongTextSelectors {
    pub(crate) const fn new(field: &'static str, expand: &'static str) -> Self {
        Self {
            field: SharedString::new_static(field),
            expand: SharedString::new_static(expand),
        }
    }
}

pub(crate) struct LongTextField {
    text: Entity<TextareaState>,
    label: SharedString,
    selectors: LongTextSelectors,
    /// How tall the field is while expanded, or `None` for as tall as its parent allows.
    expanded_height: Option<Pixels>,
    expanded: bool,
    counts_tokens: bool,
    /// Whether the text is set in the code font, for text in which every space and symbol counts.
    code_font: bool,
    _subscription: Subscription,
}

impl EventEmitter<LongTextEvent> for LongTextField {}

impl LongTextField {
    pub(crate) fn new(
        value: &str,
        label: impl Into<SharedString>,
        selectors: LongTextSelectors,
        expanded_height: Option<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let text = cx.new(|cx| {
            let mut input = TextareaState::new(window, cx).auto_grow(MIN_LINES, MAX_LINES);
            input.set_value(value.to_owned(), window, cx);
            input
        });
        let subscription = cx.subscribe(&text, |_, _, event: &InputEvent, cx| match event {
            InputEvent::Change => {
                cx.emit(LongTextEvent::Changed);
                cx.notify();
            }
            InputEvent::Blur => cx.emit(LongTextEvent::Blurred),
            _ => {}
        });
        Self {
            text,
            label: label.into(),
            selectors,
            expanded_height,
            expanded: false,
            counts_tokens: true,
            code_font: false,
            _subscription: subscription,
        }
    }

    pub(crate) fn label(&self) -> &SharedString {
        &self.label
    }

    pub(crate) fn value(&self, cx: &App) -> String {
        self.text.read(cx).value().to_string()
    }

    pub(crate) fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.text.read(cx).focus_handle(cx)
    }

    pub(crate) fn is_expanded(&self) -> bool {
        self.expanded
    }

    /// Gives the field another label and selectors, for a field whose place in a list changed.
    pub(crate) fn rename(
        &mut self,
        label: SharedString,
        selectors: LongTextSelectors,
        cx: &mut Context<Self>,
    ) {
        self.label = label;
        self.selectors = selectors;
        cx.notify();
    }

    /// Sets the text in the code font, for a template or other text that is read symbol by symbol.
    pub(crate) fn use_code_font(&mut self) {
        self.code_font = true;
    }

    /// Omits token estimates for text that never enters the prompt.
    pub(crate) fn hide_token_count(&mut self) {
        self.counts_tokens = false;
    }

    /// The live token estimate, when this field counts tokens and has text.
    pub(crate) fn token_line(&self, cx: &App) -> Option<String> {
        let value = self.text.read(cx).value();
        if !self.counts_tokens || value.is_empty() {
            return None;
        }
        // A deliberate estimate: the heuristic counts without a server round trip per edit. The
        // composer's probed `TokenCounter` gives exact counts when the server exposes a tokenizer,
        // and is the upgrade path if every long-text field should match the composer.
        let count = HeuristicTokenizer::standard().count(value.as_str(), 0);
        Some(format!("≈{count} tokens"))
    }

    /// Replaces the text, collapsed, for a field that now shows another object's text. Leaves
    /// the keyboard focus where it is.
    pub(crate) fn show(&mut self, value: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.text
            .update(cx, |text, cx| text.set_value(value.to_owned(), window, cx));
        if self.expanded {
            self.expanded = false;
            cx.emit(LongTextEvent::Resized);
        }
        cx.notify();
    }

    /// Collapses the field, with the keyboard focus in it. Returns whether it was expanded.
    pub(crate) fn collapse(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let expanded = self.expanded;
        if expanded {
            self.toggle_expand(window, cx);
        }
        expanded
    }

    pub(crate) fn toggle_expand(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.expanded = !self.expanded;
        window.focus(&self.text.read(cx).focus_handle(cx), cx);
        cx.emit(LongTextEvent::Resized);
        cx.notify();
    }
}

impl Render for LongTextField {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = self.token_line(cx);
        let fills = self.expanded && self.expanded_height.is_none();
        let selectors = self.selectors.clone();
        let field = selectors.field.clone();
        v_flex()
            .id(selectors.field)
            .key_context(LONG_TEXT_CONTEXT)
            .gap_2()
            .when(fills, |body| body.flex_1().min_h_0())
            .on_action(cx.listener(|field, _: &ExpandLongText, window, cx| {
                field.toggle_expand(window, cx);
            }))
            .capture_action(cx.listener(|field, _: &Escape, window, cx| {
                if field.expanded {
                    field.toggle_expand(window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(field_label(self.label.clone()))
            .child(
                div()
                    .debug_selector(|| field.to_string())
                    .when(fills, |field| field.flex_1().min_h_0())
                    .child(
                        Textarea::new(&self.text)
                            .aria_label(self.label.clone())
                            .when(self.code_font, |input| {
                                input.font_family(cx.theme().mono_font_family.clone())
                            })
                            .when(self.expanded, |input| {
                                input.h(self
                                    .expanded_height
                                    .map_or(relative(1.), DefiniteLength::from))
                            }),
                    ),
            )
            .child(
                h_flex()
                    .justify_between()
                    .child(
                        div()
                            .min_h(SUPPORTING_LINE_HEIGHT)
                            .line_height(SUPPORTING_LINE_HEIGHT)
                            .text_sm()
                            .whitespace_nowrap()
                            .text_color(cx.theme().muted_foreground)
                            .children(tokens),
                    )
                    .child(
                        Button::new(selectors.expand.clone())
                            .debug_selector(|| selectors.expand.to_string())
                            .ghost()
                            .label(if self.expanded { "Collapse" } else { "Expand" })
                            .on_click(cx.listener(|field, _, window, cx| {
                                field.toggle_expand(window, cx);
                            })),
                    ),
            )
    }
}
