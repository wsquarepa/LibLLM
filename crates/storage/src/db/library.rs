//! Library projections of authored objects and their session links.

use rusqlite::Connection;

use crate::error::{DbError, Result};

/// The stored fields the Library displays, read without parsing the prompt definition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryEntry {
    pub slug: String,
    pub name: String,
    /// How many sessions are linked to the object.
    pub chat_count: u32,
    pub about: Option<String>,
    /// A character's greeting as written; `None` for a persona.
    pub first_message: Option<String>,
    /// The content key of a character's picture; `None` without one, and for a persona.
    pub picture_key: Option<String>,
}

pub(super) fn characters(conn: &Connection) -> Result<Vec<LibraryEntry>> {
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
    )
}

pub(super) fn personas(conn: &Connection) -> Result<Vec<LibraryEntry>> {
    entries(
        conn,
        "WITH counts AS (
            SELECT persona, COUNT(*) AS n FROM sessions WHERE persona IS NOT NULL GROUP BY persona
         )
         SELECT p.slug, p.name, COALESCE(counts.n, 0), p.persona, NULL, NULL
         FROM personas p LEFT JOIN counts ON counts.persona = p.slug
         ORDER BY p.name COLLATE NOCASE, p.slug",
        "failed to list Library personas",
    )
}

fn entries(conn: &Connection, sql: &str, context: &str) -> Result<Vec<LibraryEntry>> {
    let query = || {
        conn.prepare(sql)?
            .query_map([], |row| {
                Ok(LibraryEntry {
                    slug: row.get(0)?,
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
