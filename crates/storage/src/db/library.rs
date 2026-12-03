//! Library projections of authored objects and their session links.

use adamantine_core::character::CharacterId;
use adamantine_core::persona::PersonaId;
use rusqlite::Connection;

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

pub(super) fn characters(conn: &Connection) -> Result<Vec<LibraryEntry<CharacterId>>> {
    // A session's legacy `character` column counts only when it has no attachment rows, which is
    // how `load_session` reads it. UNION counts a session once per character.
    entries(
        conn,
        "WITH links AS (
            SELECT slug, session_id FROM session_characters
            UNION
            SELECT character, id FROM sessions
            WHERE character IS NOT NULL
              AND id NOT IN (SELECT session_id FROM session_characters)
         ), counts AS (SELECT slug, COUNT(*) AS n FROM links GROUP BY slug)
         SELECT c.slug, c.name, COALESCE(counts.n, 0), c.creator_notes, c.first_mes, c.picture_key
         FROM characters c LEFT JOIN counts ON counts.slug = c.slug
         ORDER BY c.name COLLATE NOCASE, c.slug",
        "failed to list Library characters",
        CharacterId::from_slug,
    )
}

pub(super) fn personas(conn: &Connection) -> Result<Vec<LibraryEntry<PersonaId>>> {
    entries(
        conn,
        "WITH counts AS (
            SELECT persona, COUNT(*) AS n FROM sessions WHERE persona IS NOT NULL GROUP BY persona
         )
         SELECT p.slug, p.name, COALESCE(counts.n, 0), p.persona, NULL, p.picture_key
         FROM personas p LEFT JOIN counts ON counts.persona = p.slug
         ORDER BY p.name COLLATE NOCASE, p.slug",
        "failed to list Library personas",
        PersonaId::from_slug,
    )
}

/// The rows of `sql`, whose first column is the stored key that `id` turns into the object's id.
fn entries<Id>(
    conn: &Connection,
    sql: &str,
    context: &str,
    id: fn(String) -> Id,
) -> Result<Vec<LibraryEntry<Id>>> {
    let query = || {
        conn.prepare(sql)?
            .query_map([], |row| {
                Ok(LibraryEntry {
                    id: id(row.get(0)?),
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
