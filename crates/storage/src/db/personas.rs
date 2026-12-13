//! Persona rows keyed by UUID (ADR-0018).
//!
//! A name is stored trimmed and must not be empty. Names are unique case-insensitively: the
//! folded name is stored beside the name under a unique index. Deleting a persona removes its row,
//! and the database sets every session's link to it to null.

use rusqlite::{OptionalExtension, TransactionBehavior, ffi, params};

use super::{Database, is_constraint, picture_key, read_uuid};
use crate::error::{DbError, Result};
use adamantine_core::persona::{PersonaFile, PersonaId};
use adamantine_core::session::now_iso8601;
use adamantine_core::text::folded_name;

/// The trimmed `name`. Errors with [`DbError::BlankPersonaName`] when nothing is left.
fn stored_name(name: &str) -> Result<&str> {
    match name.trim() {
        "" => Err(DbError::BlankPersonaName),
        trimmed => Ok(trimmed),
    }
}

/// The error for a write of a persona named `name` that `source` refused: the persona already
/// holding the name when the refusal is the name index's, else a query error saying `operation`.
fn named_write_error(
    db: &Database,
    source: rusqlite::Error,
    id: &PersonaId,
    name: &str,
    operation: &str,
) -> DbError {
    if is_constraint(&source, ffi::SQLITE_CONSTRAINT_UNIQUE) {
        match db.find_persona(name) {
            Ok(Some((_, holder))) => return DbError::PersonaNameInUse { name: holder },
            Ok(None) => {}
            Err(error) => return error,
        }
    }
    DbError::Query {
        context: format!("failed to {operation} persona {id} named {name:?}"),
        source,
    }
}

fn require_persona(changed: usize, id: &PersonaId) -> Result<()> {
    if changed == 0 {
        return Err(DbError::PersonaNotFound { id: id.clone() });
    }
    Ok(())
}

impl Database {
    /// The picture of the persona `id`, which must match `key` when there is one.
    fn persona_picture(&self, id: &PersonaId, key: Option<&str>) -> Result<Option<Vec<u8>>> {
        match self.conn.query_row(
            "SELECT picture_png FROM personas WHERE id = ?1 AND (?2 IS NULL OR picture_key = ?2)",
            params![id.to_string(), key],
            |row| row.get(0),
        ) {
            Ok(png) => Ok(png),
            Err(rusqlite::Error::QueryReturnedNoRows) if key.is_some() => Ok(None),
            Err(rusqlite::Error::QueryReturnedNoRows) => {
                Err(DbError::PersonaNotFound { id: id.clone() })
            }
            Err(source) => Err(DbError::Query {
                context: format!("failed to load the picture of persona {id}"),
                source,
            }),
        }
    }

    /// Loads a persona's optional PNG bytes. Returns an error for an unknown id or read failure.
    pub fn load_persona_picture(&self, id: &PersonaId) -> Result<Option<Vec<u8>>> {
        self.persona_picture(id, None)
    }

    /// Loads PNG bytes only if the picture still matches the supplied content key.
    pub fn load_persona_picture_for_key(
        &self,
        id: &PersonaId,
        key: &str,
    ) -> Result<Option<Vec<u8>>> {
        self.persona_picture(id, Some(key))
    }

    /// Stores `persona` as a new persona under a new UUIDv4 and returns its id.
    ///
    /// Errors when the name is blank or another persona has it case-insensitively.
    pub fn insert_persona(&self, persona: &PersonaFile) -> Result<PersonaId> {
        self.insert_persona_with_picture(persona, None)
    }

    /// Stores `persona` as [`Self::insert_persona`] does, with the uncropped PNG `picture_png` in
    /// the same write.
    pub fn insert_persona_with_picture(
        &self,
        persona: &PersonaFile,
        picture_png: Option<&[u8]>,
    ) -> Result<PersonaId> {
        let id = PersonaId::generate();
        adamantine_core::timed_result!(tracing::Level::INFO, "db.persona.insert", id = tracing::field::display(&id) ; {
            let name = stored_name(&persona.name)?;
            self.conn.execute(
                "INSERT INTO personas (id, name, name_key, persona, created_at, updated_at, picture_png, picture_key)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?5, ?6, ?7)",
                params![
                    id.to_string(),
                    name,
                    folded_name(name),
                    persona.persona,
                    now_iso8601(),
                    picture_png,
                    picture_png.map(picture_key),
                ],
            )
            .map_err(|source| named_write_error(self, source, &id, name, "insert"))?;
            Ok(id.clone())
        })
    }

