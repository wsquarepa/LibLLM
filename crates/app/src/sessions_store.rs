//! Listing, creating, renaming, deleting and opening stored sessions. Every operation is
//! persisted before it returns.

use std::collections::HashMap;

use adamantine_core::session::{Session, generate_session_id};
use adamantine_storage::DbError;
use adamantine_storage::db::Database;
use thiserror::Error;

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
    let mut card_names: HashMap<String, String> = HashMap::new();
    db.list_sessions()?
        .into_iter()
        .map(|entry| {
            let character = entry.character.map(|slug| {
                card_names
                    .entry(slug.clone())
                    .or_insert_with(|| card_name(db, &slug))
                    .clone()
            });
            Ok(SessionSummary {
                id: entry.id,
                name: entry.display_name,
                character,
                last_activity: entry.updated_at,
            })
        })
        .collect()
}

fn card_name(db: &Database, slug: &str) -> String {
    match db.load_character(slug) {
        Ok(card) => card.name,
        Err(DbError::CharacterNotFound { .. }) => slug.to_owned(),
        Err(error) => {
            tracing::warn!(slug, error = %error, "sessions_store.character_unreadable");
            slug.to_owned()
        }
    }
}

/// Stores a blank session and returns its id. Character and persona are chosen later.
pub fn create_session(db: &mut Database) -> Result<String, SessionStoreError> {
    let id = generate_session_id();
    db.insert_session(&id, &Session::default())?;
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
    use time::macros::datetime;

    use super::*;

    fn summary(last_activity: &str) -> SessionSummary {
        SessionSummary {
            id: "id".to_owned(),
            name: "Name".to_owned(),
            character: None,
            last_activity: last_activity.to_owned(),
        }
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
