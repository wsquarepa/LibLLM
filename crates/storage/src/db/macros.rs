//! Macro rows, keyed by name (ADR-0021).
//!
//! A name follows [`check_macro_name`]. Names are unique ignoring case: the folded name (ADR-0018)
//! is stored beside the name under a unique index, and every lookup by name goes through it.

use adamantine_core::text::folded_name;
use rusqlite::{Connection, OptionalExtension, Row, ffi, params};

use super::{Database, is_constraint};
use crate::error::{DbError, Result};

/// A stored Macro: its name and its template, kept as written whether or not it is valid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Macro {
    pub name: String,
    pub template: String,
}

/// Why a name cannot be a Macro's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum MacroNameError {
    /// Nothing is left once surrounding whitespace is trimmed.
    #[error("a macro needs a name")]
    Empty,
    /// A run names its Macro up to the first whitespace, so a name holding any cannot be run.
    #[error("a macro name cannot contain whitespace")]
    Whitespace,
}

/// Checks the name rule: a name is not empty after trimming and holds no whitespace, as
/// [`char::is_whitespace`] defines it. Returns the first rule `name` breaks, in that order.
pub fn check_macro_name(name: &str) -> std::result::Result<(), MacroNameError> {
    if name.trim().is_empty() {
        Err(MacroNameError::Empty)
    } else if name.contains(char::is_whitespace) {
        Err(MacroNameError::Whitespace)
    } else {
        Ok(())
    }
}

fn valid_name(name: &str) -> Result<&str> {
    check_macro_name(name).map_err(|reason| DbError::InvalidMacroName {
        name: name.to_owned(),
        reason,
    })?;
    Ok(name)
}

fn read_macro(row: &Row<'_>) -> rusqlite::Result<Macro> {
    Ok(Macro {
        name: row.get(0)?,
        template: row.get(1)?,
    })
}

fn named_write_error(source: rusqlite::Error, name: &str, operation: &str) -> DbError {
    if is_constraint(&source, ffi::SQLITE_CONSTRAINT_UNIQUE) {
        DbError::MacroNameInUse {
            name: name.to_owned(),
        }
    } else {
        DbError::Query {
            context: format!("failed to {operation} the macro named {name:?}"),
            source,
        }
    }
}

fn require_macro(changed: usize, name: &str) -> Result<()> {
    if changed == 0 {
        return Err(DbError::MacroNotFound {
            name: name.to_owned(),
        });
    }
    Ok(())
}

/// Stores `stored` without checking its name against the rule, which the caller has done.
pub(super) fn insert(conn: &Connection, stored: &Macro) -> Result<()> {
    conn.execute(
        "INSERT INTO macros (name, name_key, template) VALUES (?1, ?2, ?3)",
        params![stored.name, folded_name(&stored.name), stored.template],
    )
    .map_err(|source| named_write_error(source, &stored.name, "insert"))?;
    Ok(())
}

impl Database {
    /// Every Macro, ordered by name ignoring case.
    pub fn list_macros(&self) -> Result<Vec<Macro>> {
        let query = || {
            self.conn
                .prepare("SELECT name, template FROM macros ORDER BY name_key, name")?
                .query_map([], read_macro)?
                .collect::<rusqlite::Result<_>>()
        };
        query().map_err(|source| DbError::Query {
            context: "failed to list the macros".to_owned(),
            source,
        })
    }

    /// The Macro whose name equals `name` ignoring case and surrounding whitespace, if any.
    pub fn find_macro(&self, name: &str) -> Result<Option<Macro>> {
        self.conn
            .query_row(
                "SELECT name, template FROM macros WHERE name_key = ?1",
                [folded_name(name)],
                read_macro,
            )
            .optional()
            .map_err(|source| DbError::Query {
                context: format!("failed to look up the macro named {name:?}"),
                source,
            })
    }

    /// Stores `stored` as a new Macro.
    ///
    /// Errors with [`DbError::InvalidMacroName`] when the name breaks [`check_macro_name`], and
    /// with [`DbError::MacroNameInUse`] when another Macro has it ignoring case.
    pub fn insert_macro(&self, stored: &Macro) -> Result<()> {
        valid_name(&stored.name)?;
        insert(&self.conn, stored)
    }

    /// Replaces the Macro named `name`, ignoring case, with `stored`, which may rename it.
    ///
    /// Errors with [`DbError::InvalidMacroName`] when the new name breaks [`check_macro_name`],
    /// [`DbError::MacroNameInUse`] when another Macro has it ignoring case, and
    /// [`DbError::MacroNotFound`] when no Macro is named `name`; nothing changes then.
    pub fn update_macro(&self, name: &str, stored: &Macro) -> Result<()> {
        let new_name = valid_name(&stored.name)?;
        let changed = self
            .conn
            .execute(
                "UPDATE macros SET name = ?1, name_key = ?2, template = ?3 WHERE name_key = ?4",
                params![
                    new_name,
                    folded_name(new_name),
                    stored.template,
                    folded_name(name)
                ],
            )
            .map_err(|source| named_write_error(source, new_name, "update"))?;
        require_macro(changed, name)
    }

    /// Deletes the Macro named `name`, ignoring case.
    ///
    /// Errors with [`DbError::MacroNotFound`] when there is none.
    pub fn delete_macro(&self, name: &str) -> Result<()> {
        let changed = self
            .conn
            .execute(
                "DELETE FROM macros WHERE name_key = ?1",
                [folded_name(name)],
            )
            .map_err(|source| DbError::Query {
                context: format!("failed to delete the macro named {name:?}"),
                source,
            })?;
        require_macro(changed, name)
    }
}
