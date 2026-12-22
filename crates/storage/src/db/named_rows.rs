//! What every named row shares. A name is stored trimmed, is never blank, and is unique ignoring
//! case within its kind: its folded form is stored beside it under a unique index (ADR-0018).
//! Macros follow a name rule of their own and share only the index.

use adamantine_core::text::folded_name;
use rusqlite::types::{FromSql, FromSqlResult, ValueRef};
use rusqlite::{Connection, OptionalExtension, ffi};
use uuid::Uuid;

use super::{is_constraint, read_uuid};
use crate::error::{DbError, ObjectKind, Result, query_error};

/// `name` trimmed. Errors with [`DbError::BlankName`] when nothing is left.
pub(super) fn stored_name(kind: ObjectKind, name: &str) -> Result<&str> {
    match name.trim() {
        "" => Err(DbError::BlankName { kind }),
        trimmed => Ok(trimmed),
    }
}

/// Maps SQLite's refusal of a write that names the row `id` `name`, for `map_err`: a
/// [`DbError::NameInUse`] when it is the name index's, else a query error saying `operation`.
pub(super) fn named_write_error(
    kind: ObjectKind,
    id: Uuid,
    name: &str,
    operation: &str,
) -> impl Fn(rusqlite::Error) -> DbError {
    move |source| {
        if is_constraint(&source, ffi::SQLITE_CONSTRAINT_UNIQUE) {
            DbError::NameInUse {
                kind,
                name: name.to_owned(),
            }
        } else {
            query_error(format_args!(
                "failed to {operation} {kind} {id} named {name:?}"
            ))(source)
        }
    }
}

/// Stored text as a list shows it: bytes that are not UTF-8 appear as replacement characters, so
/// that one damaged row does not hide the others. Loading the row itself says what is wrong.
pub(super) struct ListedText(pub(super) String);

impl FromSql for ListedText {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        Ok(Self(
            String::from_utf8_lossy(value.as_bytes()?).into_owned(),
        ))
    }
}

/// Errors with [`DbError::NotFound`] when a write to the row `id` `changed` nothing.
pub(super) fn require_row(changed: usize, kind: ObjectKind, id: Uuid) -> Result<()> {
    match changed {
        0 => Err(DbError::NotFound { kind, id }),
        _ => Ok(()),
    }
}

pub(super) const LIVE_AUTHOR: &str = "deleted_at IS NULL";

/// A table whose rows are found and listed by name alone, as `entry` makes of their id and name.
pub(super) struct NamedTable<T> {
    pub(super) kind: ObjectKind,
    pub(super) table: &'static str,
    /// The condition of the rows that hold their name and can be changed.
    pub(super) live: &'static str,
    pub(super) entry: fn(Uuid, String) -> T,
}

impl<T> NamedTable<T> {
    /// The live row whose name equals `name`, ignoring case and surrounding whitespace.
    pub(super) fn find(&self, conn: &Connection, name: &str) -> Result<Option<T>> {
        let row = self.find_row(conn, name)?;
        Ok(row.map(|(id, name)| (self.entry)(id, name)))
    }

    fn find_row(&self, conn: &Connection, name: &str) -> Result<Option<(Uuid, String)>> {
        let Self {
            kind, table, live, ..
        } = self;
        conn.query_row(
            &format!("SELECT id, name FROM {table} WHERE name_key = ?1 AND {live}"),
            [folded_name(name)],
            |row| Ok((read_uuid(row, 0)?, row.get(1)?)),
        )
        .optional()
        .map_err(query_error(format_args!(
            "failed to look up the {kind} named {name:?}"
        )))
    }

    /// Every live row, ordered by name ignoring case.
    pub(super) fn list(&self, conn: &Connection) -> Result<Vec<T>> {
        let Self {
            kind, table, live, ..
        } = self;
        let query = || {
            conn.prepare(&format!(
                "SELECT id, name FROM {table} WHERE {live} ORDER BY name_key, name"
            ))?
            .query_map([], |row| {
                let ListedText(name) = row.get(1)?;
                Ok((self.entry)(read_uuid(row, 0)?, name))
            })?
            .collect::<rusqlite::Result<_>>()
        };
        query().map_err(query_error(format_args!("failed to list {kind}s")))
    }

    /// [`named_write_error`], with a name in use given as the row holding it has it.
    pub(super) fn write_error(
        &self,
        conn: &Connection,
        id: Uuid,
        name: &str,
        operation: &str,
    ) -> impl Fn(rusqlite::Error) -> DbError {
        move |source| match named_write_error(self.kind, id, name, operation)(source) {
            DbError::NameInUse { kind, name } => match self.find_row(conn, &name) {
                Ok(holder) => DbError::NameInUse {
                    kind,
                    name: holder.map_or(name, |(_, holder)| holder),
                },
                Err(error) => error,
            },
            other => other,
        }
    }
}
