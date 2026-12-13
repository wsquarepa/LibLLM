//! How many sessions use a stored item, which a confirmation names before the item is
//! overwritten.

use std::collections::HashMap;

use adamantine_core::character::CharacterId;
use adamantine_core::persona::PersonaId;
use rusqlite::{Connection, ToSql, types::Type};
use uuid::Uuid;

use super::{Database, read_uuid};
use crate::error::{DbError, Result};

/// The rows of a `SELECT COUNT(...)` query.
fn count(conn: &Connection, sql: &str, params: &[&dyn ToSql], context: &str) -> Result<usize> {
    let count: i64 = conn
        .query_row(sql, params, |row| row.get(0))
        .map_err(|source| DbError::Query {
            context: context.to_owned(),
            source,
        })?;
    to_count(count, context)
}

fn to_count(count: i64, context: &str) -> Result<usize> {
    usize::try_from(count).map_err(|source| DbError::Query {
        context: format!("{context}: a count of {count}"),
        source: rusqlite::Error::FromSqlConversionFailure(0, Type::Integer, Box::new(source)),
    })
}

/// The sessions the character `id` leads or is in the cast of. A free function because
/// `release_deleted_character` counts inside its transaction.
pub(super) fn with_character(conn: &Connection, id: &CharacterId) -> Result<usize> {
    count(
        conn,
        "SELECT COUNT(*) FROM sessions
         WHERE character_id = ?1
            OR id IN (SELECT session_id FROM session_characters WHERE character_id = ?1)",
        &[&id.to_string()],
        "failed to count the sessions with a character",
    )
}

/// The sessions that use the persona `id`. A free function because `delete_persona` counts inside
/// its transaction.
pub(super) fn with_persona(conn: &Connection, id: &PersonaId) -> Result<usize> {
    count(
        conn,
        "SELECT COUNT(*) FROM sessions WHERE persona_id = ?1",
        &[&id.to_string()],
        "failed to count the sessions with a persona",
    )
}

impl Database {
    /// The sessions the character `id` leads or is in the cast of.
    pub fn count_sessions_with_character(&self, id: &CharacterId) -> Result<usize> {
        with_character(&self.conn, id)
    }

    pub fn count_sessions_with_persona(&self, id: &PersonaId) -> Result<usize> {
        with_persona(&self.conn, id)
    }

    /// The sessions the World book `id` is attached to.
    pub fn count_sessions_with_worldbook(&self, id: Uuid) -> Result<usize> {
        count(
            &self.conn,
            "SELECT COUNT(*) FROM session_worldbooks WHERE worldbook_id = ?1",
            &[&id.to_string()],
            "failed to count the sessions with a World book",
        )
    }

    /// The sessions that link the system prompt `id`.
    pub fn count_sessions_with_system_prompt(&self, id: Uuid) -> Result<usize> {
        count(
            &self.conn,
            "SELECT COUNT(*) FROM sessions WHERE system_prompt_id = ?1",
            &[&id.to_string()],
            "failed to count the sessions with a system prompt",
        )
    }

    /// The number of sessions linking each system prompt, in one query. A prompt no session
    /// links has no entry.
    pub fn count_sessions_by_system_prompt(&self) -> Result<HashMap<Uuid, usize>> {
        let context = "failed to count the sessions with each system prompt";
        let query_error = |source| DbError::Query {
            context: context.to_owned(),
            source,
        };
        let mut statement = self
            .conn
            .prepare("SELECT system_prompt_id, COUNT(*) FROM sessions GROUP BY system_prompt_id")
            .map_err(query_error)?;
        let rows = statement
            .query_map([], |row| Ok((read_uuid(row, 0)?, row.get::<_, i64>(1)?)))
            .and_then(Iterator::collect::<rusqlite::Result<Vec<_>>>)
            .map_err(query_error)?;
        rows.into_iter()
            .map(|(id, count)| Ok((id, to_count(count, context)?)))
            .collect()
    }
}