    /// The persona `id`. Errors with [`DbError::PersonaNotFound`] when there is none.
    pub fn load_persona(&self, id: &PersonaId) -> Result<PersonaFile> {
        adamantine_core::timed_result!(tracing::Level::INFO, "db.persona.load", id = tracing::field::display(id) ; {
            self.conn.query_row(
                "SELECT name, persona FROM personas WHERE id = ?1",
                params![id.to_string()],
                |row| {
                    Ok(PersonaFile {
                        name: row.get(0)?,
                        persona: row.get(1)?,
                    })
                },
            )
            .map_err(|source| match source {
                rusqlite::Error::QueryReturnedNoRows => DbError::PersonaNotFound { id: id.clone() },
                source => DbError::Query {
                    context: format!("failed to load persona {id}"),
                    source,
                },
            })
        })
    }

    /// The persona whose name equals `name` case-insensitively, ignoring surrounding whitespace, with
    /// its stored name.
    pub fn find_persona(&self, name: &str) -> Result<Option<(PersonaId, String)>> {
        self.conn
            .query_row(
                "SELECT id, name FROM personas WHERE name_key = ?1",
                [folded_name(name)],
                |row| Ok((PersonaId::from_uuid(read_uuid(row, 0)?), row.get(1)?)),
            )
            .optional()
            .map_err(|source| DbError::Query {
                context: format!("failed to look up the persona named {name:?}"),
                source,
            })
    }

    /// Returns the stored content key for a persona's picture, if present.
    pub fn load_persona_picture_key(&self, id: &PersonaId) -> Result<Option<String>> {
        self.conn
            .query_row(
                "SELECT picture_key FROM personas WHERE id = ?1",
                [id.to_string()],
                |row| row.get(0),
            )
            .optional()
            .map(Option::flatten)
            .map_err(|source| DbError::Query {
                context: format!("failed to load the picture key of persona {id}"),
                source,
            })
    }

    /// Stores validated PNG bytes. Returns an error for an unknown id or write failure.
    pub fn set_persona_picture(&self, id: &PersonaId, png: &[u8]) -> Result<()> {
        let changed = self.conn
            .execute(
                "UPDATE personas SET picture_png = ?1, updated_at = ?2, picture_key = ?3 WHERE id = ?4",
                params![png, now_iso8601(), picture_key(png), id.to_string()],
            )
            .map_err(|source| DbError::Query {
                context: format!("failed to set the picture of persona {id}"),
                source,
            })?;
        require_persona(changed, id)
    }

