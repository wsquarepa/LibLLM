//! Library projections of authored objects and their session links.

use adamantine_core::character::CharacterId;
use adamantine_core::persona::PersonaId;
use rusqlite::Connection;
use uuid::Uuid;

use super::named_rows::ListedText;
use super::{Database, read_uuid};
use crate::error::{Result, query_error};

/// The stored fields the Library displays, read without parsing the prompt definition, so that an
/// object that cannot be loaded is listed too. `Id` is the id type of the object's kind.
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
        entries(
            &self.conn,
            "WITH counts AS (
                SELECT character_id, COUNT(*) AS n FROM session_characters GROUP BY character_id
             )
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
             WHERE p.deleted_at IS NULL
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
                let optional = |column| -> rusqlite::Result<Option<String>> {
                    let text: Option<ListedText> = row.get(column)?;
                    Ok(text.map(|ListedText(text)| text))
                };
                Ok(LibraryEntry {
                    id: id(read_uuid(row, 0)?),
                    name: row.get::<_, ListedText>(1)?.0,
                    chat_count: row.get(2)?,
                    about: optional(3)?,
                    first_message: optional(4)?,
                    picture_key: optional(5)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()
    };
    query().map_err(query_error(context))
}
