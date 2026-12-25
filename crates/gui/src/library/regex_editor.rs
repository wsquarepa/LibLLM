//! The regex rule editor's form: a name, a pattern and replacement, the scopes and targets the
//! rule applies to, whether it is on, and a preview of the pattern and replacement on a sample
//! text that is never saved.

use std::collections::BTreeSet;

use adamantine_core::regex_rules::{RegexRule, RuleError, Scope, StoredRegexRule, Target};
use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, Pixels, SharedString, Subscription,
    Window, div, prelude::*, px,
};
use gpui_component::checkbox::Checkbox;
use gpui_component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_component::switch::Switch;
use gpui_component::{ActiveTheme as _, h_flex, v_flex};
use uuid::Uuid;

use super::detail::marked;
use super::editor::{
    BadName, DraftHead, EditorEvent, EditorId, LibraryEditor, Refusal, editor_page,
};
use super::regex_list::{scope_label, target_label};
use super::request::{Draft, LibraryRequest};
use super::{GAP, Kind, LibraryEvent};
use crate::dialog_controls::{field_label, result_box};
use crate::feedback_line::{Tone, beside, feedback_line, kept_line, summed_up_line};
use crate::theme::type_scale::SUPPORTING_SIZE;
use crate::tooltip::tooltipped;

pub const REGEX_EDITOR_SELECTOR: &str = "regex-editor";
pub const REGEX_EDITOR_PATTERN_SELECTOR: &str = "regex-editor-pattern";
pub const REGEX_EDITOR_PATTERN_ERROR_SELECTOR: &str = "regex-editor-pattern-error";
pub const REGEX_EDITOR_REPLACEMENT_SELECTOR: &str = "regex-editor-replacement";
pub const REGEX_EDITOR_ENABLED_SELECTOR: &str = "regex-editor-enabled";
pub const REGEX_EDITOR_SAMPLE_SELECTOR: &str = "regex-editor-sample";
pub const REGEX_EDITOR_PREVIEW_SELECTOR: &str = "regex-editor-preview";

const NEW_RULE_TITLE: &str = "New rule";
const PATTERN_HELP_SELECTOR: &str = "regex-editor-pattern-help";
const PREVIEW_HELP: &str = "Uses only this pattern and replacement";
const UNCOMPILED: &str = "Fix the pattern to save";
/// The height of the result box, whatever it holds. A longer result scrolls.
const RESULT_HEIGHT: Pixels = px(96.);
const PATTERN_HELP: &str = "Uses the Rust regex syntax. Start the pattern with (?i) to ignore \
    case, (?m) to let ^ and $ match at each line, or (?s) to let . match a new line. In the \
    replacement, $1 or ${name} inserts a captured group.";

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

/// Puts `item` in `set` or takes it out, as its checkbox now reads.
fn toggle<T: Ord>(set: &mut BTreeSet<T>, item: T, on: bool) {
    if on {
        set.insert(item);
    } else {
        set.remove(&item);
    }
}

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
    /// The draft as it started or was last stored, which the form is compared with to tell whether
    /// it changed.
    original: RegexDraft,
    head: DraftHead,
    pattern: Entity<InputState>,
    replacement: Entity<TextareaState>,
    /// Only ever previewed on; never part of the draft.
    sample: Entity<TextareaState>,
    scopes: BTreeSet<Scope>,
    targets: BTreeSet<Target>,
    enabled: bool,
    preview: Preview,
    /// The preview's result as the result box shows it: nothing without a sample or while the
    /// pattern does not compile.
    result: Entity<TextareaState>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<EditorEvent> for RegexEditor {}

