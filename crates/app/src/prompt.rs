//! System prompt assembly, worldbook hydration and injection, and template substitution.

use adamantine_core::files::rewrite_user_message;
use adamantine_core::preset::{InstructPreset, ReasoningPreset};
use adamantine_core::session::{Message, Role, Session};
use adamantine_core::template::apply_template_vars;
use adamantine_core::worldinfo::{ActivatedEntry, RuntimeWorldBook};
use adamantine_storage::DbError;
use adamantine_storage::db::Database;
use adamantine_storage::error::optional;

use crate::sessions::load_active_persona;

const UNNAMED_USER: &str = "User";

/// Assembles the final system prompt from session, builtin defaults, and persona.
///
/// Falls back to the builtin assistant or roleplay prompt when the session has no explicit
/// system prompt. Appends persona description when a character session has a persona set.
/// Returns `None` when neither a base prompt nor a persona is available. A builtin prompt,
/// persona or card that does not exist is left out (the card's slug stands in for its name);
/// one that exists but cannot be read is returned as the error.
#[expect(clippy::expect_used, reason = "has_persona is persona.is_some()")]
pub fn build_effective_system_prompt(
    session: &Session,
    db: Option<&Database>,
) -> Result<Option<String>, DbError> {
    let is_character = session.character.is_some();

    let session_prompt = session.system_prompt.as_deref().unwrap_or("");

    let builtin_name = if is_character {
        adamantine_core::system_prompt::BUILTIN_ROLEPLAY
    } else {
        adamantine_core::system_prompt::BUILTIN_ASSISTANT
    };
    let resolved_default = match db {
        Some(db) => optional(db.load_prompt(builtin_name))?.map(|p| p.content),
        None => None,
    };
    let config_default = resolved_default.as_deref().unwrap_or("");

    let base = if session_prompt.is_empty() {
        config_default
    } else {
        session_prompt
    };

    let persona = load_active_persona(session, db)?;

    let has_persona = is_character && persona.is_some();

    if base.is_empty() && !has_persona {
        return Ok(None);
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
        let char_name = match session.character.as_deref() {
            Some(stored) => character_display_name(stored, db)?,
            None => String::new(),
        };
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

    Ok(Some(result))
}

/// The name on the card stored under `character`. A stored session keeps the card's slug there,
/// while a session just built from a card keeps its name, so a value that is no card's slug is
/// already the name. A card that exists but cannot be read is the error.
fn character_display_name(character: &str, db: Option<&Database>) -> Result<String, DbError> {
    let card = match db {
        Some(db) => optional(db.load_character(character))?,
        None => None,
    };
    Ok(card.map_or_else(|| character.to_owned(), |card| card.name))
}

/// The character and persona names that fill `{{char}}` and `{{user}}` in a session's
/// messages. They are read when the messages are shown or sent, so a greeting stored as the card
/// wrote it reads right and follows a later change of persona.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoleNames {
    character: String,
    user: String,
}

impl RoleNames {
    pub fn new(character: impl Into<String>, user: impl Into<String>) -> Self {
        Self {
            character: character.into(),
            user: user.into(),
        }
    }

    /// The names of `session`'s current character and persona, or `None` for a session with no
    /// character, whose messages have no names to fill. A card or persona that no longer exists
    /// is named by its slug or as the unnamed user; one that cannot be read is the error.
    pub fn of(session: &Session, db: Option<&Database>) -> Result<Option<Self>, DbError> {
        let Some(stored) = session.character.as_deref() else {
            return Ok(None);
        };
        let user = load_active_persona(session, db)?
            .map(|persona| persona.name)
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| UNNAMED_USER.to_owned());
        Ok(Some(Self::new(character_display_name(stored, db)?, user)))
    }

    pub fn fill(&self, text: &str) -> String {
        apply_template_vars(text, &self.character, &self.user)
    }
}

