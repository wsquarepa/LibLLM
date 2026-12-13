//! Macro rows, keyed by name (ADR-0021).
//!
//! A name follows [`check_macro_name`]. Names are unique ignoring case: the folded name (ADR-0018)
//! is stored beside the name under a unique index, and every lookup by name goes through it.

use adamantine_core::macros::{Macro, check_macro_name};
use adamantine_core::text::folded_name;
use rusqlite::{Connection, OptionalExtension, Row, ffi, params};

use super::{Database, is_constraint};
use crate::error::{DbError, ObjectKind, Result, query_error};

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
        DbError::NameInUse {
            kind: ObjectKind::Macro,
            name: name.to_owned(),
        }
    } else {
        query_error(format_args!(
            "failed to {operation} the macro named {name:?}"
        ))(source)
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
        query().map_err(query_error("failed to list the macros"))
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
            .map_err(query_error(format_args!(
                "failed to look up the macro named {name:?}"
            )))
    }

    /// Stores `stored` as a new Macro.
    ///
    /// Errors with [`DbError::InvalidMacroName`] when the name breaks [`check_macro_name`], and
    /// with [`DbError::NameInUse`] when another Macro has it ignoring case.
    pub fn insert_macro(&self, stored: &Macro) -> Result<()> {
        valid_name(&stored.name)?;
        insert(&self.conn, stored)
    }

    /// Replaces the Macro named `name`, ignoring case, with `stored`, which may rename it.
    ///
    /// Errors with [`DbError::InvalidMacroName`] when the new name breaks [`check_macro_name`],
    /// [`DbError::NameInUse`] when another Macro has it ignoring case, and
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
            .map_err(query_error(format_args!(
                "failed to delete the macro named {name:?}"
            )))?;
        require_macro(changed, name)
    }
}

#[cfg(test)]
mod tests {
    use adamantine_core::macros::MacroNameError;

    use super::*;

    fn stored(name: &str, template: &str) -> Macro {
        Macro {
            name: name.to_owned(),
            template: template.to_owned(),
        }
    }

    #[test]
    fn macros_are_listed_by_name_ignoring_case_with_their_templates() {
        let db = Database::in_memory();
        for (name, template) in [("beta", "b {{1}}"), ("Alpha", "a {{}}"), ("gamma", "{{0}}")] {
            db.insert_macro(&stored(name, template)).unwrap();
        }

        assert_eq!(
            db.list_macros().unwrap(),
            [
                stored("Alpha", "a {{}}"),
                stored("beta", "b {{1}}"),
                stored("gamma", "{{0}}"),
            ]
        );
    }

    #[test]
    fn a_macro_is_found_by_its_name_in_any_case() {
        let db = Database::in_memory();
        db.insert_macro(&stored("Translate", "t {{}}")).unwrap();

        assert_eq!(
            db.find_macro("tRANSLATE").unwrap(),
            Some(stored("Translate", "t {{}}"))
        );
        assert_eq!(db.find_macro("translat").unwrap(), None);
    }

    #[test]
    fn a_name_taken_ignoring_case_is_refused_on_create_and_rename() {
        let db = Database::in_memory();
        db.insert_macro(&stored("one", "1")).unwrap();
        db.insert_macro(&stored("two", "2")).unwrap();

        let created = db.insert_macro(&stored("ONE", "x"));
        let renamed = db.update_macro("two", &stored("One", "2"));

        for result in [created, renamed] {
            assert!(
                matches!(&result, Err(DbError::NameInUse { kind: ObjectKind::Macro, name }) if name.eq_ignore_ascii_case("one")),
                "{result:?}"
            );
        }
        assert_eq!(
            db.list_macros().unwrap(),
            [stored("one", "1"), stored("two", "2")]
        );
    }

    #[test]
    fn an_update_replaces_the_template_and_can_rename_including_a_change_of_case() {
        let db = Database::in_memory();
        db.insert_macro(&stored("greet", "hi {{1}}")).unwrap();

        db.update_macro("GREET", &stored("Greet", "hello {{1}}"))
            .unwrap();
        assert_eq!(db.list_macros().unwrap(), [stored("Greet", "hello {{1}}")]);
        db.update_macro("greet", &stored("salute", "hello {{1}}"))
            .unwrap();

        assert_eq!(db.list_macros().unwrap(), [stored("salute", "hello {{1}}")]);
        assert_eq!(db.find_macro("greet").unwrap(), None);
    }

    #[test]
    fn a_deleted_macro_is_gone_and_its_name_is_free_again() {
        let db = Database::in_memory();
        db.insert_macro(&stored("gone", "x")).unwrap();
        db.insert_macro(&stored("kept", "y")).unwrap();

        db.delete_macro("GONE").unwrap();
        db.insert_macro(&stored("Gone", "z")).unwrap();

        assert_eq!(
            db.list_macros().unwrap(),
            [stored("Gone", "z"), stored("kept", "y")]
        );
    }

    #[test]
    fn updating_or_deleting_a_missing_macro_is_refused_as_not_found() {
        let db = Database::in_memory();
        db.insert_macro(&stored("present", "x")).unwrap();

        for result in [
            db.update_macro("absent", &stored("absent", "y")),
            db.delete_macro("absent"),
        ] {
            assert!(
                matches!(&result, Err(DbError::MacroNotFound { name }) if name == "absent"),
                "{result:?}"
            );
        }
        assert_eq!(db.list_macros().unwrap(), [stored("present", "x")]);
    }

    #[test]
    fn a_name_that_breaks_the_rule_is_refused_on_create_and_update() {
        let db = Database::in_memory();
        db.insert_macro(&stored("valid", "x")).unwrap();

        let results = [
            db.insert_macro(&stored("two words", "x")),
            db.insert_macro(&stored("  ", "x")),
            db.update_macro("valid", &stored("tab\there", "x")),
            db.update_macro("valid", &stored("", "x")),
        ];

        let reasons: Vec<_> = results
            .iter()
            .map(|result| match result {
                Err(DbError::InvalidMacroName { reason, .. }) => *reason,
                other => panic!("expected an invalid name, got {other:?}"),
            })
            .collect();
        assert_eq!(
            reasons,
            [
                MacroNameError::Whitespace,
                MacroNameError::Empty,
                MacroNameError::Whitespace,
                MacroNameError::Empty,
            ]
        );
        assert_eq!(db.list_macros().unwrap(), [stored("valid", "x")]);
    }
}
