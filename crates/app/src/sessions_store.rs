//! Listing, creating, renaming, deleting and opening stored sessions. Every operation is
//! persisted before it returns.

use std::collections::HashMap;

use adamantine_core::group_chat::CharacterAttachment;
use adamantine_core::preset::ContextPreset;
use adamantine_core::session::{Session, generate_session_id};
use adamantine_storage::DbError;
use adamantine_storage::db::Database;
use thiserror::Error;

use crate::characters::{
    binding_for, character_picture_key, greeting, require_character, require_persona,
};
use crate::sessions::format_relative_age;

#[derive(Debug, Error)]
pub enum SessionStoreError {
    #[error("a session name cannot be empty")]
    EmptyName,
    #[error("session not found: {id}")]
    NotFound { id: String },
    #[error("character not found: {slug}")]
    CharacterNotFound { slug: String },
    #[error("persona not found: {slug}")]
    PersonaNotFound { slug: String },
    #[error("session {id} is a group chat, which one character would replace")]
    GroupSession { id: String },
    #[error("session storage failed: {0}")]
    Storage(#[source] DbError),
}

impl From<DbError> for SessionStoreError {
    fn from(error: DbError) -> Self {
        match error {
            DbError::SessionNotFound { id } => Self::NotFound { id },
            DbError::CharacterNotFound { slug } => Self::CharacterNotFound { slug },
            DbError::PersonaNotFound { slug } => Self::PersonaNotFound { slug },
            other => Self::Storage(other),
        }
    }
}

/// One row of the session list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionSummary {
    pub id: String,
    pub name: String,
    /// The solo character's card name, or its slug when the card no longer exists. `None` for a
    /// session with no character or a group.
    pub character: Option<String>,
    /// The solo character's stored slug.
    pub character_slug: Option<String>,
    /// A content key for the solo character's picture, if present.
    pub character_picture_key: Option<String>,
    /// RFC 3339 timestamp of the last change to the session.
    pub last_activity: String,
}

impl SessionSummary {
    /// The last activity as an age such as `2h`, or `?` when the stored timestamp cannot be read.
    pub fn age_label(&self) -> String {
        self.age_label_at(time::OffsetDateTime::now_utc())
    }

    fn age_label_at(&self, now: time::OffsetDateTime) -> String {
        format_relative_age(&self.last_activity, now).unwrap_or_else(|| {
            tracing::warn!(
                session_id = %self.id,
                last_activity = %self.last_activity,
                "sessions_store.unparseable_timestamp"
            );
            "?".to_owned()
        })
    }
}

/// Every stored session, most recently active first.
pub fn list_sessions(db: &Database) -> Result<Vec<SessionSummary>, SessionStoreError> {
    let mut portraits = HashMap::new();
    Ok(db
        .list_sessions()?
        .into_iter()
        .map(|entry| {
            let (character, picture_key) = entry
                .character
                .as_ref()
                .map(|slug| {
                    portraits
                        .entry(slug.clone())
                        .or_insert_with(|| card_portrait(db, slug))
                        .clone()
                })
                .unzip();
            SessionSummary {
                id: entry.id,
                name: entry.display_name,
                character,
                character_slug: entry.character,
                character_picture_key: picture_key.flatten(),
                last_activity: entry.updated_at,
            }
        })
        .collect())
}

fn card_portrait(db: &Database, slug: &str) -> (String, Option<String>) {
    let name = match db.load_character(slug) {
        Ok(card) => card.name,
        Err(DbError::CharacterNotFound { .. }) => return (slug.to_owned(), None),
        Err(error) => {
            tracing::warn!(slug, error = %error, "sessions_store.character_unreadable");
            return (slug.to_owned(), None);
        }
    };
    let key = match character_picture_key(db, slug) {
        Ok(key) => key,
        Err(error) => {
            tracing::warn!(slug, error = %error, "sessions_store.character_picture_unreadable");
            None
        }
    };
    (name, key)
}

/// Stores a blank session and returns its id. Character and persona are chosen later.
pub fn create_session(db: &mut Database) -> Result<String, SessionStoreError> {
    let id = generate_session_id();
    db.insert_session(&id, &Session::default())?;
    Ok(id)
}

/// Stores a session and returns its id. With a character it starts from the card's greeting
/// (stored as written; see [`crate::prompt::rendered_branch`]), takes the card's system prompt through
/// `template`, and is listed under the card's name. `character` and `persona` are slugs.
///
/// Errors with [`SessionStoreError::CharacterNotFound`] or [`SessionStoreError::PersonaNotFound`]
/// for an unknown slug, in which case nothing is stored.
pub fn create_session_with(
    db: &mut Database,
    character: Option<&str>,
    persona: Option<&str>,
    template: &ContextPreset,
) -> Result<String, SessionStoreError> {
    if let Some(slug) = persona {
        require_persona(db, slug)?;
    }
    let card = character
        .map(|slug| require_character(db, slug).map(|card| (slug, card)))
        .transpose()?;
    let mut session = Session {
        persona: persona.map(str::to_owned),
        ..Session::default()
    };
    let id = generate_session_id();
    let Some((slug, card)) = card else {
        db.insert_session(&id, &session)?;
        return Ok(id);
    };
    session.character = Some(slug.to_owned());
    session.characters = vec![CharacterAttachment::new(slug.to_owned())];
    session.system_prompt = Some(binding_for(slug, &card, template).system_prompt);
    if let Some(greeting) = greeting(&card) {
        session.tree.push(None, greeting);
    }
    db.insert_session_as(&id, &session, &card.name)?;
    Ok(id)
}

