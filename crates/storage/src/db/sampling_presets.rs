//! Sampling preset rows and their session links.
//!
//! Names follow the other preset kinds' rule (ADR-0018): stored trimmed, never empty, and unique
//! regardless of case through a folded name stored beside each under a unique index.

use adamantine_core::sampling::{DEFAULT_SAMPLING_PRESET_ID, SamplingParams, SamplingPreset};
use adamantine_core::text::folded_name;
use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, ffi, params, types::Type};
use uuid::Uuid;

use super::{Database, is_constraint, read_uuid};
use crate::error::{DbError, Result};

const SELECT_PRESET: &str = "SELECT id, name, temperature, top_k, top_p, min_p,
                                   repeat_last_n, repeat_penalty, max_tokens
                            FROM sampling_presets";

fn read_preset(row: &Row<'_>) -> rusqlite::Result<SamplingPreset> {
    Ok(SamplingPreset {
        id: read_uuid(row, 0)?,
        name: row.get(1)?,
        params: SamplingParams {
            temperature: row.get(2)?,
            top_k: row.get(3)?,
            top_p: row.get(4)?,
            min_p: row.get(5)?,
            repeat_last_n: row.get(6)?,
            repeat_penalty: row.get(7)?,
            max_tokens: row.get(8)?,
        },
    })
}

fn validate_parameters(id: Uuid, sampling: &SamplingParams) -> Result<()> {
    for (field, value) in [
        ("temperature", sampling.temperature),
        ("top_p", sampling.top_p),
        ("min_p", sampling.min_p),
        ("repeat_penalty", sampling.repeat_penalty),
    ] {
        if !value.is_finite() {
            return Err(DbError::NonFiniteSamplingParameter { id, field, value });
        }
    }
    Ok(())
}

/// The trimmed `name`. Errors with [`DbError::BlankSamplingPresetName`] when nothing is left.
fn stored_name(name: &str) -> Result<&str> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(DbError::BlankSamplingPresetName);
    }
    Ok(trimmed)
}

fn named_write_error(source: rusqlite::Error, id: Uuid, name: &str, operation: &str) -> DbError {
    if is_constraint(&source, ffi::SQLITE_CONSTRAINT_UNIQUE) {
        DbError::SamplingPresetNameInUse {
            name: name.to_owned(),
        }
    } else {
        DbError::Query {
            context: format!("failed to {operation} sampling preset {id} named {name:?}"),
            source,
        }
    }
}

fn require_preset(changed: usize, id: Uuid) -> Result<()> {
    if changed == 0 {
        return Err(DbError::SamplingPresetNotFound { id });
    }
    Ok(())
}

impl Database {
    pub fn list_sampling_presets(&self) -> Result<Vec<SamplingPreset>> {
        let mut statement = self
            .conn
            .prepare(&format!("{SELECT_PRESET} ORDER BY name_key, name"))?;
        Ok(statement
            .query_map([], read_preset)?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn get_sampling_preset(&self, id: Uuid) -> Result<SamplingPreset> {
        self.conn
            .query_row(
                &format!("{SELECT_PRESET} WHERE id = ?1"),
                [id.to_string()],
                read_preset,
            )
            .optional()?
            .ok_or(DbError::SamplingPresetNotFound { id })
    }

    /// Stores a preset as `id`, its name trimmed. Errors with
    /// [`DbError::BlankSamplingPresetName`], [`DbError::SamplingPresetNameInUse`] when another
    /// preset has the name in any case, or [`DbError::NonFiniteSamplingParameter`].
    pub fn insert_sampling_preset(
        &self,
        id: Uuid,
        name: &str,
        sampling: &SamplingParams,
    ) -> Result<()> {
        let name = stored_name(name)?;
        validate_parameters(id, sampling)?;
        self.conn
            .execute(
                "INSERT INTO sampling_presets (id, name, name_key, temperature, top_k, top_p,
                     min_p, repeat_last_n, repeat_penalty, max_tokens)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    id.to_string(),
                    name,
                    folded_name(name),
                    sampling.temperature,
                    sampling.top_k,
                    sampling.top_p,
                    sampling.min_p,
                    sampling.repeat_last_n,
                    sampling.repeat_penalty,
                    sampling.max_tokens,
                ],
            )
            .map_err(|source| named_write_error(source, id, name, "insert"))?;
        Ok(())
    }

