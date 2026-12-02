//! The regex rule editor's form: a name, a pattern and replacement, the scopes and targets the
//! rule applies to, whether it is on, and a preview of the pattern and replacement on a sample
//! text that is never saved.

use std::collections::BTreeSet;

use adamantine_core::regex_rules::{RegexRule, RuleError, Scope, StoredRegexRule, Target};
use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable as _, Role,
    SharedString, Subscription, Window, div, prelude::*,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::checkbox::Checkbox;
use gpui_component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_component::{ActiveTheme as _, h_flex, v_flex};
use uuid::Uuid;

use super::editing::EditorEvent;
use super::regex_list::{scope_label, target_label};
use crate::theme::type_scale::SUPPORTING_SIZE;

pub const REGEX_EDITOR_SELECTOR: &str = "regex-editor";
pub const REGEX_EDITOR_NAME_SELECTOR: &str = "regex-editor-name";
pub const REGEX_EDITOR_PATTERN_SELECTOR: &str = "regex-editor-pattern";
pub const REGEX_EDITOR_PATTERN_ERROR_SELECTOR: &str = "regex-editor-pattern-error";
pub const REGEX_EDITOR_REPLACEMENT_SELECTOR: &str = "regex-editor-replacement";
pub const REGEX_EDITOR_ENABLED_SELECTOR: &str = "regex-editor-enabled";
pub const REGEX_EDITOR_SAMPLE_SELECTOR: &str = "regex-editor-sample";
pub const REGEX_EDITOR_PREVIEW_SELECTOR: &str = "regex-editor-preview";
pub const REGEX_EDITOR_ERROR_SELECTOR: &str = "regex-editor-error";
pub const REGEX_EDITOR_CANCEL_SELECTOR: &str = "regex-editor-cancel";
pub const REGEX_EDITOR_SAVE_SELECTOR: &str = "regex-editor-save";

const NEW_RULE_TITLE: &str = "New rule";
const PATTERN_HELP: &str = "Uses the Rust regex syntax. Start the pattern with (?i) to ignore \
    case, (?m) to let ^ and $ match at each line, or (?s) to let . match a new line. In the \
    replacement, $1 or ${name} inserts a captured group.";
const NO_SAMPLE: &str = "Type a sample text to see what the rule makes of it.";

/// Names a scope's checkbox so headless tests can click it.
pub fn regex_scope_selector(scope: Scope) -> &'static str {
    match scope {
        Scope::Display => "regex-editor-scope-display",
        Scope::PromptSend => "regex-editor-scope-prompt-send",
        Scope::PromptRecv => "regex-editor-scope-prompt-receive",
        Scope::Export => "regex-editor-scope-export",
    }
}

/// Names a target's checkbox so headless tests can click it.
pub fn regex_target_selector(target: Target) -> &'static str {
    match target {
        Target::User => "regex-editor-target-user",
        Target::Assistant => "regex-editor-target-assistant",
        Target::System => "regex-editor-target-system",
        Target::Summary => "regex-editor-target-summary",
    }
}

const SCOPES: [Scope; 4] = [
    Scope::Display,
    Scope::PromptSend,
    Scope::PromptRecv,
    Scope::Export,
];
const TARGETS: [Target; 4] = [
    Target::User,
    Target::Assistant,
    Target::System,
    Target::Summary,
];

/// What a save stores. `id` is `None` for a rule that does not exist yet. The default is an
/// unnamed new rule that is on and applies to what the chat displays of the assistant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RegexDraft {
    pub(crate) id: Option<Uuid>,
    pub(crate) rule: RegexRule,
}

impl Default for RegexDraft {
    fn default() -> Self {
        Self {
            id: None,
            rule: RegexRule {
                name: String::new(),
                pattern: String::new(),
                replacement: String::new(),
                scopes: BTreeSet::from([Scope::Display]),
                targets: BTreeSet::from([Target::Assistant]),
                enabled: true,
            },
        }
    }
}

impl From<StoredRegexRule> for RegexDraft {
    fn from(stored: StoredRegexRule) -> Self {
        Self {
            id: Some(stored.id),
            rule: stored.rule,
        }
    }
}

/// What the draft's pattern and replacement make of the sample text.
enum Preview {
    Result(String),
    /// Why the pattern does not compile.
    Invalid(SharedString),
}

