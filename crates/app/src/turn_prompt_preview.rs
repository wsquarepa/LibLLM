//! The turn prompt preview: the prompt the next turn would send with a draft preset in place of
//! the configured one of its kind, read for the current chat or the sample conversation through
//! the path sending uses, with what the presets contribute marked and the prompt counted.

use adamantine_core::preset::{
    ContextPreset, InstructPreset, PresetKind, ReasoningPreset, StopSequence,
};
use adamantine_core::regex_rules::RegexRule;
use adamantine_core::sample_conversation::{SAMPLE_THOUGHT_SECONDS, sample_reply};
use adamantine_core::segmented_text::SegmentedText;
use adamantine_core::session::Role;
use adamantine_core::thought::resolve_thought_seconds;

use crate::chat::turn::{Turn, read_prompt};
use crate::chat::{ChatContext, ChatError, NextPrompt, PromptTokens, TokenizerState};
use crate::display::{DisplaySettings, ShownMessage};
use crate::prompt::{RoleNames, TurnPresets, TurnPrompt};

/// An unsaved preset of one kind, previewed in place of the configured preset of that kind.
#[derive(Clone, Debug, PartialEq)]
pub enum PresetDraft {
    Instruct(Box<InstructPreset>),
    Context(ContextPreset),
    Reasoning(ReasoningPreset),
}

impl From<InstructPreset> for PresetDraft {
    fn from(preset: InstructPreset) -> Self {
        Self::Instruct(Box::new(preset))
    }
}

impl From<ContextPreset> for PresetDraft {
    fn from(preset: ContextPreset) -> Self {
        Self::Context(preset)
    }
}

impl From<ReasoningPreset> for PresetDraft {
    fn from(preset: ReasoningPreset) -> Self {
        Self::Reasoning(preset)
    }
}

impl PresetDraft {
    pub fn kind(&self) -> PresetKind {
        match self {
            Self::Instruct(_) => PresetKind::Instruct,
            Self::Context(_) => PresetKind::Context,
            Self::Reasoning(_) => PresetKind::Reasoning,
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Self::Instruct(preset) => &preset.name,
            Self::Context(preset) => &preset.name,
            Self::Reasoning(preset) => &preset.name,
        }
    }

    /// Whether this draft renders the same preview as `other`: they differ at most in what no
    /// preview shows, the name and, for an instruct preset, the stop strings.
    pub fn renders_like(&self, other: &Self) -> bool {
        self.rendered_part() == other.rendered_part()
    }

    fn rendered_part(&self) -> Self {
        let mut rendered = self.clone();
        match &mut rendered {
            Self::Instruct(preset) => {
                preset.name.clear();
                preset.stop_sequence = StopSequence::default();
                preset.sequences_as_stop_strings = false;
            }
            Self::Context(preset) => preset.name.clear(),
            Self::Reasoning(preset) => preset.name.clear(),
        }
        rendered
    }

    /// `ctx` with this draft in place of the configured preset of its kind.
    fn substituted(&self, ctx: &ChatContext) -> ChatContext {
        let mut ctx = ctx.clone();
        match self {
            Self::Instruct(preset) => ctx.instruct_preset = (**preset).clone(),
            Self::Context(preset) => ctx.context_preset = preset.clone(),
            Self::Reasoning(preset) => ctx.reasoning_preset = Some(preset.clone()),
        }
        ctx
    }
}

/// What a preview renders.
#[derive(Clone, Debug, PartialEq)]
pub enum PreviewSource {
    /// The prompt this turn of a stored session would send.
    CurrentChat(Box<Turn>),
    /// The fixed sample conversation, which nothing stored changes but the regex rules.
    Sample,
}

/// The sample reply a reasoning draft is previewed with, and how the chat shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SampleReply {
    /// The reply as stored: a thinking block in the draft's prefix and suffix, then the body.
    pub text: String,
    /// The reply as the chat shows it: its thinking, when the draft recognises the block, and
    /// the rest.
    pub shown: ShownMessage,
    /// The seconds its "Thought for Ns" label names, `None` when no thinking was recognised.
    pub thought_seconds: Option<u32>,
}