    /// Changes only the name of preset `id`, trimmed. Errors as
    /// [`Database::save_sampling_preset`] does.
    pub fn rename_sampling_preset(&self, id: Uuid, name: &str) -> Result<()> {
        let name = stored_name(name)?;
        let changed = self
            .conn
            .execute(
                "UPDATE sampling_presets SET name = ?1, name_key = ?2 WHERE id = ?3",
                params![name, folded_name(name), id.to_string()],
            )
            .map_err(|source| named_write_error(source, id, name, "rename"))?;
        require_preset(changed, id)
    }

    /// Replaces the name, trimmed, and every parameter in one statement. Errors with
    /// [`DbError::BlankSamplingPresetName`], [`DbError::SamplingPresetNameInUse`],
    /// [`DbError::NonFiniteSamplingParameter`] or [`DbError::SamplingPresetNotFound`].
    pub fn save_sampling_preset(
        &self,
        id: Uuid,
        name: &str,
        sampling: &SamplingParams,
    ) -> Result<()> {
        let name = stored_name(name)?;
        validate_parameters(id, sampling)?;
        let changed = self
            .conn
            .execute(
                "UPDATE sampling_presets SET name = ?1, name_key = ?2, temperature = ?3,
                     top_k = ?4, top_p = ?5, min_p = ?6, repeat_last_n = ?7,
                     repeat_penalty = ?8, max_tokens = ?9
                 WHERE id = ?10",
                params![
                    name,
                    folded_name(name),
                    sampling.temperature,
                    sampling.top_k,
                    sampling.top_p,
                    sampling.min_p,
                    sampling.repeat_last_n,
                    sampling.repeat_penalty,
                    sampling.max_tokens,
                    id.to_string(),
                ],
            )
            .map_err(|source| named_write_error(source, id, name, "save"))?;
        require_preset(changed, id)
    }

    pub fn count_sessions_using_sampling_preset(&self, id: Uuid) -> Result<usize> {
        let count: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM sessions WHERE sampling_preset_id = ?1",
            [id.to_string()],
            |row| row.get(0),
        )?;
        usize::try_from(count).map_err(|source| DbError::Query {
            context: format!("sampling preset {id} has a session count of {count}"),
            source: rusqlite::Error::FromSqlConversionFailure(0, Type::Integer, Box::new(source)),
        })
    }

    pub fn delete_sampling_preset(&mut self, id: Uuid) -> Result<usize> {
        if id == DEFAULT_SAMPLING_PRESET_ID {
            return Err(DbError::DeleteDefaultSamplingPreset);
        }
        let transaction = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let id_text = id.to_string();
        let moved = transaction.execute(
            "UPDATE sessions SET sampling_preset_id = ?1 WHERE sampling_preset_id = ?2",
            params![DEFAULT_SAMPLING_PRESET_ID.to_string(), id_text],
        )?;
        let deleted =
            transaction.execute("DELETE FROM sampling_presets WHERE id = ?1", [id_text])?;
        require_preset(deleted, id)?;
        transaction.commit()?;
        Ok(moved)
    }

    pub fn session_sampling_preset(&self, session_id: &str) -> Result<SamplingPreset> {
        self.conn
            .query_row(
                &format!(
                    "{SELECT_PRESET}
                     WHERE id = (SELECT sampling_preset_id FROM sessions WHERE id = ?1)"
                ),
                [session_id],
                read_preset,
            )
            .optional()?
            .ok_or_else(|| DbError::SessionNotFound {
                id: session_id.to_owned(),
            })
    }

    pub fn set_session_sampling_preset(&self, session_id: &str, preset_id: Uuid) -> Result<()> {
        link_session(&self.conn, session_id, preset_id)
    }
}