pub struct RegexEditor {
    /// The draft as it started, which the form is compared with to tell whether it changed.
    original: RegexDraft,
    name: Entity<InputState>,
    pattern: Entity<InputState>,
    replacement: Entity<TextareaState>,
    /// Only ever previewed on; never part of the draft.
    sample: Entity<TextareaState>,
    scopes: BTreeSet<Scope>,
    targets: BTreeSet<Target>,
    enabled: bool,
    preview: Preview,
    /// Why the last save was refused.
    error: Option<SharedString>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<EditorEvent> for RegexEditor {}

impl RegexEditor {
    /// A form that starts as `original` and is unchanged until the user changes it.
    pub(super) fn new(original: RegexDraft, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let rule = &original.rule;
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("Rule name"));
        name.update(cx, |name, cx| name.set_value(rule.name.clone(), window, cx));
        let pattern = cx.new(|cx| InputState::new(window, cx).placeholder("Pattern"));
        pattern.update(cx, |pattern, cx| {
            pattern.set_value(rule.pattern.clone(), window, cx);
        });
        let replacement = cx.new(|cx| TextareaState::new(window, cx).auto_grow(2, 6));
        replacement.update(cx, |replacement, cx| {
            replacement.set_value(rule.replacement.clone(), window, cx);
        });
        let sample = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(3, 8)
                .placeholder("Sample text")
        });
        let subscriptions = vec![
            cx.subscribe(&name, |editor: &mut Self, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    editor.clear_error(cx);
                }
            }),
            cx.subscribe(&pattern, |editor: &mut Self, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    editor.refresh_preview(cx);
                }
            }),
            cx.subscribe(
                &replacement,
                |editor: &mut Self, _, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        editor.refresh_preview(cx);
                    }
                },
            ),
            cx.subscribe(&sample, |editor: &mut Self, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    editor.refresh_preview(cx);
                }
            }),
        ];
        let mut editor = Self {
            scopes: rule.scopes.clone(),
            targets: rule.targets.clone(),
            enabled: rule.enabled,
            original,
            name,
            pattern,
            replacement,
            sample,
            preview: Preview::Result(String::new()),
            error: None,
            _subscriptions: subscriptions,
        };
        editor.preview = editor.preview_of(cx);
        editor
    }

    pub(super) fn name_focus(&self, cx: &App) -> FocusHandle {
        self.name.read(cx).focus_handle(cx)
    }

    /// The name the rule started with, or that it is a new rule when it started unnamed.
    pub(super) fn title(&self) -> &str {
        if self.original.rule.name.is_empty() {
            NEW_RULE_TITLE
        } else {
            &self.original.rule.name
        }
    }

    /// The text the name field holds.
    pub fn name(&self, cx: &App) -> String {
        self.name.read(cx).value().to_string()
    }

    /// The text the pattern field holds.
    pub fn pattern(&self, cx: &App) -> String {
        self.pattern.read(cx).value().to_string()
    }

    /// The text the replacement field holds.
    pub fn replacement(&self, cx: &App) -> String {
        self.replacement.read(cx).value().to_string()
    }

    /// The text the sample field holds.
    pub fn sample(&self, cx: &App) -> String {
        self.sample.read(cx).value().to_string()
    }

    pub fn scopes(&self) -> &BTreeSet<Scope> {
        &self.scopes
    }

    pub fn targets(&self) -> &BTreeSet<Target> {
        &self.targets
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// Why the pattern does not compile.
    pub fn pattern_error(&self) -> Option<&str> {
        match &self.preview {
            Preview::Invalid(error) => Some(error),
            Preview::Result(_) => None,
        }
    }

    /// What the pattern and replacement make of the sample text, unless the pattern does not
    /// compile.
    pub fn preview(&self) -> Option<&str> {
        match &self.preview {
            Preview::Result(text) => Some(text),
            Preview::Invalid(_) => None,
        }
    }

    /// Why the last save was refused.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// The rule the form spells, with the name as typed.
    fn rule(&self, cx: &App) -> RegexRule {
        RegexRule {
            name: self.name(cx),
            pattern: self.pattern(cx),
            replacement: self.replacement(cx),
            scopes: self.scopes.clone(),
            targets: self.targets.clone(),
            enabled: self.enabled,
        }
    }

    pub(super) fn is_dirty(&self, cx: &App) -> bool {
        self.rule(cx) != self.original.rule
    }

    /// What the form spells, with the name trimmed, or why it cannot be saved.
    pub(super) fn draft(&self, cx: &App) -> Result<RegexDraft, RuleError> {
        let mut rule = self.rule(cx);
        rule.name = rule.name.trim().to_owned();
        rule.validate()?;
        Ok(RegexDraft {
            id: self.original.id,
            rule,
        })
    }

    pub(super) fn fail(&mut self, message: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.error = Some(message.into());
        cx.notify();
    }

    fn clear_error(&mut self, cx: &mut Context<Self>) {
        if self.error.take().is_some() {
            cx.notify();
        }
    }

    fn preview_of(&self, cx: &App) -> Preview {
        match self.rule(cx).preview(&self.sample(cx)) {
            Ok(text) => Preview::Result(text.into_owned()),
            Err(error) => Preview::Invalid(error.to_string().into()),
        }
    }

    /// Works out the pattern's compile error and the preview again, as the pattern, replacement
    /// or sample changed.
    fn refresh_preview(&mut self, cx: &mut Context<Self>) {
        self.preview = self.preview_of(cx);
        self.error = None;
        cx.notify();
    }

    fn toggle_scope(&mut self, scope: Scope, on: bool, cx: &mut Context<Self>) {
        if on {
            self.scopes.insert(scope);
        } else {
            self.scopes.remove(&scope);
        }
        self.clear_error(cx);
        cx.notify();
    }

    fn toggle_target(&mut self, target: Target, on: bool, cx: &mut Context<Self>) {
        if on {
            self.targets.insert(target);
        } else {
            self.targets.remove(&target);
        }
        self.clear_error(cx);
        cx.notify();
    }

    fn field(
        label: &'static str,
        selector: &'static str,
        input: impl IntoElement,
    ) -> impl IntoElement {
        v_flex()
            .gap_1()
            .child(div().text_sm().child(label))
            .child(div().debug_selector(|| selector.to_owned()).child(input))
    }

    fn hint(text: impl Into<SharedString>, cx: &App) -> gpui::Div {
        div()
            .text_size(SUPPORTING_SIZE)
            .text_color(cx.theme().muted_foreground)
            .child(text.into())
    }

    fn pattern_field(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let mono = cx.theme().mono_font_family.clone();
        v_flex()
            .gap_1()
            .child(Self::field(
                "Pattern",
                REGEX_EDITOR_PATTERN_SELECTOR,
                Input::new(&self.pattern)
                    .aria_label("Pattern")
                    .font_family(mono.clone()),
            ))
            .when_some(self.pattern_error().map(str::to_owned), |column, error| {
                column.child(
                    div()
                        .id("regex-editor-pattern-error")
                        .debug_selector(|| REGEX_EDITOR_PATTERN_ERROR_SELECTOR.to_owned())
                        .role(Role::Alert)
                        .text_size(SUPPORTING_SIZE)
                        .font_family(mono)
                        .text_color(cx.theme().danger)
                        .child(error),
                )
            })
            .child(Self::hint(PATTERN_HELP, cx))
    }

    fn scope_row(&self, cx: &Context<Self>) -> impl IntoElement {
        option_row(
            "Scopes",
            SCOPES.map(|scope| {
                option_box(
                    regex_scope_selector(scope),
                    scope_label(scope),
                    self.scopes.contains(&scope),
                    cx.listener(move |editor, on: &bool, _, cx| {
                        editor.toggle_scope(scope, *on, cx)
                    }),
                )
            }),
        )
    }

    fn target_row(&self, cx: &Context<Self>) -> impl IntoElement {
        option_row(
            "Targets",
            TARGETS.map(|target| {
                option_box(
                    regex_target_selector(target),
                    target_label(target),
                    self.targets.contains(&target),
                    cx.listener(move |editor, on: &bool, _, cx| {
                        editor.toggle_target(target, *on, cx);
                    }),
                )
            }),
        )
    }

    fn preview_section(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let result = match &self.preview {
            Preview::Invalid(error) => div()
                .text_color(cx.theme().danger)
                .child(error.clone())
                .into_any_element(),
            Preview::Result(_) if self.sample.read(cx).value().is_empty() => {
                Self::hint(NO_SAMPLE, cx).into_any_element()
            }
            Preview::Result(text) => div().child(text.clone()).into_any_element(),
        };
        v_flex()
            .gap_1()
            .child(div().text_sm().child("Preview"))
            .child(Self::hint(
                "Applies only this pattern and replacement. Scopes, targets, whether the rule is \
                 on and the other rules are ignored. The sample is not saved.",
                cx,
            ))
            .child(
                div()
                    .debug_selector(|| REGEX_EDITOR_SAMPLE_SELECTOR.to_owned())
                    .child(Textarea::new(&self.sample).aria_label("Sample text")),
            )
            .child(
                div()
                    .id("regex-editor-preview")
                    .debug_selector(|| REGEX_EDITOR_PREVIEW_SELECTOR.to_owned())
                    .role(Role::Group)
                    .aria_label("Preview result")
                    .p_2()
                    .rounded(cx.theme().radius)
                    .border_1()
                    .border_color(cx.theme().border)
                    .text_size(SUPPORTING_SIZE)
                    .font_family(cx.theme().mono_font_family.clone())
                    .child(result),
            )
    }

    fn footer(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let wrapped = |selector: &'static str| div().debug_selector(move || selector.to_owned());
        h_flex()
            .gap_2()
            .justify_end()
            .child(
                wrapped(REGEX_EDITOR_CANCEL_SELECTOR).child(
                    Button::new(REGEX_EDITOR_CANCEL_SELECTOR)
                        .label("Cancel")
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(EditorEvent::Cancel))),
                ),
            )
            .child(
                wrapped(REGEX_EDITOR_SAVE_SELECTOR).child(
                    Button::new(REGEX_EDITOR_SAVE_SELECTOR)
                        .primary()
                        .label("Save")
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(EditorEvent::Save))),
                ),
            )
    }
}

