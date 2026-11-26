//! System prompt assembly, worldbook hydration and injection, and template substitution.

use adamantine_core::files::rewrite_user_message;
use adamantine_core::preset::{InstructPreset, ReasoningPreset};
use adamantine_core::regex_rules::{self, CompiledRule, Scope};
use adamantine_core::session::{Message, Role, Session};
use adamantine_core::template::apply_template_vars;
use adamantine_core::worldinfo::{ActivatedEntry, RuntimeWorldBook};
use adamantine_storage::db::Database;

use crate::sessions::load_active_persona;

const UNNAMED_USER: &str = "User";

/// Assembles the final system prompt from session, builtin defaults, and persona.
///
/// Falls back to the builtin assistant or roleplay prompt when the session has no explicit
/// system prompt. Appends persona description when a character session has a persona set.
/// Returns `None` when neither a base prompt nor a persona is available.
#[expect(clippy::expect_used, reason = "has_persona is persona.is_some()")]
pub fn build_effective_system_prompt(session: &Session, db: Option<&Database>) -> Option<String> {
    let is_character = session.character.is_some();

    let session_prompt = session.system_prompt.as_deref().unwrap_or("");

    let builtin_name = if is_character {
        adamantine_core::system_prompt::BUILTIN_ROLEPLAY
    } else {
        adamantine_core::system_prompt::BUILTIN_ASSISTANT
    };
    let resolved_default = db.and_then(|db| db.load_prompt(builtin_name).ok().map(|p| p.content));
    let config_default = resolved_default.as_deref().unwrap_or("");

    let base = if session_prompt.is_empty() {
        config_default
    } else {
        session_prompt
    };

    let persona = session
        .persona
        .as_ref()
        .and_then(|name| db.and_then(|db| db.load_persona(name).ok()));

    let has_persona = is_character && persona.is_some();

    if base.is_empty() && !has_persona {
        return None;
    }

    let mut parts: Vec<String> = Vec::new();
    if !base.is_empty() {
        parts.push(base.to_owned());
    }
    if has_persona {
        let pf = persona
            .as_ref()
            .expect("persona is Some, guarded by has_persona which checks is_some()");
        let name = if pf.name.is_empty() {
            "the user"
        } else {
            &pf.name
        };
        let mut persona_line = format!("The user's name is {name}.");
        if !pf.persona.is_empty() {
            persona_line.push_str(&format!(" {}", pf.persona));
        }
        parts.push(persona_line);
    }

    let mut result = parts.join("\n\n");
    if is_character {
        let char_name = session
            .character
            .as_deref()
            .map(|stored| character_display_name(stored, db))
            .unwrap_or_default();
        let user_name = persona
            .as_ref()
            .and_then(|p| {
                if p.name.is_empty() {
                    None
                } else {
                    Some(p.name.as_str())
                }
            })
            .unwrap_or("User");
        result = apply_template_vars(&result, &char_name, user_name);
    }

    Some(result)
}

/// The name on the card stored under `character`. A stored session keeps the card's slug there,
/// while a session just built from a card keeps its name, so a value that is no card's slug is
/// already the name.
fn character_display_name(character: &str, db: Option<&Database>) -> String {
    db.and_then(|db| db.load_character(character).ok())
        .map_or_else(|| character.to_owned(), |card| card.name)
}

/// The session's visible branch with `{{char}}` and `{{user}}` filled in from its current
/// character and persona, so a greeting stored as the card wrote it reads right and follows a
/// later change of persona. A session with no character is returned as stored. Used for the
/// prompt.
pub fn rendered_branch(session: &Session, db: Option<&Database>) -> Vec<Message> {
    branch_with_names_filled(session, db, |message| message.content.clone())
}

/// What the chat shows of the session's visible branch: each message's text goes through the
/// display-scope regex `rules` first and then has `{{char}}` and `{{user}}` filled in, the
/// order the 3.x chat used. Neither step touches what is stored or what the prompt is built from.
pub fn displayed_branch(
    session: &Session,
    db: Option<&Database>,
    rules: &[CompiledRule],
) -> Vec<Message> {
    branch_with_names_filled(session, db, |message| {
        regex_rules::apply(rules, Scope::Display, message.role, &message.content).into_owned()
    })
}

