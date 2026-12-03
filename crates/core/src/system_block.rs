//! The system block of a turn prompt: the one render path every session type and both binaries
//! use (ADR-0028).

use crate::character::CharacterCard;
use crate::preset::{ContextPreset, ContextVars};
use crate::segmented_text::SegmentedText;

/// The text in a card's system prompt that stands for the linked prompt's body.
const ORIGINAL: &str = "{{original}}";

/// What one turn's system block is rendered from.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemBlockInputs<'a> {
    /// The body of the system prompt the session links.
    pub linked_prompt: &'a str,
    /// The session's character card, `None` for a session without a single character.
    pub card: Option<&'a CharacterCard>,
    /// The description of the session's Persona, `None` for a session without one.
    pub persona: Option<&'a str>,
    /// Replaces the system slot for one run (`admc --system-prompt`), winning over the card.
    pub run_override: Option<&'a str>,
}

/// What fills the story string's `system` slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SystemSlot {
    /// The linked prompt's body.
    Linked,
    /// The card's system prompt, with `{{original}}` expanded to the linked prompt's body.
    CardExtends,
    /// The card's system prompt instead of the linked prompt.
    CardOverrides,
    /// The run's override.
    RunOverride,
}

impl SystemSlot {
    /// What fills the slot for `card` and `run_override`. A card's system prompt counts only
    /// when it holds more than whitespace.
    pub fn of(card: Option<&CharacterCard>, run_override: Option<&str>) -> Self {
        if run_override.is_some() {
            return Self::RunOverride;
        }
        match card.map(|card| card.system_prompt.as_str()) {
            Some(own) if own.contains(ORIGINAL) => Self::CardExtends,
            Some(own) if !own.trim().is_empty() => Self::CardOverrides,
            _ => Self::Linked,
        }
    }
}

/// Renders `context`'s story string for one turn, [`SystemSlot::of`] deciding what fills its
/// `system` slot. The card fills `description` (prefixed `You are <name>.` when it has one),
/// `personality`, `scenario` and `mesExamples`; the Persona fills `persona`; `wiBefore`,
/// `wiAfter` and the group-only variables are empty.
///
/// Returns `None` when the story string renders empty and no system block is sent. The story
/// string's literals are marked as the preset's and everything that fills it as content.
/// `{{char}}` and `{{user}}` are left for the turn prompt's single substitution pass.
pub fn render_system_block(
    context: &ContextPreset,
    inputs: &SystemBlockInputs<'_>,
) -> Option<SegmentedText> {
    let slot = SystemSlot::of(inputs.card, inputs.run_override);
    let card = inputs.card;
    let card_prompt = card.map_or("", |card| card.system_prompt.as_str());
    let system = match slot {
        SystemSlot::RunOverride => inputs.run_override.unwrap_or_default().to_owned(),
        SystemSlot::CardExtends => card_prompt.replace(ORIGINAL, inputs.linked_prompt),
        SystemSlot::CardOverrides => card_prompt.to_owned(),
        SystemSlot::Linked => inputs.linked_prompt.to_owned(),
    };
    let from_card = |field: fn(&CharacterCard) -> &str| card.map(field).unwrap_or("").to_owned();
    let vars = ContextVars {
        system,
        description: card
            .filter(|card| !card.description.is_empty())
            .map(|card| format!("You are {}.\n{}", card.name, card.description))
            .unwrap_or_default(),
        personality: from_card(|card| &card.personality),
        scenario: from_card(|card| &card.scenario),
        persona: inputs.persona.unwrap_or("").to_owned(),
        mes_examples: from_card(|card| &card.mes_example),
        characters_block: String::new(),
        roster_block: String::new(),
        active_speaker: String::new(),
        other_speakers: String::new(),
    };
    let rendered = context.render_story_segments(&vars);
    (!rendered.is_empty()).then_some(rendered)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card_with_system_prompt(system_prompt: &str) -> CharacterCard {
        CharacterCard {
            name: "Ada".to_owned(),
            system_prompt: system_prompt.to_owned(),
            ..CharacterCard::default()
        }
    }

    #[test]
    fn the_block_reports_what_fills_the_system_slot() {
        let context = ContextPreset {
            story_string: "{{system}}".to_owned(),
            ..ContextPreset::default()
        };
        let render = |card: Option<&CharacterCard>, run_override| {
            let block = render_system_block(
                &context,
                &SystemBlockInputs {
                    linked_prompt: "Linked.",
                    card,
                    persona: None,
                    run_override,
                },
            );
            (
                block.unwrap_or_default().to_string(),
                SystemSlot::of(card, run_override),
            )
        };
        let blank = card_with_system_prompt(" \n");
        let extends = card_with_system_prompt("{{original}} Stay Ada.");
        let overrides = card_with_system_prompt("Only Ada.");

        assert_eq!(
            [
                render(None, None),
                render(Some(&blank), None),
                render(Some(&extends), None),
                render(Some(&overrides), None),
                render(Some(&overrides), Some("Run.")),
            ],
            [
                ("Linked.".to_owned(), SystemSlot::Linked),
                ("Linked.".to_owned(), SystemSlot::Linked),
                ("Linked. Stay Ada.".to_owned(), SystemSlot::CardExtends),
                ("Only Ada.".to_owned(), SystemSlot::CardOverrides),
                ("Run.".to_owned(), SystemSlot::RunOverride),
            ]
        );
    }

    #[test]
    fn the_story_string_keeps_char_and_user_for_the_turn_prompt() {
        let context = ContextPreset {
            story_string: "{{char}}'s personality: {{personality}}. Talk to {{user}}.".to_owned(),
            ..ContextPreset::default()
        };
        let card = CharacterCard {
            personality: "Curious".to_owned(),
            ..card_with_system_prompt("")
        };
        let render = |card| {
            render_system_block(
                &context,
                &SystemBlockInputs {
                    card,
                    ..SystemBlockInputs::default()
                },
            )
            .map(|block| block.to_string())
        };

        assert_eq!(
            [render(Some(&card)), render(None)],
            [
                Some("{{char}}'s personality: Curious. Talk to {{user}}.".to_owned()),
                Some("{{char}}'s personality: . Talk to {{user}}.".to_owned()),
            ]
        );
    }
}