/// The session's visible branch with `{{char}}` and `{{user}}` filled in from its current
/// character and persona. A session with no character is returned as stored. Used for the
/// prompt; what the chat shows is built by [`crate::display::shown_branch`]. Errors as
/// [`RoleNames::of`] does.
pub fn rendered_branch(session: &Session, db: Option<&Database>) -> Result<Vec<Message>, DbError> {
    let branch = session.tree.branch_path().into_iter().cloned();
    let Some(names) = RoleNames::of(session, db)? else {
        return Ok(branch.collect());
    };
    Ok(branch
        .map(|message| Message {
            content: names.fill(&message.content),
            ..message
        })
        .collect())
}

/// Renders the session's visible branch into the text sent to the completions endpoint.
///
/// Uses the effective system prompt of [`build_effective_system_prompt`], rewrites file
/// references in user messages with `rewrite_user_message`, and ends with the reasoning preset's
/// prefix when one is active so the model continues inside its thinking block. Errors when a
/// card, persona or builtin prompt the prompt names exists but cannot be read.
pub fn assemble_completion_prompt(
    session: &Session,
    db: Option<&Database>,
    instruct_preset: &InstructPreset,
    reasoning_preset: Option<&ReasoningPreset>,
) -> Result<String, DbError> {
    let effective_prompt = build_effective_system_prompt(session, db)?;
    let branch: Vec<Message> = rendered_branch(session, db)?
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
    Ok(match reasoning_preset {
        Some(preset) => preset.apply_prefix(&rendered),
        None => rendered,
    })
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
    use adamantine_core::character::CharacterCard;
    use adamantine_core::config::Config;
    use adamantine_core::preset::{InstructPreset, ReasoningPreset};
    use adamantine_storage::DbError;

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

        let prompt =
            assemble_completion_prompt(&session, None, &instruct, None).expect("prompt renders");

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
        )
        .expect("prompt renders");

        assert!(prompt.ends_with("<think>\n"));
    }

    fn database() -> (tempfile::TempDir, Database) {
        let dir = tempfile::tempdir().expect("temp dir");
        let db = Database::open(&dir.path().join("data.db"), None).expect("database opens");
        (dir, db)
    }

    fn character_session(character: &str, persona: Option<&str>) -> Session {
        Session {
            character: Some(character.to_owned()),
            persona: persona.map(str::to_owned),
            ..Session::default()
        }
    }

    #[test]
    fn a_missing_card_and_persona_fall_back_to_the_slug_and_the_unnamed_user() {
        let (_dir, db) = database();
        let session = character_session("ghost", Some("nobody"));

        let names = RoleNames::of(&session, Some(&db))
            .expect("a missing card or persona is not an error")
            .expect("a character session has names");

        assert_eq!(names.fill("{{char}} and {{user}}"), "ghost and User");
    }

    #[test]
    fn a_card_that_cannot_be_read_is_reported_instead_of_its_slug() {
        let (_dir, db) = database();
        db.insert_character(
            "ada",
            &CharacterCard {
                name: "Ada".to_owned(),
                ..CharacterCard::default()
            },
        )
        .expect("card is stored");
        db.execute_batch("UPDATE characters SET alternate_greetings = 'not json'")
            .expect("card is corrupted");
        let session = character_session("ada", None);

        let error =
            RoleNames::of(&session, Some(&db)).expect_err("the unreadable card is reported");

        assert!(matches!(error, DbError::Json { .. }), "{error:?}");
    }

    #[test]
    fn a_persona_that_cannot_be_read_is_reported_instead_of_left_out() {
        let (_dir, db) = database();
        db.execute_batch("PRAGMA foreign_keys = OFF; DROP TABLE personas;")
            .expect("personas table is dropped");
        let session = character_session("ada", Some("charles"));

        let error = build_effective_system_prompt(&session, Some(&db))
            .expect_err("the unreadable persona is reported");

        assert!(matches!(error, DbError::Query { .. }), "{error:?}");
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