/// A checkbox named `selector`, drawn in a box of its own so a test can click it.
fn option_box(
    selector: &'static str,
    label: &'static str,
    checked: bool,
    on_click: impl Fn(&bool, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div().debug_selector(move || selector.to_owned()).child(
        Checkbox::new(selector)
            .label(label)
            .checked(checked)
            .on_click(on_click),
    )
}

fn option_row(label: &'static str, boxes: [impl IntoElement; 4]) -> impl IntoElement {
    v_flex()
        .gap_1()
        .child(div().text_sm().child(label))
        .child(h_flex().gap_4().flex_wrap().children(boxes))
}

impl Render for RegexEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mono = cx.theme().mono_font_family.clone();
        let fields = v_flex()
            .id("regex-editor-fields")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .gap_3()
            .child(Self::field(
                "Name",
                REGEX_EDITOR_NAME_SELECTOR,
                Input::new(&self.name).aria_label("Name"),
            ))
            .child(self.pattern_field(cx))
            .child(Self::field(
                "Replacement",
                REGEX_EDITOR_REPLACEMENT_SELECTOR,
                Textarea::new(&self.replacement)
                    .aria_label("Replacement")
                    .font_family(mono),
            ))
            .child(self.scope_row(cx))
            .child(self.target_row(cx))
            .child(
                div()
                    .debug_selector(|| REGEX_EDITOR_ENABLED_SELECTOR.to_owned())
                    .child(
                        Checkbox::new(REGEX_EDITOR_ENABLED_SELECTOR)
                            .label("Enabled")
                            .checked(self.enabled)
                            .on_click(cx.listener(|editor, on: &bool, _, cx| {
                                editor.enabled = *on;
                                editor.clear_error(cx);
                                cx.notify();
                            })),
                    ),
            )
            .child(self.preview_section(cx));
        v_flex()
            .debug_selector(|| REGEX_EDITOR_SELECTOR.to_owned())
            .size_full()
            .gap_3()
            .child(fields)
            .when_some(self.error.clone(), |form, error| {
                form.child(
                    div()
                        .id("regex-editor-error")
                        .debug_selector(|| REGEX_EDITOR_ERROR_SELECTOR.to_owned())
                        .role(Role::Alert)
                        .text_sm()
                        .text_color(cx.theme().danger)
                        .child(error),
                )
            })
            .child(self.footer(cx))
    }
}