impl RegexEditor {
    /// A form that starts as `original` and is unchanged until the user changes it.
    pub(super) fn new(
        mut original: RegexDraft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        original.rule.name = original.rule.name.trim().to_owned();
        let rule = &original.rule;
        let head = DraftHead::new(&rule.name, NEW_RULE_TITLE, window, cx);
        let pattern = cx.new(|cx| InputState::new(window, cx));
        pattern.update(cx, |pattern, cx| {
            pattern.set_value(rule.pattern.clone(), window, cx);
        });
        let replacement = cx.new(|cx| TextareaState::new(window, cx).auto_grow(2, 6));
        replacement.update(cx, |replacement, cx| {
            replacement.set_value(rule.replacement.clone(), window, cx);
        });
        let sample = cx.new(|cx| TextareaState::new(window, cx).auto_grow(3, 8));
        let subscriptions = vec![
            cx.subscribe_in(
                &pattern,
                window,
                |editor: &mut Self, _, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::Change) {
                        editor.head.clear();
                        editor.refresh_preview(window, cx);
                    }
                },
            ),
            cx.subscribe_in(
                &replacement,
                window,
                |editor: &mut Self, _, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::Change) {
                        editor.head.clear();
                        editor.refresh_preview(window, cx);
                    }
                },
            ),
            cx.subscribe_in(
                &sample,
                window,
                |editor: &mut Self, _, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::Change) {
                        editor.refresh_preview(window, cx);
                    }
                },
            ),
        ];
        let result = cx.new(|cx| TextareaState::new(window, cx));
        let mut editor = Self {
            scopes: rule.scopes.clone(),
            targets: rule.targets.clone(),
            enabled: rule.enabled,
            original,
            head,
            pattern,
            replacement,
            sample,
            preview: Preview::Result(String::new()),
            result,
            _subscriptions: subscriptions,
        };
        editor.refresh_preview(window, cx);
        editor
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

    /// The rule the form spells, with the name trimmed.
    fn rule(&self, cx: &App) -> RegexRule {
        RegexRule {
            name: self.head.name(cx).trim().to_owned(),
            pattern: self.pattern(cx),
            replacement: self.replacement(cx),
            scopes: self.scopes.clone(),
            targets: self.targets.clone(),
            enabled: self.enabled,
        }
    }

    /// What the form spells, or why it cannot be saved.
    fn draft(&self, cx: &App) -> Result<RegexDraft, RuleError> {
        let rule = self.rule(cx);
        rule.validate()?;
        Ok(RegexDraft {
            id: self.original.id,
            rule,
        })
    }

    fn preview_of(&self, cx: &App) -> Preview {
        match self.rule(cx).preview(&self.sample(cx)) {
            Ok(text) => Preview::Result(text.into_owned()),
            Err(error) => Preview::Invalid(error.to_string().into()),
        }
    }

    /// Works out the pattern's compile error and the preview again, as the pattern, replacement
    /// or sample changed.
    fn refresh_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.preview = self.preview_of(cx);
        let shown = self
            .preview()
            .filter(|_| !self.sample(cx).is_empty())
            .unwrap_or_default()
            .to_owned();
        self.result
            .update(cx, |result, cx| result.set_value(shown, window, cx));
        cx.notify();
    }

    /// Applies a checkbox's `change` to the form, which a refused save's message no longer
    /// describes.
    fn change_option(&mut self, change: impl FnOnce(&mut Self), cx: &mut Context<Self>) {
        change(self);
        self.changed(cx);
    }

    fn field(
        label: &'static str,
        selector: &'static str,
        input: impl IntoElement,
    ) -> impl IntoElement {
        v_flex()
            .gap_1()
            .child(field_label(label))
            .child(div().debug_selector(|| selector.to_owned()).child(input))
    }

    fn pattern_field(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let mono = cx.theme().mono_font_family.clone();
        // A compile error ends with what is wrong; the lines above it point into the pattern.
        let error = self.pattern_error().map(|report| {
            let last = report.lines().last().unwrap_or_default();
            summed_up_line(
                REGEX_EDITOR_PATTERN_ERROR_SELECTOR,
                "Pattern",
                last.strip_prefix("error: ")
                    .unwrap_or(last)
                    .to_owned()
                    .into(),
                report.to_owned().into(),
                Tone::Failed,
            )
            .code_report()
        });
        let help = feedback_line(
            PATTERN_HELP_SELECTOR,
            "Pattern syntax",
            PATTERN_HELP,
            Tone::Quiet,
        );
        v_flex()
            .gap_1()
            .child(beside(field_label("Pattern"), error))
            .child(
                div()
                    .debug_selector(|| REGEX_EDITOR_PATTERN_SELECTOR.to_owned())
                    .child(
                        Input::new(&self.pattern)
                            .aria_label("Pattern")
                            .font_family(mono),
                    ),
            )
            .child(kept_line(Some(help)))
    }

    fn scope_row(&self, cx: &Context<Self>) -> impl IntoElement {
        option_row(
            "Scopes",
            Scope::ALL.map(|scope| {
                option_box(
                    regex_scope_selector(scope),
                    scope_label(scope),
                    scope_tooltip(scope),
                    self.scopes.contains(&scope),
                    cx.listener(move |editor, &on: &bool, _, cx| {
                        editor.change_option(|editor| toggle(&mut editor.scopes, scope, on), cx);
                    }),
                )
            }),
        )
    }

    fn target_row(&self, cx: &Context<Self>) -> impl IntoElement {
        option_row(
            "Targets",
            Target::ALL.map(|target| {
                option_box(
                    regex_target_selector(target),
                    target_label(target),
                    None,
                    self.targets.contains(&target),
                    cx.listener(move |editor, &on: &bool, _, cx| {
                        editor.change_option(|editor| toggle(&mut editor.targets, target, on), cx);
                    }),
                )
            }),
        )
    }

    /// The sample and, under it, what the pattern and replacement make of it.
    fn preview_section(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement + use<> {
        let mono = cx.theme().mono_font_family.clone();
        let result = result_box(
            &self.result,
            format!("Result. {PREVIEW_HELP}"),
            |field| {
                field
                    .h(RESULT_HEIGHT)
                    .text_size(SUPPORTING_SIZE)
                    .font_family(mono)
            },
            window,
            cx,
        );
        v_flex()
            .gap(GAP)
            .child(Self::field(
                "Sample text",
                REGEX_EDITOR_SAMPLE_SELECTOR,
                Textarea::new(&self.sample).aria_label("Sample text"),
            ))
            .child(
                v_flex()
                    .gap_1()
                    .child(h_flex().child(tooltipped(
                        "regex-editor-result-label",
                        Some(PREVIEW_HELP.into()),
                        field_label("Result"),
                    )))
                    .child(marked(REGEX_EDITOR_PREVIEW_SELECTOR, result)),
            )
    }
}

