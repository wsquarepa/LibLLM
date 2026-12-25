//! The turn prompt preview a preset editor shows beside its form, and a preset's details show
//! for the sample conversation: the prompt with whitespace drawn and the preset's text tinted,
//! its token count, and for a reasoning draft how the sample reply splits.
//!
//! The pane owns what it shows and asks for each render with `PreviewWanted`;
//! [`AppView`](crate::app_view::AppView) reads and counts the prompt and hands the result to
//! `TurnPromptPreviewPane::show`.

use std::ops::Range;

use adamantine_app::turn_prompt_preview::{PresetDraft, TurnPromptPreview};
use adamantine_core::segmented_text::{Contributor, Segment};
use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FontWeight, HighlightStyle, Pixels,
    SharedString, StyledText, Subscription, Task, WeakEntity, Window, div, prelude::*, px,
};
use gpui_component::select::Select;
use gpui_component::{ActiveTheme as _, h_flex, v_flex};

use super::Layout;
use super::editor::EditorEvent;
use crate::chat_view::{thought_label, token_count};
use crate::settings_modal::choices::{Choice, ChoiceSelect, choice_select, show_choice};

pub const TURN_PROMPT_PREVIEW_SELECTOR: &str = "turn-prompt-preview";
pub const TURN_PROMPT_PREVIEW_SOURCE_SELECTOR: &str = "turn-prompt-preview-source";
pub const TURN_PROMPT_PREVIEW_TEXT_SELECTOR: &str = "turn-prompt-preview-text";
pub const TURN_PROMPT_PREVIEW_TOKENS_SELECTOR: &str = "turn-prompt-preview-tokens";

const CURRENT_CHAT_LABEL: &str = "Current session";
const SAMPLE_LABEL: &str = "Sample conversation";
const WAITING: &str = "Rendering\u{2026}";
/// How tall the prompt grows in a page that scrolls on its own.
const STACKED_HEIGHT: Pixels = px(320.);

const SPACE_GLYPH: char = '\u{b7}';
const TAB_GLYPH: char = '\u{2192}';
const LINE_BREAK_GLYPH: char = '\u{21b5}';

/// What a preview renders, as its select names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreviewSourceKind {
    CurrentChat,
    Sample,
}

impl PreviewSourceKind {
    fn label(self) -> &'static str {
        match self {
            Self::CurrentChat => CURRENT_CHAT_LABEL,
            Self::Sample => SAMPLE_LABEL,
        }
    }
}

/// When a render starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pace {
    /// Once changes have paused, as the composer's count does, for an edit that may go on.
    AfterPause,
    /// At once, for a choice made in one step.
    Now,
}

/// A render the pane `preview` asks for: `draft` against `source`, or against the default when
/// the user has chosen none, which is the current chat whenever a session is open.
#[derive(Clone)]
pub(crate) struct PreviewWanted {
    pub(crate) preview: WeakEntity<TurnPromptPreviewPane>,
    pub(crate) draft: PresetDraft,
    pub(crate) source: Option<PreviewSourceKind>,
    pub(crate) pace: Pace,
}

/// What a render of a [`PreviewWanted`] came to.
pub(crate) struct PreviewOutcome {
    /// What was rendered: the current chat only when one was open.
    pub(crate) source: PreviewSourceKind,
    /// Whether a session was open, so the current chat could be chosen.
    pub(crate) chat_available: bool,
    pub(crate) result: Result<TurnPromptPreview, String>,
}

pub struct TurnPromptPreviewPane {
    draft: Option<PresetDraft>,
    /// The source the user chose, `None` until they choose one.
    chosen: Option<PreviewSourceKind>,
    /// The select of an editor's pane; a details panel's pane always shows the sample.
    select: Option<ChoiceSelect<PreviewSourceKind>>,
    shown: Option<PreviewOutcome>,
    /// The render under way. Replacing it drops what it would still have shown.
    work: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<PreviewWanted> for TurnPromptPreviewPane {}

impl TurnPromptPreviewPane {
    /// The pane of an editor on `draft`, whose select chooses between the current chat and the
    /// sample. It renders nothing until [`Self::request`] or a change of draft asks it to.
    fn editable(draft: PresetDraft, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let choices = [PreviewSourceKind::CurrentChat, PreviewSourceKind::Sample]
            .map(|kind| Choice::new(kind, kind.label(), source_option_selector(kind)))
            .to_vec();
        let (select, subscription) =
            choice_select(choices, window, cx, |pane: &mut Self, kind, _, cx| {
                pane.chosen = Some(kind);
                pane.request(Pace::Now, cx);
            });
        Self {
            draft: Some(draft),
            chosen: None,
            select: Some(select),
            shown: None,
            work: None,
            _subscriptions: vec![subscription],
        }
    }

