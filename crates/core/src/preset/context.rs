use serde::{Deserialize, Serialize};

use super::Diagnostic;
use crate::segmented_text::SegmentedText;

/// A context template that controls how character description, persona, and worldbook entries
/// are assembled into the story string portion of the system prompt.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct ContextPreset {
    pub name: String,
    #[serde(default)]
    pub story_string: String,
}

/// Variable bindings for context template rendering (handlebars-style `{{variable}}`).
pub struct ContextVars {
    pub system: String,
    pub description: String,
    pub personality: String,
    pub scenario: String,
    pub persona: String,
    pub mes_examples: String,
    pub characters_block: String,
    pub roster_block: String,
    pub active_speaker: String,
    pub other_speakers: String,
}

impl ContextPreset {
    pub fn render_story_string(&self, vars: &ContextVars) -> String {
        self.render_story_segments(vars).to_string()
    }

    /// The story string rendered with `vars`, its literals marked as the preset's and the values
    /// of its variables as content.
    pub fn render_story_segments(&self, vars: &ContextVars) -> SegmentedText {
        render_handlebars_template(&self.story_string, vars)
    }
}

const IF_OPEN: &str = "{{#if ";
const IF_CLOSE: &str = "{{/if}}";
const TRIM_TAG: &str = "{{trim}}";

fn render_handlebars_template(template: &str, vars: &ContextVars) -> SegmentedText {
    let mut result = SegmentedText::default();
    let mut cursor = 0;

    while cursor < template.len() {
        if let Some(pos) = template[cursor..].find("{{") {
            let abs_pos = cursor + pos;
            result.push_preset(&template[cursor..abs_pos]);

            if template[abs_pos..].starts_with(IF_OPEN) {
                if let Some(block_end) = parse_if_block(&template[abs_pos..]) {
                    let (var_name, body) = block_end;
                    let value = lookup_var(vars, var_name);
                    if !value.is_empty() {
                        result.extend(&render_handlebars_template(body, vars));
                    }
                    let skip = template[abs_pos..]
                        .find(IF_CLOSE)
                        .map(|p| p + IF_CLOSE.len())
                        .unwrap_or(template.len() - abs_pos);
                    cursor = abs_pos + skip;
                } else {
                    result.push_preset("{{");
                    cursor = abs_pos + 2;
                }
            } else if template[abs_pos..].starts_with(TRIM_TAG) {
                result.trim_end();
                cursor = abs_pos + TRIM_TAG.len();
            } else if let Some(close) = template[abs_pos + 2..].find("}}") {
                let var_name = &template[abs_pos + 2..abs_pos + 2 + close];
                let value = lookup_var(vars, var_name);
                result.push_content(&value);
                cursor = abs_pos + 2 + close + 2;
            } else {
                result.push_preset("{{");
                cursor = abs_pos + 2;
            }
        } else {
            result.push_preset(&template[cursor..]);
            break;
        }
    }

    result
}

fn parse_if_block(s: &str) -> Option<(&str, &str)> {
    let after_prefix = s.strip_prefix(IF_OPEN)?;
    let close_brace = after_prefix.find("}}")?;
    let var_name = after_prefix[..close_brace].trim();
    let body_start = IF_OPEN.len() + close_brace + 2;
    let body_end = s[body_start..].find(IF_CLOSE)?;
    let body = &s[body_start..body_start + body_end];
    Some((var_name, body))
}

/// What a name in a story string stands for. The renderer and the validator both read this, so
/// a name is known to one exactly when the other renders it.
#[derive(Clone, Copy)]
enum StoryVariable {
    System,
    Description,
    Personality,
    Scenario,
    Persona,
    MesExamples,
    CharactersBlock,
    RosterBlock,
    ActiveSpeaker,
    OtherSpeakers,
    /// Accepted for SillyTavern compatibility, and always empty.
    Empty,
    /// Kept as written for the turn prompt's single substitution pass.
    Placeholder,
}

impl StoryVariable {
    fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "system" => Self::System,
            "description" => Self::Description,
            "personality" => Self::Personality,
            "scenario" => Self::Scenario,
            "persona" => Self::Persona,
            // World book entries inject only by depth (ADR-0027).
            "wiBefore" | "wi_before" | "wiAfter" | "wi_after" => Self::Empty,
            "mesExamples" | "mes_examples" | "mesExamplesRaw" | "dialogueExamples" => {
                Self::MesExamples
            }
            "characters_block" | "charactersBlock" => Self::CharactersBlock,
            "roster_block" | "rosterBlock" => Self::RosterBlock,
            "active_speaker" | "activeSpeaker" => Self::ActiveSpeaker,
            "other_speakers" | "otherSpeakers" => Self::OtherSpeakers,
            // The turn prompt's single substitution pass fills these, and only in a session with
            // a character (ADR-0022).
            "char" | "user" => Self::Placeholder,
            _ => return None,
        })
    }

    fn value(self, vars: &ContextVars, name: &str) -> String {
        match self {
            Self::System => vars.system.clone(),
            Self::Description => vars.description.clone(),
            Self::Personality => vars.personality.clone(),
            Self::Scenario => vars.scenario.clone(),
            Self::Persona => vars.persona.clone(),
            Self::MesExamples => vars.mes_examples.clone(),
            Self::CharactersBlock => vars.characters_block.clone(),
            Self::RosterBlock => vars.roster_block.clone(),
            Self::ActiveSpeaker => vars.active_speaker.clone(),
            Self::OtherSpeakers => vars.other_speakers.clone(),
            Self::Empty => String::new(),
            Self::Placeholder => format!("{{{{{name}}}}}"),
        }
    }
}

