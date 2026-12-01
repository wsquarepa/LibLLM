//! How many sessions use a stored item, which a confirmation names before the item is
//! overwritten.

use rusqlite::{Connection, ToSql, types::Type};

use crate::error::{DbError, Result};

/// The rows of a `SELECT COUNT(...)` query.
fn count(conn: &Connection, sql: &str, params: &[&dyn ToSql], context: &str) -> Result<usize> {
    let count: i64 = conn
        .query_row(sql, params, |row| row.get(0))
        .map_err(|source| DbError::Query {
            context: context.to_owned(),
            source,
        })?;
    usize::try_from(count).map_err(|source| DbError::Query {
        context: format!("{context}: a count of {count}"),
        source: rusqlite::Error::FromSqlConversionFailure(0, Type::Integer, Box::new(source)),
    })
}

/// The sessions the character at `slug` leads or is in the cast of.
pub fn with_character(conn: &Connection, slug: &str) -> Result<usize> {
    count(
        conn,
        "SELECT COUNT(*) FROM sessions
         WHERE character = ?1
            OR id IN (SELECT session_id FROM session_characters WHERE slug = ?1)",
        &[&slug],
        "failed to count the sessions with a character",
    )
}

pub fn with_persona(conn: &Connection, slug: &str) -> Result<usize> {
    count(
        conn,
        "SELECT COUNT(*) FROM sessions WHERE persona = ?1",
        &[&slug],
        "failed to count the sessions with a persona",
    )
}

/// The sessions the world book at `slug` is attached to.
pub fn with_worldbook(conn: &Connection, slug: &str) -> Result<usize> {
    count(
        conn,
        "SELECT COUNT(DISTINCT session_id) FROM session_worldbooks WHERE worldbook_slug = ?1",
        &[&slug],
        "failed to count the sessions with a world book",
    )
}

/// Whether a session has a character, which decides the built-in system prompt it is given.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CharacterPresence {
    WithCharacter,
    WithoutCharacter,
}

/// The sessions without a system prompt of their own, which are given a built-in one when a
/// prompt is built, among those with or without a character as `presence` says. A session stores
/// its prompt's text, never a link to a stored prompt.
pub fn without_own_prompt(conn: &Connection, presence: CharacterPresence) -> Result<usize> {
    let with_character = presence == CharacterPresence::WithCharacter;
    count(
        conn,
        "SELECT COUNT(*) FROM sessions
         WHERE COALESCE(system_prompt, '') = '' AND (character IS NOT NULL) = ?1",
        &[&with_character],
        "failed to count the sessions without a system prompt",
    )
}