/// The visible branch with each message's content replaced by `content_of(message)`, then the
/// names filled in when the session has a character.
fn branch_with_names_filled(
    session: &Session,
    db: Option<&Database>,
    content_of: impl Fn(&Message) -> String,
) -> Vec<Message> {
    let names = session.character.as_deref().map(|stored| {
        let user_name = load_active_persona(session, db)
            .map(|persona| persona.name)
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| UNNAMED_USER.to_owned());
        (character_display_name(stored, db), user_name)
    });
    session
        .tree
        .branch_path()
        .into_iter()
        .map(|message| {
            let content = content_of(message);
            Message {
                content: match &names {
                    Some((char_name, user_name)) => {
                        apply_template_vars(&content, char_name, user_name)
                    }
                    None => content,
                },
                ..message.clone()
            }
        })
        .collect()
}

/// Renders the session's visible branch into the text sent to the completions endpoint.
///
/// Uses the effective system prompt of [`build_effective_system_prompt`], rewrites file
/// references in user messages with `rewrite_user_message`, and ends with the reasoning preset's
/// prefix when one is active so the model continues inside its thinking block.
pub fn assemble_completion_prompt(
    session: &Session,
    db: Option<&Database>,
    instruct_preset: &InstructPreset,
    reasoning_preset: Option<&ReasoningPreset>,
) -> String {
    let effective_prompt = build_effective_system_prompt(session, db);
    let branch: Vec<Message> = rendered_branch(session, db)
        .into_iter()
        .map(|message| match message.role {
            Role::User => Message {
                content: rewrite_user_message(&message.content),
                ..message
            },
            _ => message,
        })
        .collect();
    let branch_refs: Vec<&Message> = branch.iter().collect();
    let rendered = instruct_preset.render(&branch_refs, effective_prompt.as_deref());
    match reasoning_preset {
        Some(preset) => preset.apply_prefix(&rendered),
        None => rendered,
    }
}

pub fn enabled_worldbook_names(
    session: &Session,
    cfg: &adamantine_core::config::Config,
) -> Vec<String> {
    let mut enabled = cfg.worldbooks.clone();
    for name in &session.worldbooks {
        if !enabled.iter().any(|existing| existing == name) {
            enabled.push(name.clone());
        }
    }
    enabled
}

pub fn load_runtime_worldbooks(enabled: &[String], db: Option<&Database>) -> Vec<RuntimeWorldBook> {
    {
        let _span = tracing::info_span!(
            "worldbook.runtime",
            phase = "hydrate",
            enabled_count = enabled.len()
        )
        .entered();
        let Some(db) = db else { return Vec::new() };
        enabled
            .iter()
            .filter_map(|wb_name| {
                db.load_worldbook(wb_name)
                    .ok()
                    .map(|wb| RuntimeWorldBook::from_worldbook(&wb))
            })
            .collect()
    }
}

/// Scans all loaded worldbooks against recent messages and injects activated entries as system
/// messages at the appropriate depth positions in the message list.
pub fn inject_loaded_worldbook_entries(
    session: &Session,
    messages: &[&Message],
    user_name: &str,
    worldbooks: &[RuntimeWorldBook],
) -> Vec<Message> {
    if (session.character.is_none() && session.characters.is_empty()) || worldbooks.is_empty() {
        return messages.iter().map(|m| (*m).clone()).collect();
    }

    let char_name = session
        .character
        .as_deref()
        .or_else(|| session.characters.first().map(|c| c.slug.as_str()))
        .unwrap_or("");
    let msg_texts: Vec<&str> = messages.iter().map(|m| m.content.as_str()).collect();

    let mut all_activated: Vec<ActivatedEntry> = worldbooks
        .iter()
        .flat_map(|wb| adamantine_core::worldinfo::scan_runtime_entries(wb, &msg_texts))
        .collect();

    if all_activated.is_empty() {
        return messages.iter().map(|m| (*m).clone()).collect();
    }

    all_activated.sort_by_key(|e| e.order);

    let mut result: Vec<Message> = messages.iter().map(|m| (*m).clone()).collect();
    let len = result.len();

    let mut insertions: Vec<(usize, usize, Message)> = all_activated
        .into_iter()
        .enumerate()
        .map(|(i, entry)| {
            let content = apply_template_vars(&entry.content, char_name, user_name);
            let pos = if entry.depth == 0 || entry.depth >= len {
                0
            } else {
                len - entry.depth
            };
            (pos, i, Message::new(Role::System, content))
        })
        .collect();

    insertions.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));

    for (pos, _, msg) in insertions {
        result.insert(pos, msg);
    }

    result
}