fn lookup_var(vars: &ContextVars, name: &str) -> String {
    StoryVariable::parse(name).map_or_else(String::new, |variable| variable.value(vars, name))
}

/// A `{{...}}` tag of a story string as the renderer reads it.
#[derive(Debug, PartialEq)]
enum StoryTag<'a> {
    IfOpen { name: &'a str },
    IfClose,
    Trim,
    Variable { name: &'a str },
}

/// The tags of `template` in order. A `{{` with no `}}` after it is no tag, as the renderer shows
/// it literally.
fn story_tags(template: &str) -> impl Iterator<Item = StoryTag<'_>> {
    let mut cursor = 0;
    std::iter::from_fn(move || {
        while let Some(found) = template[cursor..].find("{{") {
            let rest = &template[cursor + found..];
            if rest.starts_with(IF_CLOSE) {
                cursor += found + IF_CLOSE.len();
                return Some(StoryTag::IfClose);
            }
            if rest.starts_with(TRIM_TAG) {
                cursor += found + TRIM_TAG.len();
                return Some(StoryTag::Trim);
            }
            let Some(close) = rest[2..].find("}}") else {
                cursor += found + 2;
                continue;
            };
            cursor += found + 2 + close + 2;
            return Some(match rest.strip_prefix(IF_OPEN) {
                Some(condition) => StoryTag::IfOpen {
                    name: condition[..close + 2 - IF_OPEN.len()].trim(),
                },
                None => StoryTag::Variable {
                    name: &rest[2..2 + close],
                },
            });
        }
        None
    })
}

impl ContextPreset {
    /// The distinct names the story string refers to, in order of first use: those of its
    /// `{{name}}` and `{{#if name}}` tags, but not the `{{trim}}` and `{{/if}}` tags, nor an
    /// empty `{{}}`.
    pub fn variable_names(&self) -> Vec<&str> {
        let mut names: Vec<&str> = Vec::new();
        for tag in story_tags(&self.story_string) {
            if let StoryTag::IfOpen { name } | StoryTag::Variable { name } = tag
                && !name.is_empty()
                && !names.contains(&name)
            {
                names.push(name);
            }
        }
        names
    }

