//! The long-text field of the editors and the Prompt chip: a multiline plain-text field capped
//! at about eight lines that scrolls, with a live token count under it and an Expand control
//! (button and Ctrl/Cmd+Shift+E) that enlarges it until Esc or Collapse.

use adamantine_protocol::tokenizer::HeuristicTokenizer;
use gpui::{
    App, AppContext as _, Context, DefiniteLength, Entity, EventEmitter, FocusHandle,
    Focusable as _, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Render,
    Styled as _, Subscription, Window, actions, div, prelude::FluentBuilder as _, relative,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Escape, InputEvent, Textarea, TextareaState};
use gpui_component::{ActiveTheme as _, h_flex, v_flex};

use crate::keyboard::LONG_TEXT_CONTEXT;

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
#[derive(Clone, Copy)]
pub(crate) struct LongTextSelectors {
    pub(crate) field: &'static str,
    pub(crate) expand: &'static str,
}

pub(crate) struct LongTextField {
    text: Entity<TextareaState>,
    label: &'static str,
    selectors: LongTextSelectors,
    /// How tall the field is while expanded, or `None` for as tall as its parent allows.
    expanded_height: Option<Pixels>,
    expanded: bool,
    readonly: bool,
    _subscription: Subscription,
}

impl EventEmitter<LongTextEvent> for LongTextField {}

impl LongTextField {
    pub(crate) fn new(
        value: &str,
        label: &'static str,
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
            label,
            selectors,
            expanded_height,
            expanded: false,
            readonly: false,
            _subscription: subscription,
        }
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

    pub(crate) fn set_readonly(&mut self, readonly: bool, cx: &mut Context<Self>) {
        self.readonly = readonly;
        cx.notify();
    }

    /// The live token count shown under the text.
    pub(crate) fn token_line(&self, cx: &App) -> String {
        // A deliberate estimate: the heuristic counts without a server round trip per edit. The
        // composer's probed `TokenCounter` gives exact counts when the server exposes a tokenizer,
        // and is the upgrade path if every long-text field should match the composer.
        let count = HeuristicTokenizer::standard().count(self.text.read(cx).value().as_str(), 0);
        format!("≈{count} tokens")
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
        let selectors = self.selectors;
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
            .child(div().child(self.label))
            .child(
                div()
                    .debug_selector(|| selectors.field.to_owned())
                    .when(fills, |field| field.flex_1().min_h_0())
                    .child(
                        Textarea::new(&self.text)
                            .readonly(self.readonly)
                            .aria_label(self.label)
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
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(tokens),
                    )
                    .child(
                        div().debug_selector(|| selectors.expand.to_owned()).child(
                            Button::new(selectors.expand)
                                .ghost()
                                .label(if self.expanded { "Collapse" } else { "Expand" })
                                .on_click(cx.listener(|field, _, window, cx| {
                                    field.toggle_expand(window, cx);
                                })),
                        ),
                    ),
            )
    }
}
