//! Session metadata and group state.

use adamantine_core::character::CharacterId;
use adamantine_core::group_chat::{Round, speaker_candidates};
use adamantine_core::persona::PersonaFile;
use adamantine_core::session::{MessageTree, Session};
use adamantine_storage::DbError;
use adamantine_storage::db::Database;
use adamantine_storage::error::optional;

/// The member of the group `session` its speaker mode would most likely choose to speak next
/// when a turn chain starts, as [`Candidates::likely`] gives it: the member who will speak when
/// the choice is not left to chance. `None` for a session that is not a group, in Directed mode,
/// and when no member is eligible.
pub(crate) fn likely_next_speaker(session: &Session) -> Option<CharacterId> {
    if !session.is_group() {
        return None;
    }
    speaker_candidates(
        &session.characters,
        session.chat_mode,
        &Round::new(),
        &session.tree.branch_path(),
    )
    .map(|candidates| candidates.likely().clone())
}

/// The name of the member the speaker mode would most likely choose next, which the Cast menu
/// marks "Next likely". Errors when the member's stored name cannot be read.
pub fn predict_next_speaker(session: &Session, db: &Database) -> Result<Option<String>, DbError> {
    likely_next_speaker(session)
        .map(|speaker| db.load_character_name(&speaker))
        .transpose()
}

/// The session's persona, or `None` when it has none, there is no database, or the persona no
/// longer exists. A persona that exists but cannot be read is the error.
pub fn load_active_persona(
    session: &Session,
    db: Option<&Database>,
) -> Result<Option<PersonaFile>, DbError> {
    match (session.persona.as_ref(), db) {
        (Some(id), Some(db)) => optional(db.load_persona(id)),
        _ => Ok(None),
    }
}

/// The author's note of the session's character card, or `None` when the session has no
/// character, there is no database, or the card has no note. Errors when the card cannot be
/// read.
pub fn load_active_card_author_note(
    session: &Session,
    db: Option<&Database>,
) -> Result<Option<adamantine_core::author_note::AuthorNote>, DbError> {
    let (Some(character), Some(db)) = (session.character.as_ref(), db) else {
        return Ok(None);
    };
    Ok(db.load_character(character)?.author_note)
}

/// Cancels provisional group creation by resetting the session's group fields and message tree.
pub fn roll_back_provisional_group(session: &mut Session) {
    session.tree = MessageTree::new();
    session.characters.clear();
    session.chat_mode = adamantine_core::group_chat::ChatMode::default();
    session.scenario = None;
}