    /// What would stop the story string rendering as written. An `{{#if}}` with no `{{/if}}`, a
    /// `{{/if}}` with no `{{#if}}` and an `{{#if}}` inside another are errors: the renderer shows
    /// an unclosed `{{#if}}` literally and a stray `{{/if}}` as nothing, and closes a block at the
    /// first `{{/if}}`, so an inner `{{#if}}` renders literally and the text after that first
    /// `{{/if}}` renders whether or not the outer condition holds. A name that is no variable is
    /// a warning: it renders as nothing, and an `{{#if}}` on it never renders its block.
    pub fn story_string_diagnostics(&self) -> Vec<Diagnostic> {
        let mut diagnostics = Vec::new();
        let mut open_blocks = 0_usize;
        for tag in story_tags(&self.story_string) {
            match tag {
                StoryTag::IfClose if open_blocks == 0 => {
                    diagnostics.push(Diagnostic::error(
                        "{{/if}} has no {{#if}} before it, so it renders as nothing.",
                    ));
                }
                StoryTag::IfClose => open_blocks -= 1,
                StoryTag::Trim => {}
                StoryTag::IfOpen { name } => {
                    if open_blocks > 0 {
                        diagnostics.push(Diagnostic::error(
                            "{{#if}} cannot be nested inside another {{#if}}.",
                        ));
                    }
                    open_blocks += 1;
                    if StoryVariable::parse(name).is_none() {
                        diagnostics.push(Diagnostic::warning(format!(
                            "Unknown variable {{{{{name}}}}} is never set, so {{{{#if {name}}}}} \
                             never renders its block."
                        )));
                    }
                }
                StoryTag::Variable { name } => {
                    if StoryVariable::parse(name).is_none() {
                        diagnostics.push(Diagnostic::warning(format!(
                            "Unknown variable {{{{{name}}}}} renders as nothing."
                        )));
                    }
                }
            }
        }
        if open_blocks > 0 {
            diagnostics.push(Diagnostic::error(
                "{{#if}} has no {{/if}} after it, so the story string is not rendered as written.",
            ));
        }
        diagnostics
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preset::builtin_context_presets;

    #[test]
    fn context_preset_ignores_removed_keys() {
        let json = r#"{"name": "Legacy", "story_string_position": 1, "story_string_depth": 2, "story_string_role": 3}"#;
        let preset: ContextPreset = serde_json::from_str(json).expect("unknown keys are ignored");
        assert_eq!(preset.name, "Legacy");
    }

    #[test]
    fn malformed_if_blocks_render_as_the_diagnostics_say() {
        let vars = |persona: &str| ContextVars {
            system: String::new(),
            description: String::new(),
            personality: String::new(),
            scenario: String::new(),
            persona: persona.to_owned(),
            mes_examples: String::new(),
            characters_block: String::new(),
            roster_block: String::new(),
            active_speaker: String::new(),
            other_speakers: String::new(),
        };
        let render = |story: &str, persona: &str| {
            ContextPreset {
                name: "Story".to_owned(),
                story_string: story.to_owned(),
            }
            .render_story_string(&vars(persona))
        };
        let nested = "{{#if persona}}A{{#if system}}B{{/if}}C{{/if}}";

        assert_eq!(render(nested, "P"), "A{{#if system}}BC");
        assert_eq!(render(nested, ""), "C");
        assert_eq!(render("{{#if persona}}X", "P"), "{{#if persona}}X");
        assert_eq!(render("X{{/if}}Y", "P"), "XY");
    }

    fn story(story_string: &str) -> ContextPreset {
        ContextPreset {
            name: "Story".to_owned(),
            story_string: story_string.to_owned(),
        }
    }

    fn messages(preset: &ContextPreset) -> Vec<String> {
        preset
            .story_string_diagnostics()
            .into_iter()
            .map(|diagnostic| diagnostic.message)
            .collect()
    }

    #[test]
    fn variable_names_and_diagnostics_read_the_same_tags() {
        let preset = story(
            "{{#if persona}}{{persona}}{{/if}}{{trim}}{{}}{{mood}}{{#if weather}}x{{/if}}{{open",
        );

        assert_eq!(preset.variable_names(), ["persona", "mood", "weather"]);
        assert_eq!(
            messages(&preset),
            [
                "Unknown variable {{}} renders as nothing.",
                "Unknown variable {{mood}} renders as nothing.",
                "Unknown variable {{weather}} is never set, so {{#if weather}} never renders its \
                 block.",
            ]
        );
    }

    #[test]
    fn render_story_string_populated() {
        let preset = builtin_context_presets().remove(0).preset;
        let vars = ContextVars {
            system: "SystemText".to_string(),
            description: "DescText".to_string(),
            personality: "PersonText".to_string(),
            scenario: "ScenarioText".to_string(),
            persona: "PersonaText".to_string(),
            mes_examples: "ExampleText".to_string(),
            characters_block: String::new(),
            roster_block: String::new(),
            active_speaker: String::new(),
            other_speakers: String::new(),
        };
        let output = preset.render_story_string(&vars);

        let expected_vars = [
            ("system", "SystemText"),
            ("description", "DescText"),
            ("personality", "PersonText"),
            ("scenario", "ScenarioText"),
            ("persona", "PersonaText"),
            ("mes_examples", "ExampleText"),
        ];
        for (label, text) in &expected_vars {
            assert!(
                output.contains(text),
                "{label} not substituted, output: {output:?}"
            );
        }
    }

    #[test]
    fn render_story_string_empty_vars() {
        let preset = builtin_context_presets().remove(0).preset;
        let vars = ContextVars {
            system: String::new(),
            description: String::new(),
            personality: String::new(),
            scenario: String::new(),
            persona: String::new(),
            mes_examples: String::new(),
            characters_block: String::new(),
            roster_block: String::new(),
            active_speaker: String::new(),
            other_speakers: String::new(),
        };
        let output = preset.render_story_string(&vars);

        assert!(
            !output.contains("{{"),
            "leftover template markers in output: {output:?}"
        );
    }

    #[test]
    fn render_story_string_resolves_group_chat_vars() {
        let preset = ContextPreset {
            name: "test".to_owned(),
            story_string:
                "{{characters_block}}|{{roster_block}}|{{active_speaker}}|{{other_speakers}}"
                    .to_owned(),
        };
        let vars = ContextVars {
            system: String::new(),
            description: String::new(),
            personality: String::new(),
            scenario: String::new(),
            persona: String::new(),
            mes_examples: String::new(),
            characters_block: "<characters>...</characters>".to_owned(),
            roster_block: "<roster>...</roster>".to_owned(),
            active_speaker: "Alice".to_owned(),
            other_speakers: "Bob, Charlie".to_owned(),
        };
        let out = preset.render_story_string(&vars);
        assert_eq!(
            out,
            "<characters>...</characters>|<roster>...</roster>|Alice|Bob, Charlie"
        );
    }
}
