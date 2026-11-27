//! Sampling preset rows and their session links.

use adamantine_core::sampling::{DEFAULT_SAMPLING_PRESET_ID, SamplingParams, SamplingPreset};
use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, ffi, params, types::Type};
use uuid::Uuid;

use super::{Database, read_uuid};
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

fn validate_name(name: &str) -> Result<()> {
    if name.trim().is_empty() {
        return Err(DbError::BlankSamplingPresetName);
    }
    Ok(())
}

fn is_constraint(source: &rusqlite::Error, extended_code: i32) -> bool {
    source
        .sqlite_error()
        .is_some_and(|error| error.extended_code == extended_code)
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

pub(super) fn insert(
    conn: &Connection,
    id: Uuid,
    name: &str,
    sampling: &SamplingParams,
) -> Result<()> {
    validate_name(name)?;
    validate_parameters(id, sampling)?;
    conn.execute(
        "INSERT INTO sampling_presets
             (id, name, temperature, top_k, top_p, min_p, repeat_last_n, repeat_penalty, max_tokens)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            id.to_string(),
            name,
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

impl Database {
    pub fn list_sampling_presets(&self) -> Result<Vec<SamplingPreset>> {
        let mut statement = self.conn.prepare(&format!(
            "{SELECT_PRESET} ORDER BY name COLLATE NOCASE, name"
        ))?;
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

    pub fn insert_sampling_preset(
        &self,
        id: Uuid,
        name: &str,
        sampling: &SamplingParams,
    ) -> Result<()> {
        insert(&self.conn, id, name, sampling)
    }

    pub fn rename_sampling_preset(&self, id: Uuid, name: &str) -> Result<()> {
        validate_name(name)?;
        let changed = self
            .conn
            .execute(
                "UPDATE sampling_presets SET name = ?1 WHERE id = ?2",
                params![name, id.to_string()],
            )
            .map_err(|source| named_write_error(source, id, name, "rename"))?;
        require_preset(changed, id)
    }

    pub fn update_sampling_preset(&self, id: Uuid, sampling: &SamplingParams) -> Result<()> {
        validate_parameters(id, sampling)?;
        let changed = self
            .conn
            .execute(
                "UPDATE sampling_presets SET temperature = ?1, top_k = ?2, top_p = ?3, min_p = ?4,
                 repeat_last_n = ?5, repeat_penalty = ?6, max_tokens = ?7
             WHERE id = ?8",
                params![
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
            .map_err(|source| DbError::Query {
                context: format!("failed to update sampling preset {id}"),
                source,
            })?;
        require_preset(changed, id)
    }

    /// Replaces the name and every parameter in one statement.
    pub fn save_sampling_preset(
        &self,
        id: Uuid,
        name: &str,
        sampling: &SamplingParams,
    ) -> Result<()> {
        validate_name(name)?;
        validate_parameters(id, sampling)?;
        let changed = self
            .conn
            .execute(
                "UPDATE sampling_presets SET name = ?1, temperature = ?2, top_k = ?3, top_p = ?4,
                 min_p = ?5, repeat_last_n = ?6, repeat_penalty = ?7, max_tokens = ?8
             WHERE id = ?9",
                params![
                    name,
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
        let changed = self
            .conn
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