    /// The pane of a details panel, which shows the sample conversation of the drafts it is
    /// given.
    pub(super) fn read_only() -> Self {
        Self {
            draft: None,
            chosen: Some(PreviewSourceKind::Sample),
            select: None,
            shown: None,
            work: None,
            _subscriptions: Vec::new(),
        }
    }

    /// Renders `draft` from now on, asking for a render when it renders differently from the
    /// last one.
    pub(super) fn set_draft(&mut self, draft: PresetDraft, cx: &mut Context<Self>) {
        let renders_alike = self
            .draft
            .as_ref()
            .is_some_and(|shown| shown.renders_like(&draft));
        self.draft = Some(draft);
        if !renders_alike {
            self.request(Pace::AfterPause, cx);
        }
    }

    /// Previews `draft`, the preset the cursor moved to, at once. What the preset before it
    /// rendered is not shown meanwhile, and a render of it still under way is dropped.
    pub(super) fn select_draft(&mut self, draft: PresetDraft, cx: &mut Context<Self>) {
        self.draft = Some(draft);
        self.shown = None;
        self.work = None;
        self.request(Pace::Now, cx);
        cx.notify();
    }

    /// Asks for a render of the draft against the chosen source, at `pace`.
    pub(crate) fn request(&mut self, pace: Pace, cx: &mut Context<Self>) {
        if let Some(draft) = self.draft.clone() {
            cx.emit(PreviewWanted {
                preview: cx.entity().downgrade(),
                draft,
                source: self.chosen,
                pace,
            });
        }
    }

    /// Keeps `work` as the render under way, dropping the one it replaces.
    pub(crate) fn run(&mut self, work: Task<()>) {
        self.work = Some(work);
    }

    /// Shows what a render came to.
    pub(crate) fn show(
        &mut self,
        outcome: PreviewOutcome,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(select) = &self.select {
            show_choice(select, &outcome.source, window, cx);
        }
        self.shown = Some(outcome);
        cx.notify();
    }

    /// What the last render rendered, `None` before the first.
    pub fn source(&self) -> Option<PreviewSourceKind> {
        self.shown.as_ref().map(|outcome| outcome.source)
    }

    /// The prompt last rendered, as sending would build it, `None` before the first render or
    /// when it failed.
    pub fn text(&self) -> Option<String> {
        Some(self.preview()?.segments.to_string())
    }

    /// The token count last rendered.
    pub fn token_count(&self) -> Option<usize> {
        Some(self.preview()?.tokens.count)
    }

    fn preview(&self) -> Option<&TurnPromptPreview> {
        self.shown.as_ref()?.result.as_ref().ok()
    }

    fn header(&self, cx: &App) -> impl IntoElement + use<> {
        let muted = cx.theme().muted_foreground;
        let source = match (&self.select, &self.shown) {
            (Some(select), Some(outcome)) if outcome.chat_available => Select::new(select)
                .accessibility_label("Preview source")
                .into_any_element(),
            (_, shown) => div()
                .text_sm()
                .text_color(muted)
                .child(shown.as_ref().map_or("", |outcome| outcome.source.label()))
                .into_any_element(),
        };
        let tokens = self
            .preview()
            .map(|preview| token_count(preview.tokens.count));
        h_flex()
            // The height of the select, which only the first render may bring.
            .when(self.select.is_some(), |header| header.min_h_8())
            .gap_2()
            .justify_between()
            .child(
                div()
                    .debug_selector(|| TURN_PROMPT_PREVIEW_SOURCE_SELECTOR.to_owned())
                    .child(source),
            )
            .children(tokens.map(|tokens| {
                div()
                    .debug_selector(|| TURN_PROMPT_PREVIEW_TOKENS_SELECTOR.to_owned())
                    .text_sm()
                    .text_color(muted)
                    .child(tokens)
            }))
    }