/// What a scope changes, where its name does not say enough.
fn scope_tooltip(scope: Scope) -> Option<&'static str> {
    match scope {
        Scope::PromptSend => Some("Changes only what is sent to the model"),
        Scope::PromptRecv => Some("Changes the reply that is stored"),
        Scope::Display | Scope::Export => None,
    }
}

/// A checkbox named `selector`, drawn in a box of its own so a test can click it.
fn option_box(
    selector: &'static str,
    label: &'static str,
    tooltip: Option<&'static str>,
    checked: bool,
    on_click: impl Fn(&bool, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    tooltipped(
        selector,
        tooltip.map(SharedString::from),
        Checkbox::new(selector)
            .label(label)
            .checked(checked)
            .on_click(on_click),
    )
}

fn option_row(label: &'static str, boxes: [impl IntoElement; 4]) -> impl IntoElement {
    v_flex()
        .gap_1()
        .child(field_label(label))
        .child(h_flex().gap_4().flex_wrap().children(boxes))
}

impl LibraryEditor for RegexEditor {
    const KIND: Kind = Kind::RegexRule;

    type Stored = RegexDraft;

    fn head(&self) -> &DraftHead {
        &self.head
    }

    fn head_mut(&mut self) -> &mut DraftHead {
        &mut self.head
    }

    fn is_dirty(&self, cx: &App) -> bool {
        self.rule(cx) != self.original.rule
    }

    fn save(
        &mut self,
        editor: EditorId,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<LibraryEvent, Refusal> {
        self.draft(cx)
            .map(|draft| LibraryRequest::save(editor, Draft::RegexRule(draft)).into())
            .map_err(|error| match error {
                RuleError::EmptyName => Refusal::Name(BadName::Missing, error.to_string()),
                RuleError::InvalidPattern(_) => Refusal::Form(UNCOMPILED.to_owned()),
                RuleError::NoScope | RuleError::NoTarget => Refusal::Form(error.to_string()),
            })
    }

    fn continue_on(&mut self, stored: RegexDraft) {
        self.head.stored_as(&stored.rule.name);
        self.original = stored;
    }
}

impl Render for RegexEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mono = cx.theme().mono_font_family.clone();
        let fields = v_flex()
            .child(self.head.name_field())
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
                h_flex().child(marked(
                    REGEX_EDITOR_ENABLED_SELECTOR,
                    Switch::new(REGEX_EDITOR_ENABLED_SELECTOR)
                        .label("Enabled")
                        .checked(self.enabled)
                        .on_click(cx.listener(|editor, &on: &bool, _, cx| {
                            editor.change_option(|editor| editor.enabled = on, cx);
                        })),
                )),
            )
            .child(self.preview_section(window, cx));
        editor_page(
            REGEX_EDITOR_SELECTOR,
            &self.head,
            self.head.form(fields),
            None,
            None,
            cx,
        )
    }
}
