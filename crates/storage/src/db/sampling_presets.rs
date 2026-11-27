//! Sampling preset rows and their session links.

use adamantine_core::sampling::{DEFAULT_SAMPLING_PRESET_ID, SamplingParams, SamplingPreset};
use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, ffi, params, types::Type};
use uuid::Uuid;

use super::Database;
use crate::error::{DbError, Result};

const SELECT_PRESET: &str = "SELECT id, name, temperature, top_k, top_p, min_p,
                                   repeat_last_n, repeat_penalty, max_tokens
                            FROM sampling_presets";

fn read_preset(row: &Row<'_>) -> rusqlite::Result<SamplingPreset> {
    let id: String = row.get(0)?;
    Ok(SamplingPreset {
        id: Uuid::parse_str(&id).map_err(|source| {
            rusqlite::Error::FromSqlConversionFailure(0, Type::Text, Box::new(source))
        })?,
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
        let mut statement = self
            .conn
            .prepare(&format!("{SELECT_PRESET} ORDER BY name"))?;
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
