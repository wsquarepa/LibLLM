//! Library projections of authored objects and their session links.

use adamantine_core::character::CharacterId;
use adamantine_core::persona::PersonaId;
use rusqlite::Connection;
use uuid::Uuid;

use super::{Database, read_uuid};
use crate::error::{DbError, Result};

/// The stored fields the Library displays, read without parsing the prompt definition. `Id` is
/// the id type of the object's kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryEntry<Id> {
    pub id: Id,
    pub name: String,
    /// How many sessions are linked to the object.
    pub chat_count: u32,
    pub about: Option<String>,
    /// A character's greeting as written; `None` for a persona.
    pub first_message: Option<String>,
    /// The content key of the object's picture; `None` without one.
    pub picture_key: Option<String>,
}

impl Database {
    /// Lists live characters by name with their session counts and Library detail fields.
    ///
    /// Returns an error if the query fails.
    pub fn library_characters(&self) -> Result<Vec<LibraryEntry<CharacterId>>> {
        // A session's legacy `character` column counts only when it has no attachment rows, which is
        // how `load_session` reads it. UNION counts a session once per character.
        entries(
            &self.conn,
            "WITH links AS (
                SELECT character_id, session_id FROM session_characters
                UNION
                SELECT character_id, id FROM sessions
                WHERE character_id IS NOT NULL
                  AND id NOT IN (SELECT session_id FROM session_characters)
             ), counts AS (SELECT character_id, COUNT(*) AS n FROM links GROUP BY character_id)
             SELECT c.id, c.name, COALESCE(counts.n, 0), c.creator_notes, c.first_mes, c.picture_key
             FROM characters c LEFT JOIN counts ON counts.character_id = c.id
             WHERE c.deleted_at IS NULL
             ORDER BY c.name_key, c.name",
            "failed to list Library characters",
            CharacterId::from_uuid,
        )
    }

    /// Lists personas by name with their session counts and Library detail fields.
    ///
    /// Returns an error if the query fails.
    pub fn library_personas(&self) -> Result<Vec<LibraryEntry<PersonaId>>> {
        entries(
            &self.conn,
            "WITH counts AS (
                SELECT persona_id, COUNT(*) AS n FROM sessions
                WHERE persona_id IS NOT NULL GROUP BY persona_id
             )
             SELECT p.id, p.name, COALESCE(counts.n, 0), p.persona, NULL, p.picture_key
             FROM personas p LEFT JOIN counts ON counts.persona_id = p.id
             ORDER BY p.name_key, p.name",
            "failed to list Library personas",
            PersonaId::from_uuid,
        )
    }
}

/// The rows of `sql`, whose first column is the stored UUID that `id` turns into the object's id.
fn entries<Id>(
    conn: &Connection,
    sql: &str,
    context: &str,
    id: fn(Uuid) -> Id,
) -> Result<Vec<LibraryEntry<Id>>> {
    let query = || {
        conn.prepare(sql)?
            .query_map([], |row| {
                Ok(LibraryEntry {
                    id: id(read_uuid(row, 0)?),
                    name: row.get(1)?,
                    chat_count: row.get(2)?,
                    about: row.get(3)?,
                    first_message: row.get(4)?,
                    picture_key: row.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()
    };
    query().map_err(|source| DbError::Query {
        context: context.to_owned(),
        source,
    })
}
