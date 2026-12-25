//! The system block of a turn prompt: the one render path every session type and both binaries
//! use (ADR-0028).

use crate::character::CharacterCard;
use crate::preset::{ContextPreset, ContextVars};
use crate::segmented_text::SegmentedText;
use crate::template::apply_template_vars;

/// The text in a card's system prompt that stands for the linked prompt's body.
const ORIGINAL: &str = "{{original}}";

/// What one turn's system block is rendered from.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemBlockInputs<'a> {
    /// The body of the system prompt the session links.
    pub linked_prompt: &'a str,
    /// The card of the character who speaks this turn: a one-character session's character or a
    /// group's active speaker. `None` for a session without a character.
    pub card: Option<&'a CharacterCard>,
    /// A group turn's cast, which the story string describes in place of `card` alone. `None`
    /// outside a group.
    pub group: Option<GroupCast<'a>>,
    /// The description of the session's Persona, `None` for a session without one.
    pub persona: Option<&'a str>,
    /// Replaces the system slot for one run (`admc --system-prompt`), winning over the card.
    pub run_override: Option<&'a str>,
}

/// A group's cast as a group turn's story string describes it.
#[derive(Clone, Copy, Debug)]
pub struct GroupCast<'a> {
    /// Every member's card in cast order, the active speaker's included.
    pub members: &'a [CharacterCard],
    /// The session's scenario, the group's one scenario in place of each card's.
    pub scenario: Option<&'a str>,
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

/// Renders `context`'s story string for one turn, [`SystemSlot::of`] deciding from the speaking
/// card what fills its `system` slot. The Persona fills `persona`, and `wiBefore` and `wiAfter`
/// are empty.
///
/// Outside a group the card fills `description` (prefixed `You are <name>.` when it has one),
/// `personality`, `scenario` and `mesExamples`, and the speaker variables are empty. In a group
/// `description` and `personality` hold each member's, under a `[Description for <name>]` or
/// `[Personality for <name>]` header, `mesExamples` every member's joined without headers, and
/// `scenario` the session's under a `[Scenario]` header, empty when it is blank;
/// `activeSpeaker` is the speaking card's name and `otherSpeakers` the other members' names,
/// joined with `, `. A member whose field is blank is left out of that field.
///
/// Returns `None` when the story string renders empty and no system block is sent. The story
/// string's literals are marked as the preset's and everything that fills it as content.
///
/// In a group, `{{char}}` in a member's fields is filled with that member's name, so the block
/// describes each member the same way whoever speaks and the server can keep the prompt it has
/// evaluated. Every other `{{char}}` and every `{{user}}` is left for the turn prompt's
/// substitution pass, which knows the speaker and the Persona.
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
    let persona = inputs.persona.unwrap_or("").to_owned();
    let vars = match inputs.group {
        Some(group) => group_vars(system, persona, card, group),
        None => solo_vars(system, persona, card),
    };
    let rendered = context.render_story_segments(&vars);
    (!rendered.is_empty()).then_some(rendered)
}

/// The story string's variables for a session with at most one character, `card`.
fn solo_vars(system: String, persona: String, card: Option<&CharacterCard>) -> ContextVars {
    let from_card = |field: fn(&CharacterCard) -> &str| card.map(field).unwrap_or("").to_owned();
    ContextVars {
        system,
        description: card
            .filter(|card| !card.description.is_empty())
            .map(|card| format!("You are {}.\n{}", card.name, card.description))
            .unwrap_or_default(),
        personality: from_card(|card| &card.personality),
        scenario: from_card(|card| &card.scenario),
        persona,
        mes_examples: from_card(|card| &card.mes_example),
        active_speaker: String::new(),
        other_speakers: String::new(),
    }
}

/// The story string's variables for a group turn whose speaker is `speaker`.
fn group_vars(
    system: String,
    persona: String,
    speaker: Option<&CharacterCard>,
    group: GroupCast<'_>,
) -> ContextVars {
    let speaker_name = speaker.map_or("", |card| card.name.as_str());
    let scenario = group.scenario.map(str::trim).unwrap_or("");
    ContextVars {
        system,
        description: join_labeled(group.members, "Description", |card| &card.description),
        personality: join_labeled(group.members, "Personality", |card| &card.personality),
        scenario: if scenario.is_empty() {
            String::new()
        } else {
            format!("[Scenario]\n{scenario}")
        },
        persona,
        mes_examples: join_fields(group.members, |card| card.mes_example.trim().to_owned()),
        active_speaker: speaker_name.to_owned(),
        other_speakers: group
            .members
            .iter()
            .map(|card| card.name.as_str())
            .filter(|name| *name != speaker_name)
            .collect::<Vec<_>>()
            .join(", "),
    }
}