pub fn replace_template_vars<F>(
    session: &Session,
    messages: Vec<Message>,
    user_name: &str,
    resolve_speaker_name: F,
) -> Vec<Message>
where
    F: Fn(&str) -> Option<String>,
{
    if session.character.is_none() && session.characters.is_empty() {
        return messages;
    }

    let default_char_name: String = session
        .character
        .clone()
        .or_else(|| {
            session
                .characters
                .first()
                .map(|c| resolve_speaker_name(&c.slug).unwrap_or_else(|| c.slug.clone()))
        })
        .unwrap_or_default();

    messages
        .into_iter()
        .map(|mut msg| {
            let char_name = match msg.speaker.as_deref() {
                Some(slug) => resolve_speaker_name(slug).unwrap_or_else(|| slug.to_owned()),
                None => default_char_name.clone(),
            };
            msg.content = apply_template_vars(&msg.content, &char_name, user_name);
            msg
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use adamantine_core::config::Config;
    use adamantine_core::preset::{InstructPreset, ReasoningPreset};

    fn session_with_user_message(content: &str) -> Session {
        let mut session = Session::default();
        session
            .tree
            .push(None, Message::new(Role::User, content.to_owned()));
        session
    }

    #[test]
    fn completion_prompt_renders_the_branch_with_the_effective_system_prompt() {
        let mut session = session_with_user_message("hello there");
        session.system_prompt = Some("Be brief.".to_owned());
        let instruct = InstructPreset::default();

        let prompt = assemble_completion_prompt(&session, None, &instruct, None);

        let branch: Vec<&Message> = session.tree.branch_path();
        assert_eq!(prompt, instruct.render(&branch, Some("Be brief.")));
        assert!(prompt.contains("hello there"));
    }

    #[test]
    fn completion_prompt_ends_with_the_reasoning_prefix() {
        let session = session_with_user_message("hello there");
        let reasoning = ReasoningPreset {
            name: "test".to_owned(),
            prefix: "<think>\n".to_owned(),
            suffix: "\n</think>".to_owned(),
            separator: String::new(),
        };

        let prompt = assemble_completion_prompt(
            &session,
            None,
            &InstructPreset::default(),
            Some(&reasoning),
        );

        assert!(prompt.ends_with("<think>\n"));
    }

    #[test]
    fn enabled_worldbook_names_session_only() {
        let session = Session {
            worldbooks: vec!["lore_a".to_owned(), "lore_b".to_owned()],
            ..Session::default()
        };
        let cfg = Config::default();

        let names = enabled_worldbook_names(&session, &cfg);
        assert_eq!(names, vec!["lore_a", "lore_b"]);
    }

    #[test]
    fn enabled_worldbook_names_merged_dedup() {
        let session = Session {
            worldbooks: vec!["shared".to_owned(), "session_only".to_owned()],
            ..Session::default()
        };
        let cfg = Config {
            worldbooks: vec!["shared".to_owned(), "cfg_only".to_owned()],
            ..Config::default()
        };

        let names = enabled_worldbook_names(&session, &cfg);
        assert!(names.contains(&"shared".to_owned()));
        assert!(names.contains(&"cfg_only".to_owned()));
        assert!(names.contains(&"session_only".to_owned()));
        assert_eq!(
            names.iter().filter(|n| *n == "shared").count(),
            1,
            "shared should appear exactly once"
        );
    }

    #[test]
    fn enabled_worldbook_names_both_empty() {
        let session = Session::default();
        let cfg = Config::default();

        let names = enabled_worldbook_names(&session, &cfg);
        assert!(names.is_empty());
    }
}