    /// Every persona's id and name, ordered by name case-insensitively.
    pub fn list_personas(&self) -> Result<Vec<(PersonaId, String)>> {
        adamantine_core::timed_result!(tracing::Level::INFO, "db.persona.list", ; {
            let query = || {
                self.conn.prepare("SELECT id, name FROM personas ORDER BY name_key, name")?
                    .query_map([], |row| {
                        Ok((PersonaId::from_uuid(read_uuid(row, 0)?), row.get(1)?))
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()
            };
            let entries = query().map_err(|source| DbError::Query {
                context: "failed to list personas".to_owned(),
                source,
            })?;
            tracing::debug!(count = entries.len(), "db.persona.list");
            Ok(entries)
        })
    }

    /// Overwrites every field of the persona `id` in place, keeping its UUID. A persona file carries
    /// no picture, so the stored picture is cleared.
    ///
    /// Errors when the name is blank, another persona has it case-insensitively, or there is no
    /// persona `id`; nothing changes then.
    pub fn replace_persona(&self, id: &PersonaId, persona: &PersonaFile) -> Result<()> {
        adamantine_core::timed_result!(tracing::Level::INFO, "db.persona.replace", id = tracing::field::display(id) ; {
            let name = stored_name(&persona.name)?;
            let changed = self.conn
                .execute(
                    "UPDATE personas SET name = ?1, name_key = ?2, persona = ?3, picture_png = NULL,
                         picture_key = NULL, updated_at = ?4
                     WHERE id = ?5",
                    params![name, folded_name(name), persona.persona, now_iso8601(), id.to_string()],
                )
                .map_err(|source| named_write_error(self, source, id, name, "replace"))?;
            require_persona(changed, id)
        })
    }

    /// Overwrites the name and text of the persona `id` in place, keeping its UUID. A
    /// `picture_png` of `None` keeps the stored picture, and a `Some` replaces it in the same
    /// write.
    ///
    /// Errors as [`Self::replace_persona`] does, and then changes nothing.
    pub fn update_persona(
        &self,
        id: &PersonaId,
        persona: &PersonaFile,
        picture_png: Option<&[u8]>,
    ) -> Result<()> {
        adamantine_core::timed_result!(tracing::Level::INFO, "db.persona.update", id = tracing::field::display(id) ; {
            let name = stored_name(&persona.name)?;
            let changed = self.conn
                .execute(
                    "UPDATE personas SET name = ?1, name_key = ?2, persona = ?3, updated_at = ?4,
                         picture_png = COALESCE(?5, picture_png),
                         picture_key = COALESCE(?6, picture_key)
                     WHERE id = ?7",
                    params![
                        name,
                        folded_name(name),
                        persona.persona,
                        now_iso8601(),
                        picture_png,
                        picture_png.map(picture_key),
                        id.to_string(),
                    ],
                )
                .map_err(|source| named_write_error(self, source, id, name, "update"))?;
            require_persona(changed, id)
        })
    }

    /// Removes the persona `id`; every session that used it is left without a persona. Returns
    /// how many sessions used it. Errors with [`DbError::PersonaNotFound`] when there is none.
    pub fn delete_persona(&mut self, id: &PersonaId) -> Result<usize> {
        adamantine_core::timed_result!(tracing::Level::INFO, "db.persona.delete", id = tracing::field::display(id) ; {
            let query_error = |operation: &str| {
                let context = format!("failed to {operation} persona {id}");
                move |source| DbError::Query { context, source }
            };
            let tx = self.conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(query_error("begin deleting"))?;
            let sessions = super::session_usage::with_persona(&tx, id)?;
            let changed = tx
                .execute("DELETE FROM personas WHERE id = ?1", params![id.to_string()])
                .map_err(query_error("delete"))?;
            require_persona(changed, id)?;
            tx.commit().map_err(query_error("commit deleting"))?;
            tracing::debug!(id = %id, sessions, "db.persona.delete");
            Ok(sessions)
        })
    }
}

#[cfg(test)]
mod tests {
    use adamantine_core::persona::PersonaFile;

    use super::*;

    fn persona(name: &str, text: &str) -> PersonaFile {
        PersonaFile {
            name: name.to_owned(),
            persona: text.to_owned(),
        }
    }

    #[test]
    fn loading_an_unknown_persona_is_a_typed_not_found() {
        let db = Database::in_memory();
        let ghost = PersonaId::generate();

        let error = db.load_persona(&ghost).unwrap_err();

        assert!(
            matches!(&error, DbError::PersonaNotFound { id } if *id == ghost),
            "{error:?}"
        );
    }

    #[test]
    fn persona_round_trip() {
        let db = Database::in_memory();

        let id = db
            .insert_persona(&persona(" Alice ", "A curious explorer."))
            .unwrap();
        let loaded = db.load_persona(&id).unwrap();

        assert_eq!(loaded.name, "Alice");
        assert_eq!(loaded.persona, "A curious explorer.");
    }

    #[test]
    fn personas_are_listed_by_name_and_found_in_any_case_and_names_are_unique() {
        let db = Database::in_memory();
        let zara = db.insert_persona(&persona("Zara", "A wise sage.")).unwrap();
        let alice = db
            .insert_persona(&persona("alice", "A curious explorer."))
            .unwrap();

        assert_eq!(
            db.list_personas().unwrap(),
            [
                (alice.clone(), "alice".to_owned()),
                (zara.clone(), "Zara".to_owned())
            ]
        );
        assert_eq!(
            db.find_persona(" ALICE").unwrap(),
            Some((alice, "alice".to_owned()))
        );
        let error = db.insert_persona(&persona("ZARA", "")).unwrap_err();
        assert!(
            matches!(&error, DbError::PersonaNameInUse { name } if name == "Zara"),
            "{error:?}"
        );
        assert!(matches!(
            db.insert_persona(&persona(" ", "")),
            Err(DbError::BlankPersonaName)
        ));
    }

    #[test]
    fn a_picture_is_loaded_by_the_content_key_stored_with_it() {
        let db = Database::in_memory();
        let alice = db
            .insert_persona(&persona("Alice", "A curious explorer."))
            .unwrap();
        assert_eq!(db.load_persona_picture_key(&alice).unwrap(), None);

        db.set_persona_picture(&alice, b"first").unwrap();
        let first = db.load_persona_picture_key(&alice).unwrap().unwrap();
        assert_eq!(first, blake3::hash(b"first").to_hex().to_string());
        assert_eq!(
            db.load_persona_picture_for_key(&alice, &first).unwrap(),
            Some(b"first".to_vec())
        );

        db.set_persona_picture(&alice, b"second").unwrap();
        let second = db.load_persona_picture_key(&alice).unwrap().unwrap();
        assert_ne!(second, first);
        assert_eq!(
            db.load_persona_picture_for_key(&alice, &first).unwrap(),
            None
        );
        assert_eq!(
            db.load_persona_picture(&alice).unwrap(),
            Some(b"second".to_vec())
        );

        let ghost = PersonaId::generate();
        assert_eq!(db.load_persona_picture_key(&ghost).unwrap(), None);
        assert!(matches!(
            db.load_persona_picture(&ghost),
            Err(DbError::PersonaNotFound { id }) if id == ghost
        ));
    }

    #[test]
    fn a_persona_is_stored_with_its_picture_and_updated_keeping_or_replacing_it() {
        let db = Database::in_memory();
        let alice = db
            .insert_persona_with_picture(&persona("Alice", "Curious."), Some(b"first"))
            .unwrap();
        let first = db.load_persona_picture_key(&alice).unwrap().unwrap();
        assert_eq!(
            db.load_persona_picture(&alice).unwrap(),
            Some(b"first".to_vec())
        );

        db.update_persona(&alice, &persona("Alice B", "Seasoned."), None)
            .unwrap();
        assert_eq!(db.load_persona(&alice).unwrap().name, "Alice B");
        assert_eq!(db.load_persona(&alice).unwrap().persona, "Seasoned.");
        assert_eq!(
            db.load_persona_picture_key(&alice).unwrap(),
            Some(first.clone())
        );

        db.update_persona(&alice, &persona("Alice B", "Seasoned."), Some(b"second"))
            .unwrap();
        let second = db.load_persona_picture_key(&alice).unwrap().unwrap();
        assert_ne!(second, first);
        assert_eq!(
            db.load_persona_picture(&alice).unwrap(),
            Some(b"second".to_vec())
        );
    }

    #[test]
    fn an_update_refuses_a_blank_or_taken_name_or_an_unknown_persona_and_changes_nothing() {
        let db = Database::in_memory();
        let alice = db.insert_persona(&persona("Alice", "Curious.")).unwrap();
        db.insert_persona(&persona("Bob", "")).unwrap();

        assert!(matches!(
            db.update_persona(&alice, &persona("  ", "x"), Some(b"png")),
            Err(DbError::BlankPersonaName)
        ));
        let taken = db
            .update_persona(&alice, &persona("BOB", "x"), Some(b"png"))
            .unwrap_err();
        assert!(
            matches!(&taken, DbError::PersonaNameInUse { name } if name == "Bob"),
            "{taken:?}"
        );
        db.update_persona(&alice, &persona("ALICE", "Again."), None)
            .unwrap();
        let ghost = PersonaId::generate();
        assert!(matches!(
            db.update_persona(&ghost, &persona("Ghost", ""), None),
            Err(DbError::PersonaNotFound { id }) if id == ghost
        ));

        assert_eq!(db.load_persona(&alice).unwrap().name, "ALICE");
        assert_eq!(db.load_persona_picture_key(&alice).unwrap(), None);
    }

    #[test]
    fn replace_and_delete_persona() {
        let mut db = Database::in_memory();
        let alice = db
            .insert_persona(&persona("Alice", "A curious explorer."))
            .unwrap();

        db.replace_persona(&alice, &persona("Alice Updated", "A seasoned adventurer."))
            .unwrap();

        let loaded = db.load_persona(&alice).unwrap();
        assert_eq!(loaded.name, "Alice Updated");
        assert_eq!(loaded.persona, "A seasoned adventurer.");

        db.conn()
            .execute_batch(&format!(
                "INSERT INTO sessions (id, persona_id, created_at, updated_at) VALUES
                 ('one', '{alice}', 'then', 'then'), ('two', '{alice}', 'then', 'then'),
                 ('none', NULL, 'then', 'then');"
            ))
            .unwrap();

        assert_eq!(db.delete_persona(&alice).unwrap(), 2);
        assert!(db.load_persona(&alice).is_err());
        let linked: i64 = db
            .conn()
            .query_row(
                "SELECT COUNT(*) FROM sessions WHERE persona_id IS NOT NULL",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            linked, 0,
            "every session that used it is left without a persona"
        );
        assert!(matches!(
            db.delete_persona(&alice),
            Err(DbError::PersonaNotFound { id }) if id == alice
        ));
    }
}