/// `field` of each of `members` under a `[<label> for <name>]` header, a member with a blank
/// field left out.
fn join_labeled(
    members: &[CharacterCard],
    label: &str,
    field: fn(&CharacterCard) -> &str,
) -> String {
    join_fields(members, |card| {
        let value = field(card).trim();
        if value.is_empty() {
            String::new()
        } else {
            format!("[{label} for {}]\n{value}", card.name)
        }
    })
}

/// What `entry` gives for each of `members` with `{{char}}` filled with that member's name, one
/// per line, empty entries left out.
fn join_fields(members: &[CharacterCard], entry: impl Fn(&CharacterCard) -> String) -> String {
    members
        .iter()
        .map(|card| apply_template_vars(&entry(card), &card.name, "{{user}}"))
        .filter(|entry| !entry.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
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
                    group: None,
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

    fn member(name: &str, description: &str, personality: &str, examples: &str) -> CharacterCard {
        CharacterCard {
            name: name.to_owned(),
            description: description.to_owned(),
            personality: personality.to_owned(),
            scenario: format!("{name}'s own scenario."),
            mes_example: examples.to_owned(),
            ..CharacterCard::default()
        }
    }

    fn group_block(members: &[CharacterCard], speaker: usize, scenario: Option<&str>) -> String {
        let context = ContextPreset {
            story_string: "{{description}}\n|{{personality}}\n|{{scenario}}\n|{{mesExamples}}\n\
                           |{{activeSpeaker}}|{{other_speakers}}"
                .to_owned(),
            ..ContextPreset::default()
        };
        render_system_block(
            &context,
            &SystemBlockInputs {
                card: Some(&members[speaker]),
                group: Some(GroupCast { members, scenario }),
                ..SystemBlockInputs::default()
            },
        )
        .unwrap_or_default()
        .to_string()
    }

    #[test]
    fn a_group_block_describes_every_member_and_names_the_speakers() {
        let members = [
            member(
                "Alice",
                "A wandering bard.",
                "Cheerful.",
                "Hi!\nGood evening.",
            ),
            member("Bob", "A grumpy dwarf.", "", ""),
            member("Carol", "", "Curious.", "Hm."),
        ];

        assert_eq!(
            group_block(&members, 1, Some("  A tavern.\n")),
            "[Description for Alice]\nA wandering bard.\n[Description for Bob]\nA grumpy dwarf.\n\
             |[Personality for Alice]\nCheerful.\n[Personality for Carol]\nCurious.\n\
             |[Scenario]\nA tavern.\n\
             |Hi!\nGood evening.\nHm.\n\
             |Bob|Alice, Carol"
        );
    }

    #[test]
    fn a_members_card_names_that_member_whoever_speaks() {
        let members = ["Alice", "Bob"].map(|name| {
            member(
                name,
                "{{char}} knows {{user}}.",
                "{{char}} is calm.",
                "{{char}}: Hi.",
            )
        });

        let [alice, bob] = [0, 1].map(|speaker| group_block(&members, speaker, Some("{{char}}.")));

        let cast = "[Description for Alice]\nAlice knows {{user}}.\n\
                    [Description for Bob]\nBob knows {{user}}.\n\
                    |[Personality for Alice]\nAlice is calm.\n\
                    [Personality for Bob]\nBob is calm.\n\
                    |[Scenario]\n{{char}}.\n\
                    |Alice: Hi.\nBob: Hi.\n";
        assert_eq!(alice, format!("{cast}|Alice|Bob"));
        assert_eq!(bob, format!("{cast}|Bob|Alice"));
    }

    #[test]
    fn a_group_without_a_scenario_leaves_the_scenario_out() {
        let members = [member("Alice", "", "", ""), member("Bob", "", "", "")];

        let [none, blank] = [None, Some(" \n")].map(|scenario| group_block(&members, 0, scenario));

        assert_eq!(none, "\n|\n|\n|\n|Alice|Bob");
        assert_eq!(blank, none);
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