/// A rendered preview.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TurnPromptPreview {
    /// The prompt as sending would fit it to the context.
    pub segments: SegmentedText,
    pub tokens: PromptTokens,
    /// Present for a reasoning draft only.
    pub sample_reply: Option<SampleReply>,
}

/// A preview read from storage and not yet counted.
pub struct PreviewRead {
    prompt: NextPrompt,
    sample_reply: Option<SampleReply>,
}

/// Reads the prompt of `source` with `draft` in place of `ctx`'s preset of its kind. Nothing is
/// stored.
///
/// This blocks on the database for [`PreviewSource::CurrentChat`], so call it off the UI thread.
/// Errors as [`read_prompt`] does; the sample conversation cannot fail.
pub fn read_preview(
    ctx: &ChatContext,
    source: &PreviewSource,
    draft: &PresetDraft,
) -> Result<PreviewRead, ChatError> {
    let ctx = draft.substituted(ctx);
    let prompt = match source {
        PreviewSource::CurrentChat(turn) => read_prompt(&ctx, turn)?,
        PreviewSource::Sample => {
            let presets = TurnPresets {
                instruct: &ctx.instruct_preset,
                reasoning: ctx.reasoning_preset.as_ref(),
                context: &ctx.context_preset,
            };
            NextPrompt::new(&ctx, TurnPrompt::sample(&ctx.regex, &presets))
        }
    };
    let sample_reply = match draft {
        PresetDraft::Reasoning(preset) => Some(split_sample_reply(preset, &ctx.regex)),
        PresetDraft::Instruct(_) | PresetDraft::Context(_) => None,
    };
    Ok(PreviewRead {
        prompt,
        sample_reply,
    })
}

impl PreviewRead {
    /// The preview, counted as the composer counts the next prompt: `state` is the counter's
    /// [`PromptTokens::state`] from its last count.
    pub async fn render(self, state: TokenizerState) -> TurnPromptPreview {
        let tokens = self.prompt.token_count(state, 0).await;
        TurnPromptPreview {
            segments: self.prompt.segments(tokens.dropped),
            tokens,
            sample_reply: self.sample_reply,
        }
    }
}

/// The sample reply under `preset`, shown as the chat shows a stored reply under `rules`.
fn split_sample_reply(preset: &ReasoningPreset, rules: &[RegexRule]) -> SampleReply {
    let text = sample_reply(preset);
    let names = RoleNames::sample();
    let shown = DisplaySettings::new(rules, Some(preset.clone())).shown(
        Role::Assistant,
        &text,
        Some(&names),
    );
    let thought_seconds =
        resolve_thought_seconds(&text, Some(SAMPLE_THOUGHT_SECONDS), None, Some(preset));
    SampleReply {
        text,
        shown,
        thought_seconds,
    }
}

#[cfg(test)]
mod tests {
    use adamantine_core::preset::builtin_instruct_presets;

    use super::*;

    #[test]
    fn a_draft_renders_alike_whatever_its_name_and_stop_strings() {
        let chatml = builtin_instruct_presets().remove(0).preset;
        let renamed = InstructPreset {
            name: "Mine".to_owned(),
            stop_sequence: StopSequence::Multiple(vec!["</s>".to_owned()]),
            sequences_as_stop_strings: !chatml.sequences_as_stop_strings,
            ..chatml.clone()
        };
        let resequenced = InstructPreset {
            input_sequence: "[me]".to_owned(),
            ..chatml.clone()
        };
        let draft = |preset: &InstructPreset| PresetDraft::Instruct(Box::new(preset.clone()));

        assert!(draft(&chatml).renders_like(&draft(&renamed)));
        assert!(!draft(&chatml).renders_like(&draft(&resequenced)));
        assert!(
            PresetDraft::Context(ContextPreset {
                name: "A".to_owned(),
                story_string: "{{persona}}".to_owned(),
            })
            .renders_like(&PresetDraft::Context(ContextPreset {
                name: "B".to_owned(),
                story_string: "{{persona}}".to_owned(),
            }))
        );
    }
}