/// Renames the session to `name` with surrounding whitespace removed.
pub fn rename_session(db: &Database, id: &str, name: &str) -> Result<(), SessionStoreError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(SessionStoreError::EmptyName);
    }
    db.rename_session(id, name)?;
    Ok(())
}

pub fn delete_session(db: &Database, id: &str) -> Result<(), SessionStoreError> {
    db.delete_session(id)?;
    Ok(())
}

pub fn open_session(db: &Database, id: &str) -> Result<Session, SessionStoreError> {
    if !db.session_exists(id)? {
        return Err(SessionStoreError::NotFound { id: id.to_owned() });
    }
    Ok(db.load_session(id)?)
}

#[cfg(test)]
mod tests {
    use adamantine_core::preset::resolve_template_preset;
    use adamantine_core::session::Role;
    use time::macros::datetime;

    use super::*;
    use crate::characters::tests::{database, import_card, import_persona};
    use crate::prompt::rendered_branch;

    fn summary(last_activity: &str) -> SessionSummary {
        SessionSummary {
            id: "id".to_owned(),
            name: "Name".to_owned(),
            character: None,
            character_slug: None,
            character_picture_key: None,
            last_activity: last_activity.to_owned(),
        }
    }

    fn template() -> ContextPreset {
        resolve_template_preset("Default", std::path::Path::new("no-such-dir"))
    }

    #[test]
    fn a_session_with_a_character_starts_from_its_greeting_and_is_named_after_it() {
        let (_dir, mut db) = database();
        let slug = import_card(
            &db,
            "Ada Lovelace",
            "A mathematician.",
            "I am {{char}}. Welcome, {{user}}!",
        );
        let persona = import_persona(&db, "Charles", "A friend.");

        let id = create_session_with(&mut db, Some(&slug), Some(&persona), &template())
            .expect("session is created");

        let stored = open_session(&db, &id).expect("session opens");
        let messages: Vec<(Role, String)> = stored
            .tree
            .branch_path()
            .into_iter()
            .map(|m| (m.role, m.content.clone()))
            .collect();
        assert_eq!(
            messages,
            [(
                Role::Assistant,
                "I am {{char}}. Welcome, {{user}}!".to_owned()
            )]
        );
        let shown: Vec<String> = rendered_branch(&stored, Some(&db))
            .expect("branch renders")
            .into_iter()
            .map(|m| m.content)
            .collect();
        assert_eq!(shown, ["I am Ada Lovelace. Welcome, Charles!"]);
        assert_eq!(stored.character.as_deref(), Some("ada-lovelace"));
        assert_eq!(stored.persona.as_deref(), Some("charles"));
        assert!(
            stored
                .system_prompt
                .expect("a system prompt is stored")
                .contains("A mathematician.")
        );
        let listed = list_sessions(&db).expect("listing works");
        assert_eq!(listed[0].name, "Ada Lovelace");
        assert_eq!(listed[0].character.as_deref(), Some("Ada Lovelace"));
    }

    #[test]
    fn without_a_persona_the_greeting_addresses_the_user_generically() {
        let (_dir, mut db) = database();
        let slug = import_card(&db, "Ada", "", "Hello, {{user}}.");

        let id = create_session_with(&mut db, Some(&slug), None, &template())
            .expect("session is created");

        let stored = open_session(&db, &id).expect("session opens");
        assert_eq!(stored.persona, None);
        assert_eq!(
            rendered_branch(&stored, Some(&db)).expect("branch renders")[0].content,
            "Hello, User."
        );
    }

    #[test]
    fn a_card_without_a_greeting_starts_empty() {
        let (_dir, mut db) = database();
        let slug = import_card(&db, "Ada", "", "");

        let id = create_session_with(&mut db, Some(&slug), None, &template())
            .expect("session is created");

        assert_eq!(open_session(&db, &id).expect("opens").tree.node_count(), 0);
    }

    #[test]
    fn a_session_with_neither_character_nor_persona_is_blank() {
        let (_dir, mut db) = database();

        let id = create_session_with(&mut db, None, None, &template()).expect("session is created");

        let stored = open_session(&db, &id).expect("session opens");
        assert_eq!(stored.tree.node_count(), 0);
        assert_eq!(stored.character, None);
        assert_eq!(
            list_sessions(&db).expect("listing works")[0].name,
            "Assistant"
        );
    }

    #[test]
    fn an_unknown_character_or_persona_creates_no_session() {
        let (_dir, mut db) = database();
        let slug = import_card(&db, "Ada", "", "Hi");

        let character = create_session_with(&mut db, Some("ghost"), None, &template())
            .expect_err("an unknown card is refused");
        let persona = create_session_with(&mut db, Some(&slug), Some("ghost"), &template())
            .expect_err("an unknown persona is refused");

        assert!(matches!(
            character,
            SessionStoreError::CharacterNotFound { .. }
        ));
        assert!(matches!(persona, SessionStoreError::PersonaNotFound { .. }));
        assert!(list_sessions(&db).expect("listing works").is_empty());
    }

    #[test]
    fn age_label_is_relative_to_now() {
        let now = datetime!(2026-04-22 12:00:00 UTC);
        assert_eq!(summary("2026-04-22T09:30:00Z").age_label_at(now), "2h");
    }

    #[test]
    fn age_label_marks_an_unreadable_timestamp() {
        let now = datetime!(2026-04-22 12:00:00 UTC);
        assert_eq!(summary("garbage").age_label_at(now), "?");
    }
}