pub(super) fn link_session(conn: &Connection, session_id: &str, preset_id: Uuid) -> Result<()> {
    let changed = conn
        .execute(
            "UPDATE sessions SET sampling_preset_id = ?1 WHERE id = ?2",
            params![preset_id.to_string(), session_id],
        )
        .map_err(|source| {
            if is_constraint(&source, ffi::SQLITE_CONSTRAINT_FOREIGNKEY) {
                DbError::SamplingPresetNotFound { id: preset_id }
            } else {
                DbError::Query {
                    context: format!(
                        "failed to link session {session_id} to sampling preset {preset_id}"
                    ),
                    source,
                }
            }
        })?;
    if changed == 0 {
        return Err(DbError::SessionNotFound {
            id: session_id.to_owned(),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use adamantine_core::sampling::SamplingParams;
    use uuid::Uuid;

    use crate::db::Database;
    use crate::error::DbError;

    fn database() -> (tempfile::TempDir, Database) {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("data.db"), None).unwrap();
        (dir, db)
    }

    #[test]
    fn a_name_of_only_whitespace_is_refused_by_every_write() {
        let (_dir, db) = database();
        let params = SamplingParams::default();
        let id = Uuid::new_v4();
        db.insert_sampling_preset(id, "Kept", &params).unwrap();

        for result in [
            db.insert_sampling_preset(Uuid::new_v4(), "", &params),
            db.rename_sampling_preset(id, " \t "),
            db.save_sampling_preset(id, "  ", &params),
        ] {
            assert!(
                matches!(result, Err(DbError::BlankSamplingPresetName)),
                "{result:?}"
            );
        }
        assert_eq!(db.get_sampling_preset(id).unwrap().name, "Kept");
        assert_eq!(db.list_sampling_presets().unwrap().len(), 2);
    }

    #[test]
    fn a_name_is_stored_trimmed_and_refused_when_another_has_it_in_any_case() {
        let (_dir, db) = database();
        let params = SamplingParams::default();
        let id = Uuid::new_v4();

        db.insert_sampling_preset(id, "  Warm ", &params).unwrap();
        let taken = [
            db.insert_sampling_preset(Uuid::new_v4(), "WARM", &params),
            db.rename_sampling_preset(id, " default"),
            db.save_sampling_preset(id, "DEFAULT ", &params),
        ];

        assert_eq!(db.get_sampling_preset(id).unwrap().name, "Warm");
        for result in taken {
            assert!(
                matches!(result, Err(DbError::SamplingPresetNameInUse { .. })),
                "{result:?}"
            );
        }
    }

    #[test]
    fn presets_are_listed_by_name_without_regard_to_case() {
        let (_dir, db) = database();
        for name in ["zeta", "Alpha", "beta"] {
            db.insert_sampling_preset(Uuid::new_v4(), name, &SamplingParams::default())
                .unwrap();
        }

        let names: Vec<_> = db
            .list_sampling_presets()
            .unwrap()
            .into_iter()
            .map(|preset| preset.name)
            .collect();

        assert_eq!(names, ["Alpha", "beta", "Default", "zeta"]);
    }

    #[test]
    fn saving_changes_the_name_and_parameters_together_or_not_at_all() {
        let (_dir, db) = database();
        let id = Uuid::new_v4();
        db.insert_sampling_preset(id, "Draft", &SamplingParams::default())
            .unwrap();
        let edited = SamplingParams {
            temperature: 1.4,
            ..SamplingParams::default()
        };

        let taken = db.save_sampling_preset(id, "Default", &edited);
        assert!(
            matches!(&taken, Err(DbError::SamplingPresetNameInUse { name }) if name == "Default"),
            "{taken:?}"
        );
        let unchanged = db.get_sampling_preset(id).unwrap();
        assert_eq!(
            (unchanged.name.as_str(), &unchanged.params),
            ("Draft", &SamplingParams::default())
        );

        db.save_sampling_preset(id, "Final", &edited).unwrap();
        let saved = db.get_sampling_preset(id).unwrap();
        assert_eq!((saved.name.as_str(), &saved.params), ("Final", &edited));
        assert!(matches!(
            db.save_sampling_preset(Uuid::new_v4(), "Other", &edited),
            Err(DbError::SamplingPresetNotFound { .. })
        ));
    }

    #[test]
    fn the_sessions_using_a_preset_are_counted() {
        let (_dir, mut db) = database();
        let id = Uuid::new_v4();
        db.insert_sampling_preset(id, "Used", &SamplingParams::default())
            .unwrap();
        for session in ["one", "two", "three"] {
            db.insert_session(session, &adamantine_core::session::Session::default())
                .unwrap();
        }
        db.set_session_sampling_preset("one", id).unwrap();
        db.set_session_sampling_preset("two", id).unwrap();

        assert_eq!(db.count_sessions_using_sampling_preset(id).unwrap(), 2);
        assert_eq!(db.delete_sampling_preset(id).unwrap(), 2);
        assert_eq!(db.count_sessions_using_sampling_preset(id).unwrap(), 0);
    }
}