    fn prompt(&self, cx: &App) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let body = match self.shown.as_ref().map(|outcome| &outcome.result) {
            None => div()
                .text_color(theme.muted_foreground)
                .child(WAITING)
                .into_any_element(),
            Some(Err(error)) => div()
                .text_color(theme.danger)
                .child(error.clone())
                .into_any_element(),
            Some(Ok(preview)) => {
                let (text, preset) = visible_whitespace(preview.segments.segments());
                // The accent all but vanishes on a light page; the secondary fill shows on both.
                let tint = HighlightStyle {
                    color: Some(theme.foreground),
                    background_color: Some(theme.secondary),
                    ..HighlightStyle::default()
                };
                let highlights = preset.into_iter().map(|range| (range, tint));
                // Only the prompt is in the code font, where its drawn whitespace lines up.
                div()
                    .font_family(theme.mono_font_family.clone())
                    .child(StyledText::new(text).with_highlights(highlights))
                    .into_any_element()
            }
        };
        div()
            .id(TURN_PROMPT_PREVIEW_TEXT_SELECTOR)
            .debug_selector(|| TURN_PROMPT_PREVIEW_TEXT_SELECTOR.to_owned())
            .min_h_0()
            .overflow_y_scroll()
            .p_2()
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.border)
            .text_sm()
            .child(body)
    }

    /// How the sample reply splits, for a reasoning draft.
    fn sample_reply(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        let reply = self.preview()?.sample_reply.as_ref()?;
        let muted = cx.theme().muted_foreground;
        let thought = reply.shown.reasoning.clone().map(|reasoning| {
            v_flex()
                .gap_1()
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(thought_label(reply.thought_seconds)),
                )
                .child(div().text_color(muted).child(reasoning))
        });
        Some(
            v_flex()
                .gap_2()
                .text_sm()
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Sample reply"),
                )
                .children(thought)
                .child(div().child(SharedString::from(reply.shown.text.clone()))),
        )
    }
}

impl Render for TurnPromptPreviewPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A details panel and the form of a narrow editor stack the pane in a page that scrolls.
        let stacked = self.select.is_none() || Layout::of(window, cx) == Layout::Narrow;
        let prompt = self.prompt(cx);
        v_flex()
            .debug_selector(|| TURN_PROMPT_PREVIEW_SELECTOR.to_owned())
            .gap_2()
            .min_h_0()
            .when(!stacked, |pane| pane.size_full())
            .child(self.header(cx))
            .child(if stacked {
                div().max_h(STACKED_HEIGHT).flex().flex_col().child(prompt)
            } else {
                div().flex_1().min_h_0().flex().flex_col().child(prompt)
            })
            .children(self.sample_reply(cx))
    }
}

/// The preview pane of an editor of `E` on `draft`, and the subscription that hands each render
/// it asks for to the Library as an [`EditorEvent::TurnPrompt`].
pub(super) fn editor_preview<E: EventEmitter<EditorEvent>>(
    draft: PresetDraft,
    window: &mut Window,
    cx: &mut Context<E>,
) -> (Entity<TurnPromptPreviewPane>, Subscription) {
    let pane = cx.new(|cx| TurnPromptPreviewPane::editable(draft, window, cx));
    let relay = cx.subscribe(&pane, |_, _, wanted: &PreviewWanted, cx| {
        cx.emit(EditorEvent::TurnPrompt(wanted.clone()));
    });
    (pane, relay)
}

/// Names the option of the source select that chooses `kind`.
pub fn source_option_selector(kind: PreviewSourceKind) -> &'static str {
    match kind {
        PreviewSourceKind::CurrentChat => "turn-prompt-preview-source-current-chat",
        PreviewSourceKind::Sample => "turn-prompt-preview-source-sample",
    }
}

/// The text of `segments` with each space drawn as `·`, each tab as `→` and `↵` before each line
/// break, and the byte ranges in it that a preset contributed.
fn visible_whitespace(segments: &[Segment]) -> (String, Vec<Range<usize>>) {
    let mut text = String::new();
    let mut preset = Vec::new();
    for segment in segments {
        let start = text.len();
        for character in segment.text.chars() {
            match character {
                ' ' => text.push(SPACE_GLYPH),
                '\t' => text.push(TAB_GLYPH),
                '\n' => {
                    text.push(LINE_BREAK_GLYPH);
                    text.push('\n');
                }
                other => text.push(other),
            }
        }
        if segment.contributor == Contributor::Preset {
            preset.push(start..text.len());
        }
    }
    (text, preset)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn segment(contributor: Contributor, text: &str) -> Segment {
        Segment {
            contributor,
            text: text.to_owned(),
        }
    }

    #[test]
    fn whitespace_is_drawn_and_the_presets_text_is_ranged() {
        let (text, preset) = visible_whitespace(&[
            segment(Contributor::Preset, "<u>\t"),
            segment(Contributor::Content, "a b"),
            segment(Contributor::Preset, "\n"),
        ]);

        assert_eq!(text, "<u>\u{2192}a\u{b7}b\u{21b5}\n");
        assert_eq!(
            preset
                .iter()
                .map(|range| &text[range.clone()])
                .collect::<Vec<_>>(),
            ["<u>\u{2192}", "\u{21b5}\n"]
        );
    }
}
