//! Session metadata and group state.

use std::collections::HashMap;

use adamantine_core::character::CharacterCard;
use adamantine_core::persona::PersonaFile;
use adamantine_core::session::{MessageTree, SaveMode, Session};
use adamantine_core::text::error_chain;
use adamantine_storage::DbError;
use adamantine_storage::db::Database;
use adamantine_storage::error::optional;

/// Predicts which character would speak next given the current session state. Uses the
/// HSR-style action-value ordering (lower AV = sooner). Among ties, prefers the lowest
/// attach index.
pub fn predict_next_speaker(
    session: &Session,
    cards: &HashMap<String, CharacterCard>,
) -> Option<String> {
    let chars = &session.characters;
    if chars.len() < 2 {
        return None;
    }
    let (idx, _) = chars
        .iter()
        .enumerate()
        .filter(|(_, c)| !c.spoke_this_round)
        .map(|(i, c)| (i, c.action_points))
        .min_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))?;
    let slug = chars[idx].slug.as_str();
    let name = cards
        .get(slug)
        .map(|c| c.name.clone())
        .unwrap_or_else(|| slug.to_owned());
    Some(name)
}

/// The session's persona, or `None` when it has none, there is no database, or the persona no
/// longer exists. A persona that exists but cannot be read is the error.
pub fn load_active_persona(
    session: &Session,
    db: Option<&Database>,
) -> Result<Option<PersonaFile>, DbError> {
    match (session.persona.as_deref(), db) {
        (Some(slug), Some(db)) => optional(db.load_persona(slug)),
        _ => Ok(None),
    }
}

/// The author's note of the session's character card, or `None` when the session has no
/// character, there is no database, the card no longer exists or has no note. A card that exists
/// but cannot be read is the error.
pub fn load_active_card_author_note(
    session: &Session,
    db: Option<&Database>,
) -> Result<Option<adamantine_core::author_note::AuthorNote>, DbError> {
    let (Some(name), Some(db)) = (session.character.as_deref(), db) else {
        return Ok(None);
    };
    let card = optional(db.load_character(&adamantine_core::character::slugify(name)))?;
    Ok(card.and_then(|card| card.author_note))
}

/// Cancels provisional group creation by resetting the session's group fields and message tree.
pub fn roll_back_provisional_group(session: &mut Session) {
    session.tree = MessageTree::new();
    session.characters.clear();
    session.chat_mode = adamantine_core::group_chat::ChatMode::default();
    session.scenario = None;
}

pub fn ensure_builtin_prompts(save_mode: &SaveMode, db: Option<&adamantine_storage::db::Database>) {
    match save_mode {
        SaveMode::Database { .. } => {
            if let Some(db) = db
                && let Err(e) = db.ensure_builtin_prompts()
            {
                tracing::warn!(phase = "ensure_builtins", error = %error_chain(&e), "maintenance.warning");
            }
        }
        SaveMode::None | SaveMode::PendingPasskey { .. } => {}
    }
}
